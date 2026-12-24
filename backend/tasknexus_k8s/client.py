from __future__ import annotations

import base64
import codecs
import copy
import difflib
import json
import re
import tempfile
import time
from dataclasses import dataclass
from datetime import datetime, timezone
from typing import Any, Iterator

import yaml
from kubernetes import client as k8s_client
from kubernetes import config as k8s_config
from kubernetes.client.exceptions import ApiException
from kubernetes.stream import stream as k8s_stream

from django.utils import timezone as django_timezone
from plugin_system.crypto import decrypt_secret

from .exceptions import K8sPluginError
from .models import K8sCluster

WORKLOAD_KINDS = ("Deployment", "StatefulSet", "DaemonSet")
SENSITIVE_METADATA_FIELDS = ("managedFields", "resourceVersion", "uid", "generation", "selfLink")
RFC1123_NON_ALNUM_PATTERN = re.compile(r"[^a-z0-9-]+")
PROTECTED_NAMESPACES = frozenset({"default", "kube-system", "kube-public", "kube-node-lease"})
CPU_QUANTITY_PATTERN = re.compile(r"^(\d+(?:\.\d+)?)(n|u|m|k|M|G|T)?$")
MEMORY_QUANTITY_PATTERN = re.compile(r"^(\d+(?:\.\d+)?)(Ki|Mi|Gi|Ti|Pi|Ei|K|M|G|T|P|E|k|m)?$")


@dataclass
class K8sClientBundle:
    api_client: k8s_client.ApiClient
    core_v1: k8s_client.CoreV1Api
    apps_v1: k8s_client.AppsV1Api
    batch_v1: k8s_client.BatchV1Api
    networking_v1: k8s_client.NetworkingV1Api
    rbac_v1: k8s_client.RbacAuthorizationV1Api
    custom_objects: k8s_client.CustomObjectsApi
    version_api: k8s_client.VersionApi
    ca_tempfile: str = ""

    def close(self) -> None:
        self.api_client.close()
        if self.ca_tempfile:
            import os

            if os.path.exists(self.ca_tempfile):
                os.unlink(self.ca_tempfile)


def extract_kubeconfig_metadata(kubeconfig_text: str) -> dict[str, Any]:
    parsed = yaml.safe_load(kubeconfig_text)
    if not isinstance(parsed, dict):
        raise K8sPluginError("Kubeconfig 格式无效，必须是有效的 YAML 对象。", 400)
    raw_contexts = parsed.get("contexts") or []
    contexts: list[str] = []
    for item in raw_contexts:
        if isinstance(item, dict) and item.get("name"):
            contexts.append(str(item["name"]))
    current_context = str(parsed.get("current-context") or (contexts[0] if contexts else ""))
    api_server = ""
    raw_clusters = parsed.get("clusters") or []
    if raw_clusters and isinstance(raw_clusters[0], dict):
        cluster_section = raw_clusters[0].get("cluster") or {}
        if isinstance(cluster_section, dict):
            api_server = str(cluster_section.get("server") or "")
    return {
        "contexts": contexts,
        "current_context": current_context,
        "api_server": api_server,
    }


def _translate_api_exception(error: ApiException, action_label: str) -> K8sPluginError:
    status_code = error.status if isinstance(error.status, int) and 400 <= error.status < 600 else 502
    detail = ""
    if error.body:
        try:
            body_data = json.loads(error.body)
            if isinstance(body_data, dict):
                detail = str(body_data.get("message") or "")
        except ValueError:
            detail = str(error.body)[:300]
    if not detail:
        detail = str(error.reason or error)
    if status_code == 401:
        return K8sPluginError(f"{action_label}失败：集群认证失败，请检查凭据或令牌是否过期（{detail}）。", 401)
    if status_code == 403:
        return K8sPluginError(f"{action_label}失败：目标集群 RBAC 权限不足（{detail}）。", 403)
    if status_code == 404:
        return K8sPluginError(f"{action_label}失败：目标资源不存在（{detail}）。", 404)
    if status_code == 409:
        return K8sPluginError(f"{action_label}失败：资源版本冲突（{detail}）。", 409)
    return K8sPluginError(f"{action_label}失败：{detail}", status_code)


def build_k8s_client(cluster: K8sCluster) -> K8sClientBundle:
    configuration = k8s_client.Configuration()
    ca_tempfile = ""
    if cluster.auth_type == K8sCluster.AuthTypes.KUBECONFIG:
        plaintext = decrypt_secret(cluster.encrypted_kubeconfig)
        if not plaintext.strip():
            raise K8sPluginError("集群未配置 Kubeconfig 凭据。", 400)
        parsed = yaml.safe_load(plaintext)
        if not isinstance(parsed, dict):
            raise K8sPluginError("集群 Kubeconfig 内容无效。", 400)
        context_name = cluster.kube_context.strip() or None
        try:
            k8s_config.load_kube_config_from_dict(
                config_dict=parsed,
                context=context_name,
                client_configuration=configuration,
            )
        except Exception as error:
            raise K8sPluginError(f"解析 Kubeconfig 失败：{error}", 400) from error
        if not cluster.verify_ssl:
            configuration.verify_ssl = False
    elif cluster.auth_type == K8sCluster.AuthTypes.TOKEN:
        token = decrypt_secret(cluster.encrypted_token).strip()
        if not cluster.api_server.strip() or not token:
            raise K8sPluginError("Token 接入模式必须同时配置 API Server 地址与 Bearer Token。", 400)
        configuration.host = cluster.api_server.strip().rstrip("/")
        configuration.api_key = {"authorization": token}
        configuration.api_key_prefix = {"authorization": "Bearer"}
        configuration.verify_ssl = cluster.verify_ssl
        ca_cert = decrypt_secret(cluster.encrypted_ca_cert).strip() if cluster.encrypted_ca_cert else ""
        if ca_cert:
            temp_handle = tempfile.NamedTemporaryFile(mode="w", suffix=".crt", delete=False, encoding="utf-8")
            temp_handle.write(ca_cert)
            temp_handle.close()
            ca_tempfile = temp_handle.name
            configuration.ssl_ca_cert = ca_tempfile
    elif cluster.auth_type == K8sCluster.AuthTypes.IN_CLUSTER:
        try:
            k8s_config.load_incluster_config(client_configuration=configuration)
        except Exception as error:
            raise K8sPluginError(f"加载 In-Cluster 集群配置失败：{error}", 400) from error
    else:
        raise K8sPluginError(f"不支持的集群认证模式：{cluster.auth_type}", 400)

    api_client = k8s_client.ApiClient(configuration)
    return K8sClientBundle(
        api_client=api_client,
        core_v1=k8s_client.CoreV1Api(api_client),
        apps_v1=k8s_client.AppsV1Api(api_client),
        batch_v1=k8s_client.BatchV1Api(api_client),
        networking_v1=k8s_client.NetworkingV1Api(api_client),
        rbac_v1=k8s_client.RbacAuthorizationV1Api(api_client),
        custom_objects=k8s_client.CustomObjectsApi(api_client),
        version_api=k8s_client.VersionApi(api_client),
        ca_tempfile=ca_tempfile,
    )


def _format_timestamp(value: Any) -> str:
    if value is None:
        return ""
    if isinstance(value, datetime):
        target = value if value.tzinfo else value.replace(tzinfo=timezone.utc)
        return target.astimezone(timezone.utc).isoformat()
    return str(value)


def _sanitize_object_dict(raw_object: dict[str, Any]) -> dict[str, Any]:
    cleaned = copy.deepcopy(raw_object)
    metadata = cleaned.get("metadata")
    if isinstance(metadata, dict):
        for field_name in SENSITIVE_METADATA_FIELDS:
            metadata.pop(field_name, None)
    cleaned.pop("status", None)
    return cleaned


def _serialize_pod(pod: Any) -> dict[str, Any]:
    metadata = pod.metadata
    spec = pod.spec
    status_obj = pod.status
    container_statuses = list(status_obj.container_statuses or [])
    init_statuses = list(status_obj.init_container_statuses or [])
    ready_count = sum(1 for item in container_statuses if item.ready)
    total_count = len(spec.containers or [])
    restarts = sum(int(item.restart_count or 0) for item in container_statuses)
    phase = str(status_obj.phase or "Unknown")
    reason = str(status_obj.reason or "")
    last_termination: dict[str, Any] | None = None
    containers_info: list[dict[str, Any]] = []

    status_by_name = {item.name: item for item in container_statuses}
    for container in spec.containers or []:
        container_status = status_by_name.get(container.name)
        state_name = "Unknown"
        state_reason = ""
        exit_code = None
        if container_status and container_status.state:
            if container_status.state.running:
                state_name = "Running"
            elif container_status.state.waiting:
                state_name = "Waiting"
                state_reason = str(container_status.state.waiting.reason or "")
                if state_reason and not reason:
                    reason = state_reason
            elif container_status.state.terminated:
                state_name = "Terminated"
                state_reason = str(container_status.state.terminated.reason or "")
                exit_code = container_status.state.terminated.exit_code
                if state_reason and not reason:
                    reason = state_reason
        if container_status and container_status.last_state and container_status.last_state.terminated:
            terminated = container_status.last_state.terminated
            last_termination = {
                "container": container.name,
                "reason": str(terminated.reason or ""),
                "exit_code": terminated.exit_code,
                "finished_at": _format_timestamp(terminated.finished_at),
            }
        requests_map = (container.resources.requests or {}) if container.resources else {}
        limits_map = (container.resources.limits or {}) if container.resources else {}
        containers_info.append(
            {
                "name": container.name,
                "image": container.image,
                "ready": bool(container_status.ready) if container_status else False,
                "restart_count": int(container_status.restart_count or 0) if container_status else 0,
                "state": state_name,
                "reason": state_reason,
                "exit_code": exit_code,
                "cpu_request": str(requests_map.get("cpu") or ""),
                "memory_request": str(requests_map.get("memory") or ""),
                "cpu_limit": str(limits_map.get("cpu") or ""),
                "memory_limit": str(limits_map.get("memory") or ""),
            }
        )

    display_status = reason or phase
    healthy = phase == "Running" and ready_count == total_count and not reason
    return {
        "name": metadata.name,
        "namespace": metadata.namespace,
        "phase": phase,
        "status": display_status,
        "healthy": healthy,
        "ready": f"{ready_count}/{total_count}",
        "ready_count": ready_count,
        "total_count": total_count,
        "restarts": restarts,
        "node_name": str(spec.node_name or ""),
        "pod_ip": str(status_obj.pod_ip or ""),
        "created_at": _format_timestamp(metadata.creation_timestamp),
        "labels": dict(metadata.labels or {}),
        "containers": containers_info,
        "init_containers": [item.name for item in (spec.init_containers or [])],
        "init_ready_count": sum(1 for item in init_statuses if item.ready),
        "last_termination": last_termination,
        "conditions": [
            {
                "type": condition.type,
                "status": condition.status,
                "reason": str(condition.reason or ""),
                "message": str(condition.message or ""),
            }
            for condition in (status_obj.conditions or [])
        ],
    }


