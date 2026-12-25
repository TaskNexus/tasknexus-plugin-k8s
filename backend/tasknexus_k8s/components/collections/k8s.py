from __future__ import annotations

import json
import shlex
from typing import Any

from pipeline.component_framework.component import Component
from pipeline.core.data.base import DataObject
from pipeline.core.flow.activity import Service
from pipeline.core.flow.io import BooleanItemSchema, IntItemSchema, StringItemSchema

from tasks.models import TaskInstance

from tasknexus_k8s.client import (
    apply_manifest_yaml,
    restart_workload,
    run_job,
    scale_workload,
    set_workload_images,
    undo_workload_rollout,
    wait_workload_ready,
)
from tasknexus_k8s.exceptions import K8sPluginError
from tasknexus_k8s.models import K8sAuditLog, K8sCluster
from tasknexus_k8s.permissions import assert_namespace_allowed, record_audit_log


def _parse_bool(value: Any, default: bool = False) -> bool:
    if value in (None, ""):
        return default
    if isinstance(value, bool):
        return value
    return str(value).strip().lower() in ("1", "true", "yes", "on")


def _parse_int(value: Any, default: int) -> int:
    if value in (None, ""):
        return default
    return int(str(value).strip())


def _parse_string_list(raw_value: Any) -> list[str] | None:
    if raw_value in (None, ""):
        return None
    if isinstance(raw_value, list):
        return [str(item) for item in raw_value]
    text = str(raw_value).strip()
    if not text:
        return None
    if text.startswith("["):
        parsed = json.loads(text)
        if isinstance(parsed, list):
            return [str(item) for item in parsed]
    return shlex.split(text)


def _resolve_task_context(parent_data: DataObject):
    root_pipeline_id = parent_data.get_one_of_inputs("tn_pipeline_id") or parent_data.get_one_of_inputs("root_pipeline_id")
    if not root_pipeline_id:
        return None, None, None
    task = (
        TaskInstance.objects.select_related("workflow__project", "created_by")
        .filter(pipeline_id=root_pipeline_id)
        .first()
    )
    if task is None:
        return None, None, None
    return task, getattr(task.workflow, "project", None), task.created_by


def _resolve_cluster(cluster_ref: str) -> K8sCluster:
    cleaned = str(cluster_ref or "").strip()
    if not cleaned:
        raise K8sPluginError("必须指定目标 Kubernetes 集群（slug 或 ID）。", 400)
    if cleaned.isdigit():
        cluster = K8sCluster.objects.filter(id=int(cleaned)).first()
    else:
        cluster = K8sCluster.objects.filter(slug=cleaned).first()
    if cluster is None:
        raise K8sPluginError(f"未找到指定的 Kubernetes 集群：{cleaned}", 404)
    return cluster


def _parse_workload_target(raw_kind: str, raw_name: str) -> tuple[str, str]:
    cleaned_name = str(raw_name or "").strip()
    cleaned_kind = str(raw_kind or "Deployment").strip() or "Deployment"
    if "/" in cleaned_name:
        prefix, name_part = cleaned_name.split("/", 1)
        mapping = {
            "deployment": "Deployment",
            "deploy": "Deployment",
            "statefulset": "StatefulSet",
            "sts": "StatefulSet",
            "daemonset": "DaemonSet",
            "ds": "DaemonSet",
        }
        cleaned_kind = mapping.get(prefix.lower(), cleaned_kind)
        cleaned_name = name_part.strip()
    if not cleaned_name:
        raise K8sPluginError("必须指定目标工作负载名称。", 400)
    return cleaned_kind, cleaned_name


