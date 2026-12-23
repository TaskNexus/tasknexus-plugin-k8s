from __future__ import annotations

from typing import Any, Iterator

from .client import (
    apply_custom_object,
    apply_manifest_yaml,
    delete_custom_object,
    delete_namespace,
    delete_resource,
    ensure_namespace,
    find_workloads_using_image,
    get_cluster_capacity_metrics,
    get_cluster_overview,
    get_custom_object,
    get_pod_logs,
    has_crd,
    iter_pod_log_lines,
    list_custom_objects,
    list_ingresses,
    list_namespaces,
    list_nodes,
    list_pods,
    list_services,
    list_workloads,
    proxy_service_request,
    restart_workload,
    scale_workload,
    set_workload_images,
    upsert_image_pull_secret,
)
from .exceptions import K8sPluginError
from .models import K8sCluster, K8sProjectNamespaceBinding
from .permissions import (
    assert_namespace_allowed,
    filter_allowed_namespaces,
    is_platform_owner,
    require_k8s_permission,
    resolve_project,
)


def _resolve_cluster(cluster_ref: int | str) -> K8sCluster:
    if isinstance(cluster_ref, int) or str(cluster_ref).isdigit():
        cluster = K8sCluster.objects.filter(id=int(cluster_ref), enabled=True).first()
    else:
        cluster = K8sCluster.objects.filter(slug=str(cluster_ref).strip(), enabled=True).first()
    if cluster is None:
        raise K8sPluginError(f"未找到已启用的 Kubernetes 集群：{cluster_ref}", 404)
    return cluster


def _serialize_cluster_summary(cluster: K8sCluster, default_namespace_override: str = "") -> dict[str, Any]:
    return {
        "id": cluster.id,
        "name": cluster.name,
        "slug": cluster.slug,
        "environment": cluster.environment,
        "default_namespace": default_namespace_override or cluster.default_namespace,
        "last_version": cluster.last_version,
        "is_default": cluster.is_default,
    }


class K8sClusterService:
    def list_clusters(self) -> list[dict[str, Any]]:
        return [
            _serialize_cluster_summary(cluster)
            for cluster in K8sCluster.objects.filter(enabled=True)
        ]

    def list_accessible_clusters(self, user, project_id: int | str | None = None) -> list[dict[str, Any]]:
        project = resolve_project(project_id)
        require_k8s_permission(user, "k8s.view", project)
        queryset = K8sCluster.objects.filter(enabled=True)
        bindings_by_cluster: dict[int, K8sProjectNamespaceBinding] = {}
        if project is not None:
            bindings = K8sProjectNamespaceBinding.objects.filter(project=project)
            bindings_by_cluster = {binding.cluster_id: binding for binding in bindings}
            if not is_platform_owner(user):
                queryset = queryset.filter(id__in=list(bindings_by_cluster.keys()))
        results: list[dict[str, Any]] = []
        for cluster in queryset:
            binding = bindings_by_cluster.get(cluster.id)
            default_namespace = binding.default_namespace if binding and binding.default_namespace else ""
            results.append(_serialize_cluster_summary(cluster, default_namespace))
        return results

    def list_allowed_namespaces(
        self,
        user,
        cluster_ref: int | str,
        project_id: int | str | None = None,
    ) -> list[str]:
        project = resolve_project(project_id)
        require_k8s_permission(user, "k8s.view", project)
        cluster = _resolve_cluster(cluster_ref)
        namespaces = list_namespaces(cluster)
        return filter_allowed_namespaces(user, cluster, namespaces, project)

    def assert_access(
        self,
        user,
        cluster_ref: int | str,
        namespace: str = "",
        *,
        action: str = "k8s.view",
        project_id: int | str | None = None,
    ) -> dict[str, Any]:
        project = resolve_project(project_id)
        require_k8s_permission(user, action, project)
        cluster = _resolve_cluster(cluster_ref)
        effective_namespace = namespace.strip()
        if not effective_namespace:
            if project is not None:
                binding = K8sProjectNamespaceBinding.objects.filter(project=project, cluster=cluster).first()
                if binding and binding.default_namespace:
                    effective_namespace = binding.default_namespace
                elif binding and binding.allowed_namespaces:
                    first_pattern = str(binding.allowed_namespaces[0]).strip()
                    if "*" not in first_pattern:
                        effective_namespace = first_pattern
            if not effective_namespace:
                effective_namespace = cluster.default_namespace or "default"
        assert_namespace_allowed(user, cluster, effective_namespace, project)
        return {
            "cluster": _serialize_cluster_summary(cluster),
            "namespace": effective_namespace,
        }

    def find_workloads_using_image(self, image_query: str) -> list[dict[str, Any]]:
        return find_workloads_using_image(image_query)

    def upsert_image_pull_secret(
        self,
        cluster_ref: int | str,
        namespace: str,
        secret_name: str,
        registry: str,
        username: str,
        password: str,
    ) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return upsert_image_pull_secret(cluster, namespace, secret_name, registry, username, password)