def _serialize_workload(item: Any, kind: str) -> dict[str, Any]:
    metadata = item.metadata
    spec = item.spec
    status_obj = item.status
    template_spec = spec.template.spec
    containers = [
        {"name": container.name, "image": container.image}
        for container in (template_spec.containers or [])
    ]
    if kind == "Deployment":
        desired = int(spec.replicas if spec.replicas is not None else 1)
        ready = int(status_obj.ready_replicas or 0)
        updated = int(status_obj.updated_replicas or 0)
        available = int(status_obj.available_replicas or 0)
        strategy = str(spec.strategy.type if spec.strategy and spec.strategy.type else "RollingUpdate")
    elif kind == "StatefulSet":
        desired = int(spec.replicas if spec.replicas is not None else 1)
        ready = int(status_obj.ready_replicas or 0)
        updated = int(status_obj.updated_replicas or 0)
        available = ready
        strategy = str(spec.update_strategy.type if spec.update_strategy and spec.update_strategy.type else "RollingUpdate")
    else:
        desired = int(status_obj.desired_number_scheduled or 0)
        ready = int(status_obj.number_ready or 0)
        updated = int(status_obj.updated_number_scheduled or 0)
        available = int(status_obj.number_available or 0)
        strategy = str(spec.update_strategy.type if spec.update_strategy and spec.update_strategy.type else "RollingUpdate")

    if desired == 0:
        health = "scaled_zero"
    elif ready >= desired and updated >= desired:
        health = "healthy"
    elif updated < desired:
        health = "progressing"
    else:
        health = "degraded"

    revision = str((metadata.annotations or {}).get("deployment.kubernetes.io/revision") or "")
    selector_match = dict(spec.selector.match_labels or {}) if spec.selector and spec.selector.match_labels else {}
    return {
        "kind": kind,
        "name": metadata.name,
        "namespace": metadata.namespace,
        "desired_replicas": desired,
        "ready_replicas": ready,
        "updated_replicas": updated,
        "available_replicas": available,
        "health": health,
        "strategy": strategy,
        "revision": revision,
        "containers": containers,
        "images": [container["image"] for container in containers],
        "selector": selector_match,
        "labels": dict(metadata.labels or {}),
        "annotations": dict(metadata.annotations or {}),
        "created_at": _format_timestamp(metadata.creation_timestamp),
    }


def _label_selector_string(match_labels: dict[str, str]) -> str:
    return ",".join(f"{key}={value}" for key, value in match_labels.items())


def test_cluster_connection(cluster: K8sCluster) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    started = time.monotonic()
    try:
        version_info = bundle.version_api.get_code(_request_timeout=10)
        nodes = bundle.core_v1.list_node(_request_timeout=10)
        latency_ms = int((time.monotonic() - started) * 1000)
        git_version = str(version_info.git_version or "")
        node_count = len(nodes.items or [])
        cluster.last_version = git_version
        cluster.last_node_count = node_count
        cluster.last_latency_ms = latency_ms
        cluster.last_checked_at = django_timezone.now()
        if cluster.pk:
            cluster.save(
                update_fields=[
                    "last_version",
                    "last_node_count",
                    "last_latency_ms",
                    "last_checked_at",
                    "updated_at",
                ]
            )
        return {
            "connected": True,
            "version": git_version,
            "node_count": node_count,
            "latency_ms": latency_ms,
        }
    except ApiException as error:
        raise _translate_api_exception(error, "集群连通性探测") from error
    except Exception as error:
        raise K8sPluginError(f"无法连接集群 API Server：{error}", 502) from error
    finally:
        bundle.close()


def list_namespaces(cluster: K8sCluster) -> list[str]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.core_v1.list_namespace(_request_timeout=15)
        return sorted(item.metadata.name for item in (response.items or []))
    except ApiException as error:
        raise _translate_api_exception(error, "获取命名空间列表") from error
    finally:
        bundle.close()


def list_nodes(cluster: K8sCluster) -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.core_v1.list_node(_request_timeout=15)
        items: list[dict[str, Any]] = []
        for node in response.items or []:
            ready = False
            for condition in node.status.conditions or []:
                if condition.type == "Ready":
                    ready = condition.status == "True"
            roles = [
                label.replace("node-role.kubernetes.io/", "")
                for label in (node.metadata.labels or {})
                if label.startswith("node-role.kubernetes.io/")
            ]
            internal_ip = ""
            for address in node.status.addresses or []:
                if address.type == "InternalIP":
                    internal_ip = address.address
            capacity = dict(node.status.capacity or {})
            allocatable = dict(node.status.allocatable or {})
            items.append(
                {
                    "name": node.metadata.name,
                    "ready": ready,
                    "unschedulable": bool(node.spec.unschedulable),
                    "roles": roles or ["worker"],
                    "internal_ip": internal_ip,
                    "kubelet_version": str(node.status.node_info.kubelet_version or ""),
                    "os_image": str(node.status.node_info.os_image or ""),
                    "architecture": str(getattr(node.status.node_info, "architecture", "") or ""),
                    "cpu_capacity": str(capacity.get("cpu") or ""),
                    "memory_capacity": str(capacity.get("memory") or ""),
                    "cpu_allocatable": str(allocatable.get("cpu") or ""),
                    "memory_allocatable": str(allocatable.get("memory") or ""),
                    "pods_allocatable": str(allocatable.get("pods") or ""),
                    "created_at": _format_timestamp(node.metadata.creation_timestamp),
                }
            )
        return items
    except ApiException as error:
        raise _translate_api_exception(error, "获取节点列表") from error
    finally:
        bundle.close()


def cordon_node(cluster: K8sCluster, node_name: str, unschedulable: bool) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        bundle.core_v1.patch_node(
            name=node_name,
            body={"spec": {"unschedulable": unschedulable}},
            _request_timeout=15,
        )
        return {"node_name": node_name, "unschedulable": unschedulable}
    except ApiException as error:
        raise _translate_api_exception(error, "调整节点调度状态") from error
    finally:
        bundle.close()


def get_cluster_overview(cluster: K8sCluster, namespace: str) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        deployments = bundle.apps_v1.list_namespaced_deployment(namespace=namespace, _request_timeout=15).items or []
        statefulsets = bundle.apps_v1.list_namespaced_stateful_set(namespace=namespace, _request_timeout=15).items or []
        daemonsets = bundle.apps_v1.list_namespaced_daemon_set(namespace=namespace, _request_timeout=15).items or []
        pods = bundle.core_v1.list_namespaced_pod(namespace=namespace, _request_timeout=15).items or []
        events = bundle.core_v1.list_namespaced_event(namespace=namespace, _request_timeout=15).items or []

        serialized_deployments = [_serialize_workload(item, "Deployment") for item in deployments]
        serialized_pods = [_serialize_pod(item) for item in pods]
        healthy_deployments = sum(1 for item in serialized_deployments if item["health"] == "healthy")
        ready_pods = sum(1 for item in serialized_pods if item["healthy"])
        abnormal_pods = [item for item in serialized_pods if not item["healthy"] and item["phase"] != "Succeeded"]
        warning_events = [
            {
                "name": event.metadata.name,
                "type": str(event.type or ""),
                "reason": str(event.reason or ""),
                "message": str(event.message or ""),
                "count": int(event.count or 1),
                "involved_kind": str(event.involved_object.kind or ""),
                "involved_name": str(event.involved_object.name or ""),
                "last_timestamp": _format_timestamp(event.last_timestamp or event.event_time or event.metadata.creation_timestamp),
            }
            for event in events
            if str(event.type or "") == "Warning"
        ]
        warning_events.sort(key=lambda item: item["last_timestamp"], reverse=True)
        return {
            "namespace": namespace,
            "deployment_total": len(serialized_deployments),
            "deployment_healthy": healthy_deployments,
            "statefulset_total": len(statefulsets),
            "daemonset_total": len(daemonsets),
            "pod_total": len(serialized_pods),
            "pod_ready": ready_pods,
            "abnormal_pods": abnormal_pods[:20],
            "warning_event_count": len(warning_events),
            "recent_warnings": warning_events[:10],
        }
    except ApiException as error:
        raise _translate_api_exception(error, "获取集群概览") from error
    finally:
        bundle.close()


def list_workloads(cluster: K8sCluster, namespace: str, kind: str = "Deployment") -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        if kind == "Deployment":
            items = bundle.apps_v1.list_namespaced_deployment(namespace=namespace, _request_timeout=15).items or []
        elif kind == "StatefulSet":
            items = bundle.apps_v1.list_namespaced_stateful_set(namespace=namespace, _request_timeout=15).items or []
        elif kind == "DaemonSet":
            items = bundle.apps_v1.list_namespaced_daemon_set(namespace=namespace, _request_timeout=15).items or []
        else:
            raise K8sPluginError(f"不支持的工作负载类型：{kind}", 400)
        return [_serialize_workload(item, kind) for item in items]
    except ApiException as error:
        raise _translate_api_exception(error, f"获取 {kind} 列表") from error
    finally:
        bundle.close()