class K8sSetImageService(Service):
    def inputs_format(self):
        return [
            self.InputItem(name="目标集群", key="cluster", type="string", schema=StringItemSchema(description="集群 slug 或 ID")),
            self.InputItem(name="命名空间", key="namespace", type="string", schema=StringItemSchema(description="Kubernetes Namespace")),
            self.InputItem(name="工作负载类型", key="workload_kind", type="string", schema=StringItemSchema(description="Deployment / StatefulSet / DaemonSet")),
            self.InputItem(name="工作负载名称", key="workload_name", type="string", schema=StringItemSchema(description="工作负载名称，支持 deployment/name 格式")),
            self.InputItem(name="容器名称", key="container", type="string", schema=StringItemSchema(description="容器名称")),
            self.InputItem(name="目标镜像", key="image", type="string", schema=StringItemSchema(description="完整镜像地址含 Tag 或 Digest")),
            self.InputItem(name="等待就绪", key="wait_ready", type="boolean", schema=BooleanItemSchema(description="是否等待 Rollout 就绪")),
            self.InputItem(name="超时秒数", key="wait_timeout", type="int", schema=IntItemSchema(description="等待就绪超时时间（秒）")),
            self.InputItem(name="失败自动回滚", key="rollback_on_failure", type="boolean", schema=BooleanItemSchema(description="超时失败时是否自动回滚")),
        ]

    def outputs_format(self):
        return [
            self.OutputItem(name="更新前镜像", key="previous_image", type="string", schema=StringItemSchema(description="更新前镜像")),
            self.OutputItem(name="更新后镜像", key="updated_image", type="string", schema=StringItemSchema(description="更新后镜像")),
            self.OutputItem(name="新 Revision", key="revision", type="string", schema=StringItemSchema(description="Rollout Revision")),
            self.OutputItem(name="就绪副本数", key="ready_replicas", type="int", schema=IntItemSchema(description="就绪副本数")),
        ]

    def execute(self, data: DataObject, parent_data: DataObject) -> bool:
        task, project, operator = _resolve_task_context(parent_data)
        try:
            cluster = _resolve_cluster(data.get_one_of_inputs("cluster"))
            namespace = str(data.get_one_of_inputs("namespace") or cluster.default_namespace).strip()
            kind, name = _parse_workload_target(
                data.get_one_of_inputs("workload_kind") or "Deployment",
                data.get_one_of_inputs("workload_name") or "",
            )
            container = str(data.get_one_of_inputs("container") or "").strip()
            image = str(data.get_one_of_inputs("image") or "").strip()
            if not container or not image:
                raise K8sPluginError("必须提供容器名称与目标镜像地址。", 400)
            wait_ready = _parse_bool(data.get_one_of_inputs("wait_ready"), True)
            wait_timeout = _parse_int(data.get_one_of_inputs("wait_timeout"), 300)
            rollback_on_failure = _parse_bool(data.get_one_of_inputs("rollback_on_failure"), False)

            assert_namespace_allowed(operator, cluster, namespace, project)
            change_cause = f"TaskNexus Task #{task.id}" if task else "TaskNexus Workflow"
            result = set_workload_images(
                cluster,
                namespace,
                kind,
                name,
                {container: image},
                change_cause=change_cause,
            )
            ready_replicas = 0
            if wait_ready:
                try:
                    status_summary = wait_workload_ready(cluster, namespace, kind, name, timeout_seconds=wait_timeout)
                    ready_replicas = int(status_summary["ready_replicas"])
                except K8sPluginError as wait_error:
                    if rollback_on_failure and kind == "Deployment":
                        undo_workload_rollout(cluster, namespace, kind, name)
                        raise K8sPluginError(f"{wait_error.message} 已自动触发回滚至上一版本。", wait_error.status_code) from wait_error
                    raise

            data.set_outputs("previous_image", result["previous_images"].get(container, ""))
            data.set_outputs("updated_image", image)
            data.set_outputs("revision", result["revision"])
            data.set_outputs("ready_replicas", ready_replicas)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=operator,
                source=K8sAuditLog.Sources.WORKFLOW,
                task_id=task.id if task else None,
                action="workflow.set_image",
                namespace=namespace,
                resource_kind=kind,
                resource_name=name,
                summary=f"工作流更新 {kind}/{name} 容器 {container} 镜像为 {image}",
            )
            return True
        except K8sPluginError as error:
            data.outputs.ex_data = error.message
            return False