class K8sClientService:
    def list_workloads(self, cluster_ref: int | str, namespace: str, kind: str = "Deployment") -> list[dict[str, Any]]:
        cluster = _resolve_cluster(cluster_ref)
        return list_workloads(cluster, namespace, kind)

    def set_workload_images(
        self,
        cluster_ref: int | str,
        namespace: str,
        kind: str,
        name: str,
        container_images: dict[str, str],
    ) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return set_workload_images(cluster, namespace, kind, name, container_images)

    def list_pods(
        self,
        cluster_ref: int | str,
        namespace: str,
        label_selector: str = "",
    ) -> list[dict[str, Any]]:
        cluster = _resolve_cluster(cluster_ref)
        return list_pods(cluster, namespace, label_selector=label_selector)

    def get_pod_logs(
        self,
        cluster_ref: int | str,
        namespace: str,
        pod_name: str,
        container: str = "",
        tail_lines: int = 200,
        previous: bool = False,
        timestamps: bool = True,
    ) -> str:
        cluster = _resolve_cluster(cluster_ref)
        return get_pod_logs(
            cluster,
            namespace,
            pod_name,
            container=container,
            tail_lines=tail_lines,
            previous=previous,
            timestamps=timestamps,
        )

    def iter_pod_log_lines(
        self,
        cluster_ref: int | str,
        namespace: str,
        pod_name: str,
        *,
        container: str = "",
        tail_lines: int = 200,
        previous: bool = False,
        timestamps: bool = True,
        follow: bool = True,
    ) -> Iterator[str]:
        cluster = _resolve_cluster(cluster_ref)
        return iter_pod_log_lines(
            cluster,
            namespace,
            pod_name,
            container=container,
            tail_lines=tail_lines,
            previous=previous,
            timestamps=timestamps,
            follow=follow,
        )

    def list_custom_objects(
        self,
        cluster_ref: int | str,
        namespace: str,
        *,
        group: str,
        version: str,
        plural: str,
        label_selector: str = "",
        field_selector: str = "",
    ) -> list[dict[str, Any]]:
        cluster = _resolve_cluster(cluster_ref)
        return list_custom_objects(
            cluster,
            namespace,
            group=group,
            version=version,
            plural=plural,
            label_selector=label_selector,
            field_selector=field_selector,
        )

    def get_custom_object(
        self,
        cluster_ref: int | str,
        namespace: str,
        *,
        group: str,
        version: str,
        plural: str,
        name: str,
    ) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return get_custom_object(
            cluster,
            namespace,
            group=group,
            version=version,
            plural=plural,
            name=name,
        )

    def proxy_service_request(
        self,
        cluster_ref: int | str,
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
        cluster = _resolve_cluster(cluster_ref)
        return proxy_service_request(
            cluster,
            namespace,
            service_name,
            port,
            path,
            scheme=scheme,
            method=method,
            query_params=query_params,
            headers=headers,
            body=body,
            timeout=timeout,
        )

    def ensure_namespace(
        self,
        cluster_ref: int | str,
        namespace: str,
        *,
        labels: dict[str, str] | None = None,
        annotations: dict[str, str] | None = None,
    ) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return ensure_namespace(cluster, namespace, labels=labels, annotations=annotations)

    def delete_namespace(self, cluster_ref: int | str, namespace: str) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return delete_namespace(cluster, namespace)

    def apply_manifest_yaml(
        self,
        cluster_ref: int | str,
        default_namespace: str,
        manifest_yaml: str,
        *,
        dry_run: bool = False,
    ) -> list[dict[str, Any]]:
        cluster = _resolve_cluster(cluster_ref)
        return apply_manifest_yaml(cluster, default_namespace, manifest_yaml, dry_run=dry_run)

    def delete_resource(self, cluster_ref: int | str, namespace: str, kind: str, name: str) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return delete_resource(cluster, namespace, kind, name)

    def scale_workload(
        self,
        cluster_ref: int | str,
        namespace: str,
        kind: str,
        name: str,
        replicas: int,
    ) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return scale_workload(cluster, namespace, kind, name, replicas)

    def restart_workload(self, cluster_ref: int | str, namespace: str, kind: str, name: str) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return restart_workload(cluster, namespace, kind, name)

    def list_nodes(self, cluster_ref: int | str) -> list[dict[str, Any]]:
        cluster = _resolve_cluster(cluster_ref)
        return list_nodes(cluster)

    def get_cluster_overview(self, cluster_ref: int | str, namespace: str) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return get_cluster_overview(cluster, namespace)

    def get_cluster_capacity_metrics(self, cluster_ref: int | str) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return get_cluster_capacity_metrics(cluster)

    def list_services(self, cluster_ref: int | str, namespace: str) -> list[dict[str, Any]]:
        cluster = _resolve_cluster(cluster_ref)
        return list_services(cluster, namespace)

    def list_ingresses(self, cluster_ref: int | str, namespace: str) -> list[dict[str, Any]]:
        cluster = _resolve_cluster(cluster_ref)
        return list_ingresses(cluster, namespace)

    def apply_custom_object(
        self,
        cluster_ref: int | str,
        namespace: str,
        *,
        group: str,
        version: str,
        plural: str,
        name: str,
        body: dict[str, Any],
    ) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return apply_custom_object(
            cluster,
            namespace,
            group=group,
            version=version,
            plural=plural,
            name=name,
            body=body,
        )

    def delete_custom_object(
        self,
        cluster_ref: int | str,
        namespace: str,
        *,
        group: str,
        version: str,
        plural: str,
        name: str,
    ) -> dict[str, Any]:
        cluster = _resolve_cluster(cluster_ref)
        return delete_custom_object(
            cluster,
            namespace,
            group=group,
            version=version,
            plural=plural,
            name=name,
        )

    def has_crd(self, cluster_ref: int | str, group: str, version: str, plural: str) -> bool:
        cluster = _resolve_cluster(cluster_ref)
        return has_crd(cluster, group, version, plural)


k8s_cluster_service = K8sClusterService()
k8s_client_service = K8sClientService()