def _read_workload_object(bundle: K8sClientBundle, namespace: str, kind: str, name: str):
    if kind == "Deployment":
        return bundle.apps_v1.read_namespaced_deployment(name=name, namespace=namespace, _request_timeout=15)
    if kind == "StatefulSet":
        return bundle.apps_v1.read_namespaced_stateful_set(name=name, namespace=namespace, _request_timeout=15)
    if kind == "DaemonSet":
        return bundle.apps_v1.read_namespaced_daemon_set(name=name, namespace=namespace, _request_timeout=15)
    raise K8sPluginError(f"不支持的工作负载类型：{kind}", 400)


def _list_deployment_revisions(bundle: K8sClientBundle, namespace: str, deployment_obj: Any) -> list[dict[str, Any]]:
    deployment_uid = deployment_obj.metadata.uid
    selector = _label_selector_string(dict(deployment_obj.spec.selector.match_labels or {}))
    replica_sets = bundle.apps_v1.list_namespaced_replica_set(
        namespace=namespace,
        label_selector=selector,
        _request_timeout=15,
    ).items or []
    revisions: list[dict[str, Any]] = []
    for replica_set in replica_sets:
        owner_refs = replica_set.metadata.owner_references or []
        if not any(owner.uid == deployment_uid for owner in owner_refs):
            continue
        annotations = dict(replica_set.metadata.annotations or {})
        raw_revision = annotations.get("deployment.kubernetes.io/revision")
        if not raw_revision:
            continue
        revisions.append(
            {
                "revision": int(raw_revision),
                "replica_set": replica_set.metadata.name,
                "replicas": int(replica_set.spec.replicas or 0),
                "ready_replicas": int(replica_set.status.ready_replicas or 0),
                "images": [container.image for container in (replica_set.spec.template.spec.containers or [])],
                "change_cause": str(annotations.get("kubernetes.io/change-cause") or ""),
                "created_at": _format_timestamp(replica_set.metadata.creation_timestamp),
            }
        )
    revisions.sort(key=lambda item: item["revision"], reverse=True)
    return revisions


def get_workload_detail(cluster: K8sCluster, namespace: str, kind: str, name: str) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        workload_obj = _read_workload_object(bundle, namespace, kind, name)
        summary = _serialize_workload(workload_obj, kind)
        selector = _label_selector_string(summary["selector"])
        pods = (
            bundle.core_v1.list_namespaced_pod(
                namespace=namespace,
                label_selector=selector,
                _request_timeout=15,
            ).items
            or []
            if selector
            else []
        )
        events = bundle.core_v1.list_namespaced_event(namespace=namespace, _request_timeout=15).items or []
        pod_names = {pod.metadata.name for pod in pods}
        related_events = [
            {
                "name": event.metadata.name,
                "type": str(event.type or ""),
                "reason": str(event.reason or ""),
                "message": str(event.message or ""),
                "count": int(event.count or 1),
                "involved_kind": str(event.involved_object.kind or ""),
                "involved_name": str(event.involved_object.name or ""),
                "last_timestamp": _format_timestamp(event.last_timestamp or event.event_time or event.metadata.creation_timestamp),
            }
            for event in events
            if event.involved_object.name == name or event.involved_object.name in pod_names
        ]
        related_events.sort(key=lambda item: item["last_timestamp"], reverse=True)
        revisions = _list_deployment_revisions(bundle, namespace, workload_obj) if kind == "Deployment" else []
        raw_dict = bundle.api_client.sanitize_for_serialization(workload_obj)
        yaml_text = yaml.safe_dump(_sanitize_object_dict(raw_dict), allow_unicode=True, sort_keys=False)
        return {
            "workload": summary,
            "pods": [_serialize_pod(pod) for pod in pods],
            "events": related_events[:50],
            "revisions": revisions,
            "yaml": yaml_text,
        }
    except ApiException as error:
        raise _translate_api_exception(error, f"获取 {kind}/{name} 详情") from error
    finally:
        bundle.close()


def scale_workload(cluster: K8sCluster, namespace: str, kind: str, name: str, replicas: int) -> dict[str, Any]:
    if replicas < 0:
        raise K8sPluginError("目标副本数不能小于 0。", 400)
    bundle = build_k8s_client(cluster)
    try:
        before_obj = _read_workload_object(bundle, namespace, kind, name)
        before_replicas = int(before_obj.spec.replicas if before_obj.spec.replicas is not None else 0)
        body = {"spec": {"replicas": replicas}}
        if kind == "Deployment":
            bundle.apps_v1.patch_namespaced_deployment_scale(name=name, namespace=namespace, body=body, _request_timeout=15)
        elif kind == "StatefulSet":
            bundle.apps_v1.patch_namespaced_stateful_set_scale(name=name, namespace=namespace, body=body, _request_timeout=15)
        else:
            raise K8sPluginError(f"{kind} 不支持手动调整副本数。", 400)
        return {
            "kind": kind,
            "name": name,
            "namespace": namespace,
            "previous_replicas": before_replicas,
            "replicas": replicas,
        }
    except ApiException as error:
        raise _translate_api_exception(error, f"扩缩容 {kind}/{name}") from error
    finally:
        bundle.close()


def restart_workload(cluster: K8sCluster, namespace: str, kind: str, name: str) -> dict[str, Any]:
    restarted_at = datetime.now(timezone.utc).isoformat()
    body = {
        "spec": {
            "template": {
                "metadata": {
                    "annotations": {
                        "kubectl.kubernetes.io/restartedAt": restarted_at,
                    }
                }
            }
        }
    }
    bundle = build_k8s_client(cluster)
    try:
        if kind == "Deployment":
            bundle.apps_v1.patch_namespaced_deployment(name=name, namespace=namespace, body=body, _request_timeout=15)
        elif kind == "StatefulSet":
            bundle.apps_v1.patch_namespaced_stateful_set(name=name, namespace=namespace, body=body, _request_timeout=15)
        elif kind == "DaemonSet":
            bundle.apps_v1.patch_namespaced_daemon_set(name=name, namespace=namespace, body=body, _request_timeout=15)
        else:
            raise K8sPluginError(f"不支持滚动重启的工作负载类型：{kind}", 400)
        return {"kind": kind, "name": name, "namespace": namespace, "restarted_at": restarted_at}
    except ApiException as error:
        raise _translate_api_exception(error, f"滚动重启 {kind}/{name}") from error
    finally:
        bundle.close()


def set_workload_images(
    cluster: K8sCluster,
    namespace: str,
    kind: str,
    name: str,
    container_images: dict[str, str],
    change_cause: str = "",
) -> dict[str, Any]:
    if not container_images:
        raise K8sPluginError("请至少指定一个容器及其目标镜像。", 400)
    bundle = build_k8s_client(cluster)
    try:
        before_obj = _read_workload_object(bundle, namespace, kind, name)
        existing_containers = {
            container.name: container.image
            for container in (before_obj.spec.template.spec.containers or [])
        }
        for container_name in container_images:
            if container_name not in existing_containers:
                raise K8sPluginError(
                    f"工作负载 {kind}/{name} 中不存在容器 {container_name}（可用容器：{', '.join(existing_containers.keys())}）。",
                    400,
                )
        patch_body: dict[str, Any] = {
            "spec": {
                "template": {
                    "spec": {
                        "containers": [
                            {"name": container_name, "image": image_value}
                            for container_name, image_value in container_images.items()
                        ]
                    }
                }
            }
        }
        if change_cause:
            patch_body["metadata"] = {"annotations": {"kubernetes.io/change-cause": change_cause}}
        if kind == "Deployment":
            updated_obj = bundle.apps_v1.patch_namespaced_deployment(name=name, namespace=namespace, body=patch_body, _request_timeout=15)
        elif kind == "StatefulSet":
            updated_obj = bundle.apps_v1.patch_namespaced_stateful_set(name=name, namespace=namespace, body=patch_body, _request_timeout=15)
        elif kind == "DaemonSet":
            updated_obj = bundle.apps_v1.patch_namespaced_daemon_set(name=name, namespace=namespace, body=patch_body, _request_timeout=15)
        else:
            raise K8sPluginError(f"不支持更新镜像的工作负载类型：{kind}", 400)
        new_revision = str((updated_obj.metadata.annotations or {}).get("deployment.kubernetes.io/revision") or "")
        return {
            "kind": kind,
            "name": name,
            "namespace": namespace,
            "previous_images": {key: existing_containers[key] for key in container_images},
            "updated_images": dict(container_images),
            "revision": new_revision,
        }
    except ApiException as error:
        raise _translate_api_exception(error, f"更新 {kind}/{name} 镜像") from error
    finally:
        bundle.close()


def undo_workload_rollout(
    cluster: K8sCluster,
    namespace: str,
    kind: str,
    name: str,
    target_revision: int | None = None,
) -> dict[str, Any]:
    if kind != "Deployment":
        raise K8sPluginError("目前仅 Deployment 支持按 Revision 历史回滚。", 400)
    bundle = build_k8s_client(cluster)
    try:
        deployment_obj = bundle.apps_v1.read_namespaced_deployment(name=name, namespace=namespace, _request_timeout=15)
        revisions = _list_deployment_revisions(bundle, namespace, deployment_obj)
        if len(revisions) < 2 and target_revision is None:
            raise K8sPluginError(f"Deployment {name} 没有可回滚的历史版本。", 400)
        chosen = None
        if target_revision is not None:
            for item in revisions:
                if item["revision"] == target_revision:
                    chosen = item
                    break
            if chosen is None:
                raise K8sPluginError(f"未找到 Revision #{target_revision} 对应的历史记录。", 404)
        else:
            chosen = revisions[1]
        replica_set = bundle.apps_v1.read_namespaced_replica_set(
            name=chosen["replica_set"],
            namespace=namespace,
            _request_timeout=15,
        )
        template_dict = bundle.api_client.sanitize_for_serialization(replica_set.spec.template)
        labels = template_dict.get("metadata", {}).get("labels") or {}
        labels.pop("pod-template-hash", None)
        patch_body = {
            "metadata": {
                "annotations": {
                    "kubernetes.io/change-cause": f"Rollback to revision #{chosen['revision']}",
                }
            },
            "spec": {"template": template_dict},
        }
        bundle.apps_v1.patch_namespaced_deployment(
            name=name,
            namespace=namespace,
            body=patch_body,
            _request_timeout=15,
        )
        return {
            "kind": kind,
            "name": name,
            "namespace": namespace,
            "rolled_back_to_revision": chosen["revision"],
            "images": chosen["images"],
        }
    except ApiException as error:
        raise _translate_api_exception(error, f"回滚 {kind}/{name}") from error
    finally:
        bundle.close()