class K8sSetImageComponent(Component):
    name = "K8s 更新工作负载镜像"
    code = "k8s_set_image"
    category = "Kubernetes"
    bound_service = K8sSetImageService
    version = "1.0"
    description = "更新 Deployment/StatefulSet/DaemonSet 指定容器镜像，支持等待 Rollout 就绪与超时自动回滚。"
    icon = "icon-[ri--ship-2-line]"


class K8sRolloutService(Service):
    def inputs_format(self):
        return [
            self.InputItem(name="目标集群", key="cluster", type="string", schema=StringItemSchema(description="集群 slug 或 ID")),
            self.InputItem(name="命名空间", key="namespace", type="string", schema=StringItemSchema(description="Kubernetes Namespace")),
            self.InputItem(name="工作负载类型", key="workload_kind", type="string", schema=StringItemSchema(description="Deployment / StatefulSet / DaemonSet")),
            self.InputItem(name="工作负载名称", key="workload_name", type="string", schema=StringItemSchema(description="工作负载名称")),
            self.InputItem(name="操作动作", key="action", type="string", schema=StringItemSchema(description="restart / undo / scale")),
            self.InputItem(name="副本数", key="replicas", type="int", schema=IntItemSchema(description="action=scale 时的目标副本数")),
            self.InputItem(name="回滚版本号", key="revision", type="int", schema=IntItemSchema(description="action=undo 时可选指定 Revision")),
            self.InputItem(name="等待就绪", key="wait_ready", type="boolean", schema=BooleanItemSchema(description="是否等待操作就绪")),
            self.InputItem(name="超时秒数", key="wait_timeout", type="int", schema=IntItemSchema(description="等待超时时间（秒）")),
        ]

    def outputs_format(self):
        return [
            self.OutputItem(name="执行结果", key="result_summary", type="string", schema=StringItemSchema(description="执行摘要")),
        ]

    def execute(self, data: DataObject, parent_data: DataObject) -> bool:
        task, project, operator = _resolve_task_context(parent_data)
        try:
            cluster = _resolve_cluster(data.get_one_of_inputs("cluster"))
            namespace = str(data.get_one_of_inputs("namespace") or cluster.default_namespace).strip()
            kind, name = _parse_workload_target(
                data.get_one_of_inputs("workload_kind") or "Deployment",
                data.get_one_of_inputs("workload_name") or "",
            )
            action = str(data.get_one_of_inputs("action") or "restart").strip().lower()
            wait_ready = _parse_bool(data.get_one_of_inputs("wait_ready"), True)
            wait_timeout = _parse_int(data.get_one_of_inputs("wait_timeout"), 300)

            assert_namespace_allowed(operator, cluster, namespace, project)
            if action == "restart":
                restart_workload(cluster, namespace, kind, name)
                summary = f"已触发 {kind}/{name} 滚动重启"
            elif action == "undo":
                raw_revision = data.get_one_of_inputs("revision")
                target_revision = _parse_int(raw_revision, 0) or None
                undo_result = undo_workload_rollout(cluster, namespace, kind, name, target_revision=target_revision)
                summary = f"已回滚 {kind}/{name} 至 Revision #{undo_result['rolled_back_to_revision']}"
            elif action == "scale":
                replicas = _parse_int(data.get_one_of_inputs("replicas"), 1)
                scale_workload(cluster, namespace, kind, name, replicas)
                summary = f"已调整 {kind}/{name} 副本数为 {replicas}"
            else:
                raise K8sPluginError(f"不支持的 Rollout 动作：{action}（仅支持 restart / undo / scale）。", 400)

            if wait_ready:
                wait_workload_ready(cluster, namespace, kind, name, timeout_seconds=wait_timeout)

            data.set_outputs("result_summary", summary)
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=operator,
                source=K8sAuditLog.Sources.WORKFLOW,
                task_id=task.id if task else None,
                action=f"workflow.rollout_{action}",
                namespace=namespace,
                resource_kind=kind,
                resource_name=name,
                summary=summary,
            )
            return True
        except K8sPluginError as error:
            data.outputs.ex_data = error.message
            return False


