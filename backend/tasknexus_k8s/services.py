from __future__ import annotations

from typing import Any

from .client import (
    find_workloads_using_image,
    get_pod_logs,
    list_workloads,
    set_workload_images,
    upsert_image_pull_secret,
)
from .exceptions import K8sPluginError
from .models import K8sCluster


def _resolve_cluster(cluster_ref: int | str) -> K8sCluster:
    if isinstance(cluster_ref, int) or str(cluster_ref).isdigit():
        cluster = K8sCluster.objects.filter(id=int(cluster_ref), enabled=True).first()
    else:
        cluster = K8sCluster.objects.filter(slug=str(cluster_ref).strip(), enabled=True).first()
    if cluster is None:
        raise K8sPluginError(f"未找到已启用的 Kubernetes 集群：{cluster_ref}", 404)
    return cluster


class K8sClusterService:
    def list_clusters(self) -> list[dict[str, Any]]:
        return [
            {
                "id": cluster.id,
                "name": cluster.name,
                "slug": cluster.slug,
                "environment": cluster.environment,
                "default_namespace": cluster.default_namespace,
                "last_version": cluster.last_version,
            }
            for cluster in K8sCluster.objects.filter(enabled=True)
        ]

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

    def get_pod_logs(
        self,
        cluster_ref: int | str,
        namespace: str,
        pod_name: str,
        container: str = "",
        tail_lines: int = 200,
        previous: bool = False,
    ) -> str:
        cluster = _resolve_cluster(cluster_ref)
        return get_pod_logs(
            cluster,
            namespace,
            pod_name,
            container=container,
            tail_lines=tail_lines,
            previous=previous,
        )


k8s_cluster_service = K8sClusterService()
k8s_client_service = K8sClientService()