def wait_workload_ready(
    cluster: K8sCluster,
    namespace: str,
    kind: str,
    name: str,
    timeout_seconds: int = 300,
    poll_interval_seconds: int = 3,
) -> dict[str, Any]:
    deadline = time.monotonic() + max(5, timeout_seconds)
    while True:
        bundle = build_k8s_client(cluster)
        try:
            obj = _read_workload_object(bundle, namespace, kind, name)
            summary = _serialize_workload(obj, kind)
        except ApiException as error:
            raise _translate_api_exception(error, f"等待 {kind}/{name} 就绪") from error
        finally:
            bundle.close()
        if summary["health"] in ("healthy", "scaled_zero"):
            return summary
        if time.monotonic() >= deadline:
            raise K8sPluginError(
                f"等待 {kind}/{name} 就绪超时（{timeout_seconds}s），当前就绪副本 {summary['ready_replicas']}/{summary['desired_replicas']}。",
                504,
            )
        time.sleep(poll_interval_seconds)


def list_pods(cluster: K8sCluster, namespace: str, label_selector: str = "") -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.core_v1.list_namespaced_pod(
            namespace=namespace,
            label_selector=label_selector or "",
            _request_timeout=15,
        )
        return [_serialize_pod(pod) for pod in (response.items or [])]
    except ApiException as error:
        raise _translate_api_exception(error, "获取 Pod 列表") from error
    finally:
        bundle.close()


def get_pod_logs(
    cluster: K8sCluster,
    namespace: str,
    pod_name: str,
    *,
    container: str = "",
    tail_lines: int = 200,
    previous: bool = False,
    timestamps: bool = True,
) -> str:
    bundle = build_k8s_client(cluster)
    try:
        kwargs: dict[str, Any] = {
            "name": pod_name,
            "namespace": namespace,
            "tail_lines": max(1, min(tail_lines, 5000)),
            "previous": previous,
            "timestamps": timestamps,
            "_request_timeout": 20,
        }
        if container:
            kwargs["container"] = container
        return str(bundle.core_v1.read_namespaced_pod_log(**kwargs) or "")
    except ApiException as error:
        raise _translate_api_exception(error, f"获取 Pod {pod_name} 日志") from error
    finally:
        bundle.close()


def iter_pod_log_lines(
    cluster: K8sCluster,
    namespace: str,
    pod_name: str,
    *,
    container: str = "",
    tail_lines: int = 200,
    previous: bool = False,
    timestamps: bool = True,
    follow: bool = True,
) -> Iterator[str]:
    bundle = build_k8s_client(cluster)
    try:
        kwargs: dict[str, Any] = {
            "name": pod_name,
            "namespace": namespace,
            "tail_lines": max(1, min(tail_lines, 5000)),
            "previous": previous,
            "timestamps": timestamps,
            "follow": follow and not previous,
            "_preload_content": False,
        }
        if container:
            kwargs["container"] = container
        response = bundle.core_v1.read_namespaced_pod_log(**kwargs)
        decoder = codecs.getincrementaldecoder("utf-8")("replace")
        pending = ""
        for raw_chunk in response.stream():
            if isinstance(raw_chunk, (bytes, bytearray)):
                text = decoder.decode(raw_chunk, final=False)
            else:
                text = str(raw_chunk)
            if not text:
                continue
            pending += text
            while "\n" in pending:
                line, pending = pending.split("\n", 1)
                yield line.rstrip("\r")
        tail = pending + decoder.decode(b"", final=True)
        if tail:
            yield tail.rstrip("\r")
    except ApiException as error:
        raise _translate_api_exception(error, f"订阅 Pod {pod_name} 实时日志") from error
    finally:
        bundle.close()


def delete_pod(cluster: K8sCluster, namespace: str, pod_name: str) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        bundle.core_v1.delete_namespaced_pod(name=pod_name, namespace=namespace, _request_timeout=15)
        return {"namespace": namespace, "pod_name": pod_name}
    except ApiException as error:
        raise _translate_api_exception(error, f"删除 Pod {pod_name}") from error
    finally:
        bundle.close()


def open_pod_exec_stream(
    cluster: K8sCluster,
    namespace: str,
    pod_name: str,
    *,
    container: str = "",
    command: list[str] | None = None,
):
    bundle = build_k8s_client(cluster)
    exec_command = command or ["/bin/sh", "-c", "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi"]
    kwargs: dict[str, Any] = {
        "name": pod_name,
        "namespace": namespace,
        "command": exec_command,
        "stderr": True,
        "stdin": True,
        "stdout": True,
        "tty": True,
        "_preload_content": False,
    }
    if container:
        kwargs["container"] = container
    try:
        ws_client = k8s_stream(bundle.core_v1.connect_get_namespaced_pod_exec, **kwargs)
        return bundle, ws_client
    except ApiException as error:
        bundle.close()
        raise _translate_api_exception(error, f"连接 Pod {pod_name} 终端") from error
    except Exception as error:
        bundle.close()
        raise K8sPluginError(f"打开容器终端失败：{error}", 502) from error


def list_jobs(cluster: K8sCluster, namespace: str) -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.batch_v1.list_namespaced_job(namespace=namespace, _request_timeout=15)
        items: list[dict[str, Any]] = []
        for job in response.items or []:
            status_obj = job.status
            conditions = list(status_obj.conditions or [])
            state = "Running"
            if any(condition.type == "Complete" and condition.status == "True" for condition in conditions):
                state = "Complete"
            elif any(condition.type == "Failed" and condition.status == "True" for condition in conditions):
                state = "Failed"
            items.append(
                {
                    "name": job.metadata.name,
                    "namespace": job.metadata.namespace,
                    "status": state,
                    "active": int(status_obj.active or 0),
                    "succeeded": int(status_obj.succeeded or 0),
                    "failed": int(status_obj.failed or 0),
                    "completions": int(job.spec.completions or 1),
                    "images": [container.image for container in (job.spec.template.spec.containers or [])],
                    "start_time": _format_timestamp(status_obj.start_time),
                    "completion_time": _format_timestamp(status_obj.completion_time),
                    "created_at": _format_timestamp(job.metadata.creation_timestamp),
                }
            )
        items.sort(key=lambda item: item["created_at"], reverse=True)
        return items
    except ApiException as error:
        raise _translate_api_exception(error, "获取 Job 列表") from error
    finally:
        bundle.close()


def list_cronjobs(cluster: K8sCluster, namespace: str) -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.batch_v1.list_namespaced_cron_job(namespace=namespace, _request_timeout=15)
        return [
            {
                "name": item.metadata.name,
                "namespace": item.metadata.namespace,
                "schedule": item.spec.schedule,
                "suspend": bool(item.spec.suspend),
                "active_count": len(item.status.active or []),
                "last_schedule_time": _format_timestamp(item.status.last_schedule_time),
                "images": [container.image for container in (item.spec.job_template.spec.template.spec.containers or [])],
                "created_at": _format_timestamp(item.metadata.creation_timestamp),
            }
            for item in (response.items or [])
        ]
    except ApiException as error:
        raise _translate_api_exception(error, "获取 CronJob 列表") from error
    finally:
        bundle.close()


def trigger_cronjob(cluster: K8sCluster, namespace: str, cronjob_name: str) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        cronjob = bundle.batch_v1.read_namespaced_cron_job(name=cronjob_name, namespace=namespace, _request_timeout=15)
        job_name = build_rfc1123_job_name(f"{cronjob_name}-manual")
        job_spec = bundle.api_client.sanitize_for_serialization(cronjob.spec.job_template.spec)
        manifest = {
            "apiVersion": "batch/v1",
            "kind": "Job",
            "metadata": {
                "name": job_name,
                "namespace": namespace,
                "annotations": {"cronjob.kubernetes.io/instantiate": "manual"},
            },
            "spec": job_spec,
        }
        bundle.batch_v1.create_namespaced_job(namespace=namespace, body=manifest, _request_timeout=15)
        return {"job_name": job_name, "namespace": namespace, "cronjob_name": cronjob_name}
    except ApiException as error:
        raise _translate_api_exception(error, f"手动触发 CronJob {cronjob_name}") from error
    finally:
        bundle.close()


def build_rfc1123_job_name(prefix: str, timestamp: str = "") -> str:
    suffix = timestamp or datetime.now(timezone.utc).strftime("%Y%m%d-%H%M%S")
    cleaned = RFC1123_NON_ALNUM_PATTERN.sub("-", prefix.lower()).strip("-") or "job"
    max_prefix_length = max(1, 63 - len(suffix) - 1)
    trimmed = cleaned[:max_prefix_length].rstrip("-") or "job"
    return f"{trimmed}-{suffix}"


def build_derived_job_manifest(
    *,
    source_deployment: dict[str, Any],
    job_name: str,
    namespace: str,
    image: str,
    args: list[str] | None = None,
    command: list[str] | None = None,
    source_container: str = "",
    backoff_limit: int = 1,
    ttl_seconds_after_finished: int = 3600,
) -> dict[str, Any]:
    template = copy.deepcopy(source_deployment["spec"]["template"])
    pod_spec = template["spec"]
    containers = pod_spec.get("containers") or []
    selected = None
    if source_container:
        for item in containers:
            if item.get("name") == source_container:
                selected = item
                break
        if selected is None:
            raise K8sPluginError(f"源 Deployment 中未找到容器 {source_container}。", 400)
    elif containers:
        selected = containers[0]
    else:
        raise K8sPluginError("源 Deployment 模板中不包含任何容器。", 400)

    job_container = copy.deepcopy(selected)
    job_container["name"] = "job"
    if image:
        job_container["image"] = image
    if command is not None:
        job_container["command"] = command
    else:
        job_container.pop("command", None)
    if args is not None:
        job_container["args"] = args
    for probe_key in ("livenessProbe", "readinessProbe", "startupProbe", "ports"):
        job_container.pop(probe_key, None)

    pod_spec["restartPolicy"] = "Never"
    pod_spec["containers"] = [job_container]
    source_labels = copy.deepcopy((source_deployment.get("metadata") or {}).get("labels") or {})
    return {
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name,
            "namespace": namespace,
            "labels": source_labels,
        },
        "spec": {
            "backoffLimit": backoff_limit,
            "ttlSecondsAfterFinished": ttl_seconds_after_finished,
            "template": {
                "metadata": {"labels": source_labels},
                "spec": pod_spec,
            },
        },
    }