class K8sRolloutComponent(Component):
    name = "K8s 工作负载发布控制"
    code = "k8s_rollout"
    category = "Kubernetes"
    bound_service = K8sRolloutService
    version = "1.0"
    description = "对 Kubernetes 工作负载执行滚动重启、历史版本回滚或副本数扩缩容。"
    icon = "icon-[ri--restart-line]"


class K8sRunJobService(Service):
    def inputs_format(self):
        return [
            self.InputItem(name="目标集群", key="cluster", type="string", schema=StringItemSchema(description="集群 slug 或 ID")),
            self.InputItem(name="命名空间", key="namespace", type="string", schema=StringItemSchema(description="Kubernetes Namespace")),
            self.InputItem(name="Job 名称前缀", key="job_name", type="string", schema=StringItemSchema(description="Job 名称前缀")),
            self.InputItem(name="执行模式", key="run_mode", type="string", schema=StringItemSchema(description="auto / force / skip")),
            self.InputItem(name="源 Deployment", key="source_deployment", type="string", schema=StringItemSchema(description="从现有 Deployment 派生 Job（可选）")),
            self.InputItem(name="源容器名称", key="source_container", type="string", schema=StringItemSchema(description="源 Deployment 容器名称")),
            self.InputItem(name="覆盖镜像", key="image", type="string", schema=StringItemSchema(description="覆盖镜像地址")),
            self.InputItem(name="启动参数", key="args", type="string", schema=StringItemSchema(description="容器 args（空格分隔或 JSON 数组）")),
            self.InputItem(name="状态指纹哈希", key="watch_hash", type="string", schema=StringItemSchema(description="变更指纹 SHA256，与 Annotation 一致时 auto 模式跳过")),
            self.InputItem(name="状态 Annotation 键", key="state_annotation", type="string", schema=StringItemSchema(description="记录指纹的 Deployment Annotation 键")),
            self.InputItem(name="自定义 Job YAML", key="manifest_yaml", type="string", schema=StringItemSchema(description="可选自定义 batch/v1 Job YAML")),
            self.InputItem(name="重试次数", key="backoff_limit", type="int", schema=IntItemSchema(description="backoffLimit")),
            self.InputItem(name="完成后保留秒数", key="ttl_seconds_after_finished", type="int", schema=IntItemSchema(description="ttlSecondsAfterFinished")),
            self.InputItem(name="超时秒数", key="wait_timeout", type="int", schema=IntItemSchema(description="等待完成超时（秒）")),
        ]

    def outputs_format(self):
        return [
            self.OutputItem(name="执行状态", key="status", type="string", schema=StringItemSchema(description="succeeded / skipped")),
            self.OutputItem(name="Job 名称", key="job_name", type="string", schema=StringItemSchema(description="创建的 Job 名称")),
            self.OutputItem(name="指纹哈希", key="watch_hash", type="string", schema=StringItemSchema(description="本次记录的指纹哈希")),
            self.OutputItem(name="Job 日志", key="logs", type="string", schema=StringItemSchema(description="Job Pod 日志输出")),
        ]

    def execute(self, data: DataObject, parent_data: DataObject) -> bool:
        task, project, operator = _resolve_task_context(parent_data)
        try:
            cluster = _resolve_cluster(data.get_one_of_inputs("cluster"))
            namespace = str(data.get_one_of_inputs("namespace") or cluster.default_namespace).strip()
            assert_namespace_allowed(operator, cluster, namespace, project)
            result = run_job(
                cluster,
                namespace,
                job_prefix=str(data.get_one_of_inputs("job_name") or "tasknexus-job"),
                manifest_yaml=str(data.get_one_of_inputs("manifest_yaml") or ""),
                source_deployment_name=str(data.get_one_of_inputs("source_deployment") or ""),
                source_container=str(data.get_one_of_inputs("source_container") or ""),
                image=str(data.get_one_of_inputs("image") or ""),
                args=_parse_string_list(data.get_one_of_inputs("args")),
                run_mode=str(data.get_one_of_inputs("run_mode") or "auto").strip().lower(),
                watch_hash=str(data.get_one_of_inputs("watch_hash") or "").strip(),
                state_annotation=str(data.get_one_of_inputs("state_annotation") or "").strip(),
                backoff_limit=_parse_int(data.get_one_of_inputs("backoff_limit"), 1),
                ttl_seconds_after_finished=_parse_int(data.get_one_of_inputs("ttl_seconds_after_finished"), 3600),
                wait_timeout=_parse_int(data.get_one_of_inputs("wait_timeout"), 300),
            )
            data.set_outputs("status", result["status"])
            data.set_outputs("job_name", result["job_name"])
            data.set_outputs("watch_hash", result["watch_hash"])
            data.set_outputs("logs", result["logs"])
            record_audit_log(
                cluster=cluster,
                project=project,
                operator=operator,
                source=K8sAuditLog.Sources.WORKFLOW,
                task_id=task.id if task else None,
                action="workflow.run_job",
                namespace=namespace,
                resource_kind="Job",
                resource_name=result["job_name"],
                summary=f"工作流执行 Job（状态：{result['status']}）",
            )
            return True
        except K8sPluginError as error:
            data.outputs.ex_data = error.message
            return False