def run_job(
    cluster: K8sCluster,
    namespace: str,
    *,
    job_prefix: str = "tasknexus-job",
    manifest_yaml: str = "",
    source_deployment_name: str = "",
    source_container: str = "",
    image: str = "",
    command: list[str] | None = None,
    args: list[str] | None = None,
    run_mode: str = "auto",
    watch_hash: str = "",
    state_annotation: str = "",
    backoff_limit: int = 1,
    ttl_seconds_after_finished: int = 3600,
    wait_timeout: int = 300,
) -> dict[str, Any]:
    if run_mode == "skip":
        return {"status": "skipped", "job_name": "", "watch_hash": watch_hash, "logs": ""}

    bundle = build_k8s_client(cluster)
    try:
        source_deployment_dict: dict[str, Any] | None = None
        if source_deployment_name:
            clean_name = source_deployment_name.split("/", 1)[-1]
            deployment_obj = bundle.apps_v1.read_namespaced_deployment(
                name=clean_name,
                namespace=namespace,
                _request_timeout=15,
            )
            source_deployment_dict = bundle.api_client.sanitize_for_serialization(deployment_obj)
            if run_mode == "auto" and watch_hash and state_annotation:
                annotations = (source_deployment_dict.get("metadata") or {}).get("annotations") or {}
                if annotations.get(state_annotation) == watch_hash:
                    return {
                        "status": "skipped",
                        "job_name": "",
                        "watch_hash": watch_hash,
                        "logs": "",
                    }

        if manifest_yaml.strip():
            manifest = yaml.safe_load(manifest_yaml)
            if not isinstance(manifest, dict) or manifest.get("kind") != "Job":
                raise K8sPluginError("自定义 Job 清单必须是有效的 batch/v1 Job YAML。", 400)
            metadata = manifest.setdefault("metadata", {})
            job_name = str(metadata.get("name") or build_rfc1123_job_name(job_prefix))
            metadata["name"] = job_name
            metadata["namespace"] = namespace
        elif source_deployment_dict is not None:
            job_name = build_rfc1123_job_name(job_prefix)
            manifest = build_derived_job_manifest(
                source_deployment=source_deployment_dict,
                job_name=job_name,
                namespace=namespace,
                image=image,
                args=args,
                command=command,
                source_container=source_container,
                backoff_limit=backoff_limit,
                ttl_seconds_after_finished=ttl_seconds_after_finished,
            )
        else:
            raise K8sPluginError("请提供源 Deployment 名称或自定义 Job YAML 清单。", 400)

        bundle.batch_v1.create_namespaced_job(namespace=namespace, body=manifest, _request_timeout=15)

        deadline = time.monotonic() + max(10, wait_timeout)
        final_status = "running"
        while True:
            job_obj = bundle.batch_v1.read_namespaced_job(name=job_name, namespace=namespace, _request_timeout=15)
            conditions = list(job_obj.status.conditions or [])
            if any(condition.type == "Complete" and condition.status == "True" for condition in conditions):
                final_status = "succeeded"
                break
            if any(condition.type == "Failed" and condition.status == "True" for condition in conditions):
                final_status = "failed"
                break
            if time.monotonic() >= deadline:
                final_status = "timeout"
                break
            time.sleep(3)

        job_pods = bundle.core_v1.list_namespaced_pod(
            namespace=namespace,
            label_selector=f"job-name={job_name}",
            _request_timeout=15,
        ).items or []
        logs_chunks: list[str] = []
        for pod in job_pods:
            try:
                pod_log = bundle.core_v1.read_namespaced_pod_log(
                    name=pod.metadata.name,
                    namespace=namespace,
                    tail_lines=500,
                    _request_timeout=15,
                )
                logs_chunks.append(f"--- Pod: {pod.metadata.name} ---\n{pod_log}")
            except ApiException:
                continue
        combined_logs = "\n".join(logs_chunks)

        if final_status != "succeeded":
            raise K8sPluginError(
                f"Job {job_name} 执行未成功（状态：{final_status}）。\n{combined_logs[-2000:]}",
                500,
            )

        if source_deployment_name and watch_hash and state_annotation:
            clean_name = source_deployment_name.split("/", 1)[-1]
            bundle.apps_v1.patch_namespaced_deployment(
                name=clean_name,
                namespace=namespace,
                body={"metadata": {"annotations": {state_annotation: watch_hash}}},
                _request_timeout=15,
            )

        return {
            "status": "succeeded",
            "job_name": job_name,
            "watch_hash": watch_hash,
            "logs": combined_logs,
        }
    except ApiException as error:
        raise _translate_api_exception(error, "执行 K8s Job") from error
    finally:
        bundle.close()


def list_services(cluster: K8sCluster, namespace: str) -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.core_v1.list_namespaced_service(namespace=namespace, _request_timeout=15)
        return [
            {
                "name": item.metadata.name,
                "namespace": item.metadata.namespace,
                "type": str(item.spec.type or "ClusterIP"),
                "cluster_ip": str(item.spec.cluster_ip or ""),
                "ports": [
                    f"{port.port}:{port.target_port}/{port.protocol or 'TCP'}"
                    + (f" (NodePort {port.node_port})" if port.node_port else "")
                    for port in (item.spec.ports or [])
                ],
                "selector": dict(item.spec.selector or {}),
                "created_at": _format_timestamp(item.metadata.creation_timestamp),
            }
            for item in (response.items or [])
        ]
    except ApiException as error:
        raise _translate_api_exception(error, "获取 Service 列表") from error
    finally:
        bundle.close()


def list_ingresses(cluster: K8sCluster, namespace: str) -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.networking_v1.list_namespaced_ingress(namespace=namespace, _request_timeout=15)
        items: list[dict[str, Any]] = []
        for item in response.items or []:
            hosts = [rule.host for rule in (item.spec.rules or []) if rule.host]
            tls_hosts = [host for tls in (item.spec.tls or []) for host in (tls.hosts or [])]
            items.append(
                {
                    "name": item.metadata.name,
                    "namespace": item.metadata.namespace,
                    "ingress_class": str(item.spec.ingress_class_name or ""),
                    "hosts": hosts,
                    "tls": bool(tls_hosts),
                    "created_at": _format_timestamp(item.metadata.creation_timestamp),
                }
            )
        return items
    except ApiException as error:
        raise _translate_api_exception(error, "获取 Ingress 列表") from error
    finally:
        bundle.close()


def list_configmaps(cluster: K8sCluster, namespace: str) -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.core_v1.list_namespaced_config_map(namespace=namespace, _request_timeout=15)
        return [
            {
                "name": item.metadata.name,
                "namespace": item.metadata.namespace,
                "keys": sorted((item.data or {}).keys()),
                "data": dict(item.data or {}),
                "created_at": _format_timestamp(item.metadata.creation_timestamp),
            }
            for item in (response.items or [])
        ]
    except ApiException as error:
        raise _translate_api_exception(error, "获取 ConfigMap 列表") from error
    finally:
        bundle.close()


def update_configmap(cluster: K8sCluster, namespace: str, name: str, data: dict[str, str]) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        bundle.core_v1.patch_namespaced_config_map(
            name=name,
            namespace=namespace,
            body={"data": data},
            _request_timeout=15,
        )
        return {"name": name, "namespace": namespace, "keys": sorted(data.keys())}
    except ApiException as error:
        raise _translate_api_exception(error, f"更新 ConfigMap {name}") from error
    finally:
        bundle.close()


def list_secrets(cluster: K8sCluster, namespace: str, reveal_values: bool = False) -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.core_v1.list_namespaced_secret(namespace=namespace, _request_timeout=15)
        items: list[dict[str, Any]] = []
        for item in response.items or []:
            raw_data = dict(item.data or {})
            decoded: dict[str, str] = {}
            for key, value in raw_data.items():
                if reveal_values:
                    try:
                        decoded[key] = base64.b64decode(value).decode("utf-8", errors="replace")
                    except Exception:
                        decoded[key] = "<二进制数据>"
                else:
                    decoded[key] = "••••••••"
            items.append(
                {
                    "name": item.metadata.name,
                    "namespace": item.metadata.namespace,
                    "type": str(item.type or "Opaque"),
                    "keys": sorted(raw_data.keys()),
                    "data": decoded,
                    "created_at": _format_timestamp(item.metadata.creation_timestamp),
                }
            )
        return items
    except ApiException as error:
        raise _translate_api_exception(error, "获取 Secret 列表") from error
    finally:
        bundle.close()


def list_events(cluster: K8sCluster, namespace: str, involved_name: str = "") -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        field_selector = f"involvedObject.name={involved_name}" if involved_name else ""
        response = bundle.core_v1.list_namespaced_event(
            namespace=namespace,
            field_selector=field_selector,
            _request_timeout=15,
        )
        items = [
            {
                "name": event.metadata.name,
                "type": str(event.type or ""),
                "reason": str(event.reason or ""),
                "message": str(event.message or ""),
                "count": int(event.count or 1),
                "involved_kind": str(event.involved_object.kind or ""),
                "involved_name": str(event.involved_object.name or ""),
                "last_timestamp": _format_timestamp(event.last_timestamp or event.event_time or event.metadata.creation_timestamp),
            }
            for event in (response.items or [])
        ]
        items.sort(key=lambda item: item["last_timestamp"], reverse=True)
        return items[:200]
    except ApiException as error:
        raise _translate_api_exception(error, "获取事件列表") from error
    finally:
        bundle.close()


def _dispatch_resource_read(bundle: K8sClientBundle, namespace: str, kind: str, name: str):
    if kind in WORKLOAD_KINDS:
        return _read_workload_object(bundle, namespace, kind, name)
    if kind == "Pod":
        return bundle.core_v1.read_namespaced_pod(name=name, namespace=namespace, _request_timeout=15)
    if kind == "Service":
        return bundle.core_v1.read_namespaced_service(name=name, namespace=namespace, _request_timeout=15)
    if kind == "ConfigMap":
        return bundle.core_v1.read_namespaced_config_map(name=name, namespace=namespace, _request_timeout=15)
    if kind == "Secret":
        return bundle.core_v1.read_namespaced_secret(name=name, namespace=namespace, _request_timeout=15)
    if kind == "ServiceAccount":
        return bundle.core_v1.read_namespaced_service_account(name=name, namespace=namespace, _request_timeout=15)
    if kind == "Job":
        return bundle.batch_v1.read_namespaced_job(name=name, namespace=namespace, _request_timeout=15)
    if kind == "CronJob":
        return bundle.batch_v1.read_namespaced_cron_job(name=name, namespace=namespace, _request_timeout=15)
    if kind == "Ingress":
        return bundle.networking_v1.read_namespaced_ingress(name=name, namespace=namespace, _request_timeout=15)
    if kind == "Role":
        return bundle.rbac_v1.read_namespaced_role(name=name, namespace=namespace, _request_timeout=15)
    if kind == "RoleBinding":
        return bundle.rbac_v1.read_namespaced_role_binding(name=name, namespace=namespace, _request_timeout=15)
    raise K8sPluginError(f"暂不支持读取该资源类型：{kind}", 400)


def get_resource_yaml(cluster: K8sCluster, namespace: str, kind: str, name: str) -> str:
    bundle = build_k8s_client(cluster)
    try:
        obj = _dispatch_resource_read(bundle, namespace, kind, name)
        raw_dict = bundle.api_client.sanitize_for_serialization(obj)
        return yaml.safe_dump(_sanitize_object_dict(raw_dict), allow_unicode=True, sort_keys=False)
    except ApiException as error:
        raise _translate_api_exception(error, f"读取 {kind}/{name} YAML") from error
    finally:
        bundle.close()