class K8sRunJobComponent(Component):
    name = "K8s 运行一次性 Job"
    code = "k8s_run_job"
    category = "Kubernetes"
    bound_service = K8sRunJobService
    version = "1.0"
    description = "从现有 Deployment 模板派生或使用自定义 YAML 运行一次性 Job（如数据库迁移），支持 Annotation 指纹幂等跳过与日志收集。"
    icon = "icon-[ri--play-circle-line]"


class K8sApplyManifestService(Service):
    def inputs_format(self):
        return [
            self.InputItem(name="目标集群", key="cluster", type="string", schema=StringItemSchema(description="集群 slug 或 ID")),
            self.InputItem(name="默认命名空间", key="namespace", type="string", schema=StringItemSchema(description="清单未声明 namespace 时的默认命名空间")),
            self.InputItem(name="YAML 清单", key="manifest_yaml", type="string", schema=StringItemSchema(description="支持多文档 Kubernetes YAML")),
            self.InputItem(name="仅预检 Dry-Run", key="dry_run", type="boolean", schema=BooleanItemSchema(description="仅执行 Server-Side Dry-Run 不落盘变更")),
        ]

    def outputs_format(self):
        return [
            self.OutputItem(name="变更资源列表", key="applied_resources", type="string", schema=StringItemSchema(description="JSON 格式变更资源摘要")),
            self.OutputItem(name="变更 Diff", key="diff", type="string", schema=StringItemSchema(description="Unified YAML Diff")),
        ]

    def execute(self, data: DataObject, parent_data: DataObject) -> bool:
        task, project, operator = _resolve_task_context(parent_data)
        try:
            cluster = _resolve_cluster(data.get_one_of_inputs("cluster"))
            namespace = str(data.get_one_of_inputs("namespace") or cluster.default_namespace).strip()
            manifest_yaml = str(data.get_one_of_inputs("manifest_yaml") or "")
            dry_run = _parse_bool(data.get_one_of_inputs("dry_run"), False)
            assert_namespace_allowed(operator, cluster, namespace, project)
            results = apply_manifest_yaml(cluster, namespace, manifest_yaml, dry_run=dry_run)
            summary_items = [
                {
                    "kind": item["kind"],
                    "name": item["name"],
                    "namespace": item["namespace"],
                    "operation": item["operation"],
                }
                for item in results
            ]
            combined_diff = "\n\n".join(item["diff"] for item in results if item["diff"])
            data.set_outputs("applied_resources", json.dumps(summary_items, ensure_ascii=False))
            data.set_outputs("diff", combined_diff)
            if not dry_run:
                for item in results:
                    record_audit_log(
                        cluster=cluster,
                        project=project,
                        operator=operator,
                        source=K8sAuditLog.Sources.WORKFLOW,
                        task_id=task.id if task else None,
                        action=f"workflow.apply_{item['operation']}",
                        namespace=item["namespace"],
                        resource_kind=item["kind"],
                        resource_name=item["name"],
                        summary=f"工作流应用 YAML {item['kind']}/{item['name']}",
                        before_snapshot=item["before_yaml"],
                        after_snapshot=item["after_yaml"],
                    )
            return True
        except K8sPluginError as error:
            data.outputs.ex_data = error.message
            return False


class K8sApplyManifestComponent(Component):
    name = "K8s 应用 YAML 清单"
    code = "k8s_apply_manifest"
    category = "Kubernetes"
    bound_service = K8sApplyManifestService
    version = "1.0"
    description = "应用多文档 Kubernetes YAML 清单，支持 Server-Side Dry-Run 预检与 YAML Diff 输出。"
    icon = "icon-[ri--file-code-line]"


class K8sWaitReadyService(Service):
    def inputs_format(self):
        return [
            self.InputItem(name="目标集群", key="cluster", type="string", schema=StringItemSchema(description="集群 slug 或 ID")),
            self.InputItem(name="命名空间", key="namespace", type="string", schema=StringItemSchema(description="Kubernetes Namespace")),
            self.InputItem(name="工作负载类型", key="workload_kind", type="string", schema=StringItemSchema(description="Deployment / StatefulSet / DaemonSet")),
            self.InputItem(name="工作负载名称", key="workload_name", type="string", schema=StringItemSchema(description="工作负载名称")),
            self.InputItem(name="超时秒数", key="wait_timeout", type="int", schema=IntItemSchema(description="最大等待秒数")),
        ]

    def outputs_format(self):
        return [
            self.OutputItem(name="就绪副本数", key="ready_replicas", type="int", schema=IntItemSchema(description="就绪副本数")),
            self.OutputItem(name="期望副本数", key="desired_replicas", type="int", schema=IntItemSchema(description="期望副本数")),
        ]

    def execute(self, data: DataObject, parent_data: DataObject) -> bool:
        _, project, operator = _resolve_task_context(parent_data)
        try:
            cluster = _resolve_cluster(data.get_one_of_inputs("cluster"))
            namespace = str(data.get_one_of_inputs("namespace") or cluster.default_namespace).strip()
            kind, name = _parse_workload_target(
                data.get_one_of_inputs("workload_kind") or "Deployment",
                data.get_one_of_inputs("workload_name") or "",
            )
            wait_timeout = _parse_int(data.get_one_of_inputs("wait_timeout"), 300)
            assert_namespace_allowed(operator, cluster, namespace, project)
            summary = wait_workload_ready(cluster, namespace, kind, name, timeout_seconds=wait_timeout)
            data.set_outputs("ready_replicas", int(summary["ready_replicas"]))
            data.set_outputs("desired_replicas", int(summary["desired_replicas"]))
            return True
        except K8sPluginError as error:
            data.outputs.ex_data = error.message
            return False


class K8sWaitReadyComponent(Component):
    name = "K8s 等待工作负载就绪"
    code = "k8s_wait_ready"
    category = "Kubernetes"
    bound_service = K8sWaitReadyService
    version = "1.0"
    description = "轮询等待目标工作负载全部副本达到就绪状态，作为发布后的健康检查门禁。"
    icon = "icon-[ri--shield-check-line]"