def _apply_single_document(
    bundle: K8sClientBundle,
    document: dict[str, Any],
    default_namespace: str,
    dry_run: bool,
) -> dict[str, Any]:
    kind = str(document.get("kind") or "")
    metadata = document.setdefault("metadata", {})
    name = str(metadata.get("name") or "")
    namespace = str(metadata.get("namespace") or default_namespace)
    if not kind or not name:
        raise K8sPluginError("YAML 清单必须包含 kind 与 metadata.name 字段。", 400)
    metadata["namespace"] = namespace

    before_yaml = ""
    exists = False
    try:
        existing_obj = _dispatch_resource_read(bundle, namespace, kind, name)
        before_yaml = yaml.safe_dump(
            _sanitize_object_dict(bundle.api_client.sanitize_for_serialization(existing_obj)),
            allow_unicode=True,
            sort_keys=False,
        )
        exists = True
    except ApiException as error:
        if error.status != 404:
            raise _translate_api_exception(error, f"预检 {kind}/{name}") from error

    dry_run_param = "All" if dry_run else None
    try:
        if kind == "Deployment":
            result_obj = (
                bundle.apps_v1.patch_namespaced_deployment(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.apps_v1.create_namespaced_deployment(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "StatefulSet":
            result_obj = (
                bundle.apps_v1.patch_namespaced_stateful_set(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.apps_v1.create_namespaced_stateful_set(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "DaemonSet":
            result_obj = (
                bundle.apps_v1.patch_namespaced_daemon_set(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.apps_v1.create_namespaced_daemon_set(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "Service":
            result_obj = (
                bundle.core_v1.patch_namespaced_service(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.core_v1.create_namespaced_service(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "ConfigMap":
            result_obj = (
                bundle.core_v1.patch_namespaced_config_map(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.core_v1.create_namespaced_config_map(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "Secret":
            result_obj = (
                bundle.core_v1.patch_namespaced_secret(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.core_v1.create_namespaced_secret(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "ServiceAccount":
            result_obj = (
                bundle.core_v1.patch_namespaced_service_account(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.core_v1.create_namespaced_service_account(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "Job":
            result_obj = (
                bundle.batch_v1.patch_namespaced_job(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.batch_v1.create_namespaced_job(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "CronJob":
            result_obj = (
                bundle.batch_v1.patch_namespaced_cron_job(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.batch_v1.create_namespaced_cron_job(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "Ingress":
            result_obj = (
                bundle.networking_v1.patch_namespaced_ingress(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.networking_v1.create_namespaced_ingress(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "Role":
            result_obj = (
                bundle.rbac_v1.patch_namespaced_role(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.rbac_v1.create_namespaced_role(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        elif kind == "RoleBinding":
            result_obj = (
                bundle.rbac_v1.patch_namespaced_role_binding(name=name, namespace=namespace, body=document, dry_run=dry_run_param)
                if exists
                else bundle.rbac_v1.create_namespaced_role_binding(namespace=namespace, body=document, dry_run=dry_run_param)
            )
        else:
            raise K8sPluginError(f"暂不支持通过在线 Apply 操作的资源类型：{kind}", 400)
    except ApiException as error:
        raise _translate_api_exception(error, f"应用 {kind}/{name}") from error

    after_yaml = yaml.safe_dump(
        _sanitize_object_dict(bundle.api_client.sanitize_for_serialization(result_obj)),
        allow_unicode=True,
        sort_keys=False,
    )
    diff_lines = list(
        difflib.unified_diff(
            before_yaml.splitlines(),
            after_yaml.splitlines(),
            fromfile=f"{kind}/{name} (当前)",
            tofile=f"{kind}/{name} (变更后)",
            lineterm="",
        )
    )
    return {
        "kind": kind,
        "name": name,
        "namespace": namespace,
        "operation": "update" if exists else "create",
        "dry_run": dry_run,
        "diff": "\n".join(diff_lines),
        "before_yaml": before_yaml,
        "after_yaml": after_yaml,
    }


def apply_manifest_yaml(
    cluster: K8sCluster,
    default_namespace: str,
    manifest_yaml: str,
    *,
    dry_run: bool = False,
) -> list[dict[str, Any]]:
    try:
        documents = [doc for doc in yaml.safe_load_all(manifest_yaml) if isinstance(doc, dict)]
    except yaml.YAMLError as error:
        raise K8sPluginError(f"YAML 语法解析失败：{error}", 400) from error
    if not documents:
        raise K8sPluginError("YAML 清单为空，请至少提供一个有效的 Kubernetes 资源对象。", 400)
    bundle = build_k8s_client(cluster)
    try:
        return [
            _apply_single_document(bundle, document, default_namespace, dry_run)
            for document in documents
        ]
    finally:
        bundle.close()


def delete_resource(cluster: K8sCluster, namespace: str, kind: str, name: str) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        if kind == "Deployment":
            bundle.apps_v1.delete_namespaced_deployment(name=name, namespace=namespace, _request_timeout=15)
        elif kind == "StatefulSet":
            bundle.apps_v1.delete_namespaced_stateful_set(name=name, namespace=namespace, _request_timeout=15)
        elif kind == "DaemonSet":
            bundle.apps_v1.delete_namespaced_daemon_set(name=name, namespace=namespace, _request_timeout=15)
        elif kind == "Pod":
            bundle.core_v1.delete_namespaced_pod(name=name, namespace=namespace, _request_timeout=15)
        elif kind == "Job":
            bundle.batch_v1.delete_namespaced_job(name=name, namespace=namespace, propagation_policy="Background", _request_timeout=15)
        elif kind == "CronJob":
            bundle.batch_v1.delete_namespaced_cron_job(name=name, namespace=namespace, _request_timeout=15)
        elif kind == "Service":
            bundle.core_v1.delete_namespaced_service(name=name, namespace=namespace, _request_timeout=15)
        elif kind == "ConfigMap":
            bundle.core_v1.delete_namespaced_config_map(name=name, namespace=namespace, _request_timeout=15)
        elif kind == "Secret":
            bundle.core_v1.delete_namespaced_secret(name=name, namespace=namespace, _request_timeout=15)
        elif kind == "Ingress":
            bundle.networking_v1.delete_namespaced_ingress(name=name, namespace=namespace, _request_timeout=15)
        else:
            raise K8sPluginError(f"不支持删除该资源类型：{kind}", 400)
        return {"kind": kind, "name": name, "namespace": namespace}
    except ApiException as error:
        raise _translate_api_exception(error, f"删除 {kind}/{name}") from error
    finally:
        bundle.close()


def diagnose_workload(cluster: K8sCluster, namespace: str, kind: str, name: str) -> dict[str, Any]:
    detail = get_workload_detail(cluster, namespace, kind, name)
    workload = detail["workload"]
    pods = detail["pods"]
    warning_events = [event for event in detail["events"] if event["type"] == "Warning"]
    abnormal_pods = [pod for pod in pods if not pod["healthy"]]

    findings: list[str] = []
    suggestions: list[str] = []
    error_logs: list[dict[str, str]] = []

    if workload["health"] == "healthy":
        findings.append(f"工作负载 {kind}/{name} 当前健康（{workload['ready_replicas']}/{workload['desired_replicas']} Ready）。")
    else:
        findings.append(
            f"工作负载 {kind}/{name} 处于异常或变更状态（{workload['ready_replicas']}/{workload['desired_replicas']} Ready）。"
        )

    for pod in abnormal_pods[:3]:
        last_termination = pod.get("last_termination")
        if last_termination and last_termination.get("reason") == "OOMKilled":
            findings.append(
                f"Pod {pod['name']} 容器 {last_termination['container']} 因内存超限触发 OOMKilled（Exit Code {last_termination['exit_code']}）。"
            )
            suggestions.append("建议适当提高容器 limits.memory 配置，或回滚至上一个稳定 Revision。")
        elif pod["status"] in ("ImagePullBackOff", "ErrImagePull"):
            findings.append(f"Pod {pod['name']} 拉取镜像失败（{pod['status']}）。")
            suggestions.append("请核查目标镜像 Tag 是否存在、CPU 架构是否匹配以及命名空间下 imagePullSecrets 是否有效。")
        else:
            findings.append(f"Pod {pod['name']} 当前状态为 {pod['status']}（累计重启 {pod['restarts']} 次）。")

        first_container = pod["containers"][0]["name"] if pod["containers"] else ""
        try:
            log_text = get_pod_logs(
                cluster,
                namespace,
                pod["name"],
                container=first_container,
                tail_lines=80,
                previous=pod["restarts"] > 0,
            )
            error_logs.append({"pod": pod["name"], "container": first_container, "tail": log_text[-2000:]})
        except K8sPluginError:
            pass

    if not suggestions and abnormal_pods:
        suggestions.append("建议查看最新异常 Pod 日志与 Warning 事件，确认启动配置或依赖连通性。")

    previous_revision = detail["revisions"][1] if len(detail["revisions"]) >= 2 else None
    return {
        "cluster": cluster.slug,
        "namespace": namespace,
        "kind": kind,
        "name": name,
        "health": workload["health"],
        "ready": f"{workload['ready_replicas']}/{workload['desired_replicas']}",
        "findings": findings,
        "suggestions": list(dict.fromkeys(suggestions)),
        "abnormal_pods": abnormal_pods,
        "warning_events": warning_events[:15],
        "error_logs": error_logs,
        "rollback_candidate": previous_revision,
    }


def find_workloads_using_image(image_query: str) -> list[dict[str, Any]]:
    needle = image_query.strip()
    if not needle:
        return []
    matches: list[dict[str, Any]] = []
    for cluster in K8sCluster.objects.filter(enabled=True):
        bundle = build_k8s_client(cluster)
        try:
            for kind, items in (
                ("Deployment", bundle.apps_v1.list_deployment_for_all_namespaces(_request_timeout=15).items or []),
                ("StatefulSet", bundle.apps_v1.list_stateful_set_for_all_namespaces(_request_timeout=15).items or []),
                ("DaemonSet", bundle.apps_v1.list_daemon_set_for_all_namespaces(_request_timeout=15).items or []),
            ):
                for item in items:
                    summary = _serialize_workload(item, kind)
                    matched_images = [img for img in summary["images"] if needle in img]
                    if matched_images:
                        matches.append(
                            {
                                "cluster_id": cluster.id,
                                "cluster_slug": cluster.slug,
                                "cluster_name": cluster.name,
                                "environment": cluster.environment,
                                "namespace": summary["namespace"],
                                "kind": kind,
                                "name": summary["name"],
                                "ready": f"{summary['ready_replicas']}/{summary['desired_replicas']}",
                                "images": matched_images,
                            }
                        )
        except Exception:
            continue
        finally:
            bundle.close()
    return matches


def upsert_image_pull_secret(
    cluster: K8sCluster,
    namespace: str,
    secret_name: str,
    registry: str,
    username: str,
    password: str,
) -> dict[str, Any]:
    auth_token = base64.b64encode(f"{username}:{password}".encode("utf-8")).decode("utf-8")
    docker_config = {
        "auths": {
            registry: {
                "username": username,
                "password": password,
                "auth": auth_token,
            }
        }
    }
    encoded_config = base64.b64encode(json.dumps(docker_config).encode("utf-8")).decode("utf-8")
    body = {
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {"name": secret_name, "namespace": namespace},
        "type": "kubernetes.io/dockerconfigjson",
        "data": {".dockerconfigjson": encoded_config},
    }
    bundle = build_k8s_client(cluster)
    try:
        try:
            bundle.core_v1.read_namespaced_secret(name=secret_name, namespace=namespace, _request_timeout=15)
            bundle.core_v1.patch_namespaced_secret(name=secret_name, namespace=namespace, body=body, _request_timeout=15)
            operation = "updated"
        except ApiException as error:
            if error.status != 404:
                raise
            bundle.core_v1.create_namespaced_secret(namespace=namespace, body=body, _request_timeout=15)
            operation = "created"
        return {
            "cluster": cluster.slug,
            "namespace": namespace,
            "secret_name": secret_name,
            "registry": registry,
            "operation": operation,
        }
    except ApiException as error:
        raise _translate_api_exception(error, f"同步镜像拉取密钥 {secret_name}") from error
    finally:
        bundle.close()


def list_custom_objects(
    cluster: K8sCluster,
    namespace: str,
    *,
    group: str,
    version: str,
    plural: str,
    label_selector: str = "",
    field_selector: str = "",
) -> list[dict[str, Any]]:
    bundle = build_k8s_client(cluster)
    try:
        kwargs: dict[str, Any] = {
            "group": group,
            "version": version,
            "namespace": namespace,
            "plural": plural,
            "_request_timeout": 15,
        }
        if label_selector:
            kwargs["label_selector"] = label_selector
        if field_selector:
            kwargs["field_selector"] = field_selector
        response = bundle.custom_objects.list_namespaced_custom_object(**kwargs)
        items = response.get("items") or [] if isinstance(response, dict) else []
        return [item for item in items if isinstance(item, dict)]
    except ApiException as error:
        raise _translate_api_exception(error, f"获取自定义资源 {group}/{version}/{plural} 列表") from error
    finally:
        bundle.close()


def get_custom_object(
    cluster: K8sCluster,
    namespace: str,
    *,
    group: str,
    version: str,
    plural: str,
    name: str,
) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        response = bundle.custom_objects.get_namespaced_custom_object(
            group=group,
            version=version,
            namespace=namespace,
            plural=plural,
            name=name,
            _request_timeout=15,
        )
        return response if isinstance(response, dict) else {}
    except ApiException as error:
        raise _translate_api_exception(error, f"获取自定义资源 {plural}/{name}") from error
    finally:
        bundle.close()


def proxy_service_request(
    cluster: K8sCluster,
    namespace: str,
    service_name: str,
    port: int | str,
    path: str,
    *,
    scheme: str = "http",
    method: str = "GET",
    query_params: list[tuple[str, str]] | dict[str, Any] | None = None,
    headers: dict[str, str] | None = None,
    body: Any = None,
    timeout: int = 20,
) -> dict[str, Any]:
    normalized_scheme = scheme.strip().lower() or "http"
    normalized_path = path.lstrip("/")
    resource_path = (
        f"/api/v1/namespaces/{namespace}/services/"
        f"{normalized_scheme}:{service_name}:{port}/proxy/{normalized_path}"
    )
    query_tuples: list[tuple[str, str]] = []
    if isinstance(query_params, dict):
        for key, value in query_params.items():
            if value is None:
                continue
            if isinstance(value, (list, tuple)):
                for item in value:
                    query_tuples.append((str(key), str(item)))
            else:
                query_tuples.append((str(key), str(value)))
    elif query_params:
        query_tuples = [(str(key), str(value)) for key, value in query_params]

    header_params = {"Accept": "application/json, text/plain, */*"}
    if headers:
        for key, value in headers.items():
            if value is not None:
                header_params[str(key)] = str(value)

    bundle = build_k8s_client(cluster)
    raw_response = None
    try:
        if hasattr(bundle.api_client, "param_serialize"):
            serialized = bundle.api_client.param_serialize(
                method=method.upper(),
                resource_path=resource_path,
                query_params=query_tuples,
                header_params=header_params,
                body=body,
                auth_settings=["BearerToken"],
            )
            raw_response = bundle.api_client.call_api(*serialized, _request_timeout=timeout)
            raw_data = raw_response.read()
        else:
            raw_response = bundle.api_client.call_api(
                resource_path,
                method.upper(),
                query_params=query_tuples,
                header_params=header_params,
                body=body,
                auth_settings=["BearerToken"],
                response_type=None,
                _preload_content=False,
                _request_timeout=timeout,
            )
            raw_data = raw_response.data if hasattr(raw_response, "data") else raw_response.read()
        status_code = int(getattr(raw_response, "status", 200))
        text_body = raw_data.decode("utf-8", errors="replace") if isinstance(raw_data, (bytes, bytearray)) else str(raw_data or "")
        response_headers = dict(raw_response.headers) if hasattr(raw_response, "headers") else {}
        return {
            "status": status_code,
            "headers": response_headers,
            "body": text_body,
        }
    except ApiException as error:
        raise _translate_api_exception(error, f"代理访问服务 {namespace}/{service_name}:{port}") from error
    finally:
        if raw_response is not None and hasattr(raw_response, "release_conn"):
            raw_response.release_conn()
        bundle.close()


def parse_cpu_millicores(quantity: Any) -> int:
    raw = str(quantity or "").strip()
    if not raw:
        return 0
    matched = CPU_QUANTITY_PATTERN.match(raw)
    if not matched:
        return 0
    value = float(matched.group(1))
    unit = matched.group(2) or ""
    if unit == "n":
        return int(round(value / 1_000_000))
    if unit == "u":
        return int(round(value / 1_000))
    if unit == "m":
        return int(round(value))
    if unit == "k":
        return int(round(value * 1_000_000))
    if unit == "M":
        return int(round(value * 1_000_000_000))
    if unit == "G":
        return int(round(value * 1_000_000_000_000))
    return int(round(value * 1000))


def parse_memory_mib(quantity: Any) -> int:
    raw = str(quantity or "").strip()
    if not raw:
        return 0
    matched = MEMORY_QUANTITY_PATTERN.match(raw)
    if not matched:
        return 0
    value = float(matched.group(1))
    unit = matched.group(2) or ""
    binary_multipliers = {
        "Ki": 1 / 1024,
        "Mi": 1,
        "Gi": 1024,
        "Ti": 1024 * 1024,
        "Pi": 1024 * 1024 * 1024,
        "Ei": 1024 * 1024 * 1024 * 1024,
    }
    decimal_multipliers = {
        "k": 1000 / (1024 * 1024),
        "K": 1000 / (1024 * 1024),
        "M": 1_000_000 / (1024 * 1024),
        "G": 1_000_000_000 / (1024 * 1024),
        "T": 1_000_000_000_000 / (1024 * 1024),
        "P": 1_000_000_000_000_000 / (1024 * 1024),
        "E": 1_000_000_000_000_000_000 / (1024 * 1024),
        "m": 1 / (1000 * 1024 * 1024),
    }
    if unit in binary_multipliers:
        return int(round(value * binary_multipliers[unit]))
    if unit in decimal_multipliers:
        return int(round(value * decimal_multipliers[unit]))
    return int(round(value / (1024 * 1024)))


def ensure_namespace(
    cluster: K8sCluster,
    namespace: str,
    *,
    labels: dict[str, str] | None = None,
    annotations: dict[str, str] | None = None,
) -> dict[str, Any]:
    target = namespace.strip()
    if not target:
        raise K8sPluginError("命名空间名称不能为空。", 400)
    metadata: dict[str, Any] = {"name": target}
    if labels:
        metadata["labels"] = {str(key): str(val) for key, val in labels.items()}
    if annotations:
        metadata["annotations"] = {str(key): str(val) for key, val in annotations.items()}
    body = {"apiVersion": "v1", "kind": "Namespace", "metadata": metadata}
    bundle = build_k8s_client(cluster)
    try:
        exists = True
        try:
            bundle.core_v1.read_namespace(name=target, _request_timeout=15)
        except ApiException as error:
            if error.status == 404:
                exists = False
            else:
                raise
        if exists:
            if labels or annotations:
                bundle.core_v1.patch_namespace(name=target, body={"metadata": metadata}, _request_timeout=15)
            operation = "update"
        else:
            bundle.core_v1.create_namespace(body=body, _request_timeout=15)
            operation = "create"
        return {"namespace": target, "operation": operation}
    except ApiException as error:
        raise _translate_api_exception(error, f"创建或更新命名空间 {target}") from error
    finally:
        bundle.close()


def delete_namespace(cluster: K8sCluster, namespace: str) -> dict[str, Any]:
    target = namespace.strip()
    if not target:
        raise K8sPluginError("命名空间名称不能为空。", 400)
    if target in PROTECTED_NAMESPACES:
        raise K8sPluginError(f"禁止删除受保护的系统命名空间：{target}", 400)
    bundle = build_k8s_client(cluster)
    try:
        try:
            bundle.core_v1.delete_namespace(name=target, _request_timeout=15)
            deleted = True
        except ApiException as error:
            if error.status == 404:
                deleted = False
            else:
                raise
        return {"namespace": target, "deleted": deleted}
    except ApiException as error:
        raise _translate_api_exception(error, f"删除命名空间 {target}") from error
    finally:
        bundle.close()


def apply_custom_object(
    cluster: K8sCluster,
    namespace: str,
    *,
    group: str,
    version: str,
    plural: str,
    name: str,
    body: dict[str, Any],
) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        exists = True
        try:
            bundle.custom_objects.get_namespaced_custom_object(
                group=group,
                version=version,
                namespace=namespace,
                plural=plural,
                name=name,
                _request_timeout=15,
            )
        except ApiException as error:
            if error.status == 404:
                exists = False
            else:
                raise
        if exists:
            result = bundle.custom_objects.patch_namespaced_custom_object(
                group=group,
                version=version,
                namespace=namespace,
                plural=plural,
                name=name,
                body=body,
                _request_timeout=15,
            )
            operation = "update"
        else:
            result = bundle.custom_objects.create_namespaced_custom_object(
                group=group,
                version=version,
                namespace=namespace,
                plural=plural,
                body=body,
                _request_timeout=15,
            )
            operation = "create"
        return {
            "group": group,
            "version": version,
            "plural": plural,
            "namespace": namespace,
            "name": name,
            "operation": operation,
            "object": result if isinstance(result, dict) else {},
        }
    except ApiException as error:
        raise _translate_api_exception(error, f"应用自定义资源 {plural}/{name}") from error
    finally:
        bundle.close()


def delete_custom_object(
    cluster: K8sCluster,
    namespace: str,
    *,
    group: str,
    version: str,
    plural: str,
    name: str,
) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        try:
            bundle.custom_objects.delete_namespaced_custom_object(
                group=group,
                version=version,
                namespace=namespace,
                plural=plural,
                name=name,
                _request_timeout=15,
            )
            deleted = True
        except ApiException as error:
            if error.status == 404:
                deleted = False
            else:
                raise
        return {
            "group": group,
            "version": version,
            "plural": plural,
            "namespace": namespace,
            "name": name,
            "deleted": deleted,
        }
    except ApiException as error:
        raise _translate_api_exception(error, f"删除自定义资源 {plural}/{name}") from error
    finally:
        bundle.close()


def has_crd(cluster: K8sCluster, group: str, version: str, plural: str) -> bool:
    bundle = build_k8s_client(cluster)
    try:
        bundle.custom_objects.list_cluster_custom_object(
            group=group,
            version=version,
            plural=plural,
            limit=1,
            _request_timeout=10,
        )
        return True
    except ApiException as error:
        if error.status in (404, 405):
            return False
        raise _translate_api_exception(error, f"检测自定义资源 {group}/{version}/{plural}") from error
    finally:
        bundle.close()


def get_cluster_capacity_metrics(cluster: K8sCluster) -> dict[str, Any]:
    bundle = build_k8s_client(cluster)
    try:
        nodes_response = bundle.core_v1.list_node(_request_timeout=15)
        pods_response = bundle.core_v1.list_pod_for_all_namespaces(_request_timeout=20)
        metrics_by_node: dict[str, dict[str, int]] = {}
        metrics_available = False
        try:
            metrics_response = bundle.custom_objects.list_cluster_custom_object(
                group="metrics.k8s.io",
                version="v1beta1",
                plural="nodes",
                _request_timeout=10,
            )
            for item in (metrics_response.get("items") or []) if isinstance(metrics_response, dict) else []:
                if not isinstance(item, dict):
                    continue
                node_name = str((item.get("metadata") or {}).get("name") or "")
                usage = item.get("usage") or {}
                if node_name:
                    metrics_by_node[node_name] = {
                        "cpu_millicores": parse_cpu_millicores(usage.get("cpu")),
                        "memory_mib": parse_memory_mib(usage.get("memory")),
                    }
            metrics_available = bool(metrics_by_node)
        except ApiException:
            metrics_available = False

        nodes_summary: list[dict[str, Any]] = []
        total_cpu_millicores = 0
        total_memory_mib = 0
        total_pods_allocatable = 0
        actual_cpu_millicores = 0
        actual_memory_mib = 0
        ready_schedulable_nodes = 0
        architectures: set[str] = set()

        for node in nodes_response.items or []:
            ready = any(
                condition.type == "Ready" and condition.status == "True"
                for condition in (node.status.conditions or [])
            )
            schedulable = ready and not bool(node.spec.unschedulable)
            allocatable = dict(node.status.allocatable or {})
            node_cpu_m = parse_cpu_millicores(allocatable.get("cpu"))
            node_mem_mib = parse_memory_mib(allocatable.get("memory"))
            node_pods = int(str(allocatable.get("pods") or "0") or 0)
            arch = str(getattr(node.status.node_info, "architecture", "") or "")
            if arch:
                architectures.add(arch)
            node_usage = metrics_by_node.get(node.metadata.name, {})
            if schedulable:
                ready_schedulable_nodes += 1
                total_cpu_millicores += node_cpu_m
                total_memory_mib += node_mem_mib
                total_pods_allocatable += node_pods
                actual_cpu_millicores += node_usage.get("cpu_millicores", 0)
                actual_memory_mib += node_usage.get("memory_mib", 0)
            nodes_summary.append(
                {
                    "name": node.metadata.name,
                    "ready": ready,
                    "schedulable": schedulable,
                    "architecture": arch,
                    "cpu_allocatable_millicores": node_cpu_m,
                    "memory_allocatable_mib": node_mem_mib,
                    "pods_allocatable": node_pods,
                    "cpu_usage_millicores": node_usage.get("cpu_millicores"),
                    "memory_usage_mib": node_usage.get("memory_mib"),
                }
            )

        requested_by_namespace: dict[str, dict[str, int]] = {}
        total_requested_cpu_m = 0
        total_requested_mem_mib = 0
        total_active_pods = 0

        for pod in pods_response.items or []:
            phase = str(getattr(pod.status, "phase", "") or "")
            if phase in ("Succeeded", "Failed"):
                continue
            namespace = str(pod.metadata.namespace or "default")
            pod_cpu_m = 0
            pod_mem_mib = 0
            for container in pod.spec.containers or []:
                requests = (container.resources.requests if container.resources else None) or {}
                pod_cpu_m += parse_cpu_millicores(requests.get("cpu"))
                pod_mem_mib += parse_memory_mib(requests.get("memory"))
            bucket = requested_by_namespace.setdefault(
                namespace,
                {"cpu_millicores": 0, "memory_mib": 0, "pods": 0},
            )
            bucket["cpu_millicores"] += pod_cpu_m
            bucket["memory_mib"] += pod_mem_mib
            bucket["pods"] += 1
            total_requested_cpu_m += pod_cpu_m
            total_requested_mem_mib += pod_mem_mib
            total_active_pods += 1

        return {
            "node_count": len(nodes_summary),
            "ready_schedulable_nodes": ready_schedulable_nodes,
            "architectures": sorted(architectures),
            "metrics_available": metrics_available,
            "total_cpu_millicores": total_cpu_millicores,
            "total_memory_mib": total_memory_mib,
            "total_pods_allocatable": total_pods_allocatable,
            "requested_cpu_millicores": total_requested_cpu_m,
            "requested_memory_mib": total_requested_mem_mib,
            "active_pods": total_active_pods,
            "actual_cpu_millicores": actual_cpu_millicores if metrics_available else None,
            "actual_memory_mib": actual_memory_mib if metrics_available else None,
            "requested_by_namespace": requested_by_namespace,
            "nodes": nodes_summary,
        }
    except ApiException as error:
        raise _translate_api_exception(error, "采集集群容量与资源占用指标") from error
    finally:
        bundle.close()
