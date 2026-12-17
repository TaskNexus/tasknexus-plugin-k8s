from __future__ import annotations

import fnmatch

from config.permissions import check_platform_permission, check_project_permission
from projects.models import Project

from .exceptions import K8sPluginError
from .models import K8sAuditLog, K8sCluster, K8sProjectNamespaceBinding

K8S_PERMISSIONS = {
    "k8s.view": "REPORTER",
    "k8s.logs": "REPORTER",
    "k8s.exec": "MAINTAINER",
    "k8s.operate": "DEVELOPER",
    "k8s.apply": "MAINTAINER",
    "k8s.delete": "MAINTAINER",
    "k8s.manage": "OWNER",
}


def resolve_project(project_id: int | str | None) -> Project | None:
    if project_id in (None, ""):
        return None
    try:
        parsed_id = int(project_id)
    except (TypeError, ValueError) as error:
        raise K8sPluginError("项目 ID 格式不正确。", 400) from error
    project = Project.objects.filter(id=parsed_id).first()
    if project is None:
        raise K8sPluginError("指定的项目不存在。", 404)
    return project


def require_k8s_permission(user, action: str, project: Project | None = None) -> None:
    if project is not None:
        check_project_permission(user, project, action)
        return
    check_platform_permission(user, action)


def match_namespace_pattern(namespace: str, patterns: list[str]) -> bool:
    for pattern in patterns:
        cleaned = str(pattern).strip()
        if not cleaned:
            continue
        if cleaned == "*" or cleaned == namespace or fnmatch.fnmatchcase(namespace, cleaned):
            return True
    return False


def get_project_binding(project: Project, cluster: K8sCluster) -> K8sProjectNamespaceBinding | None:
    return K8sProjectNamespaceBinding.objects.filter(project=project, cluster=cluster).first()


def is_platform_owner(user) -> bool:
    return getattr(user, "platform_role", None) == "OWNER"


def assert_namespace_allowed(
    user,
    cluster: K8sCluster,
    namespace: str,
    project: Project | None = None,
    *,
    require_exec: bool = False,
    require_ai_write: bool = False,
) -> K8sProjectNamespaceBinding | None:
    if not cluster.enabled:
        raise K8sPluginError("目标 Kubernetes 集群已停用。", 403)
    if require_ai_write and not cluster.allow_ai_write:
        raise K8sPluginError(f"集群 {cluster.name} 已禁用 AI MCP 写操作。", 403)
    if project is None:
        return None
    binding = get_project_binding(project, cluster)
    if binding is None:
        if is_platform_owner(user):
            return None
        raise K8sPluginError(f"当前项目未获得集群 {cluster.name} 的访问授权。", 403)
    patterns = list(binding.allowed_namespaces or [])
    if namespace and not match_namespace_pattern(namespace, patterns):
        raise K8sPluginError(f"命名空间 {namespace} 不在当前项目授权白名单内。", 403)
    if require_exec and not binding.allow_exec:
        raise K8sPluginError(f"当前项目在集群 {cluster.name} 中未开启容器 Web Exec 终端权限。", 403)
    if require_ai_write and not binding.allow_ai_write:
        raise K8sPluginError(f"当前项目在集群 {cluster.name} 中未开启 AI MCP 写操作权限。", 403)
    return binding


def filter_allowed_namespaces(
    user,
    cluster: K8sCluster,
    namespaces: list[str],
    project: Project | None = None,
) -> list[str]:
    if project is None:
        return namespaces
    binding = get_project_binding(project, cluster)
    if binding is None:
        return namespaces if is_platform_owner(user) else []
    patterns = list(binding.allowed_namespaces or [])
    return [namespace for namespace in namespaces if match_namespace_pattern(namespace, patterns)]


def assert_production_confirmation(
    cluster: K8sCluster,
    resource_name: str,
    confirm_name: str,
) -> None:
    if cluster.environment != K8sCluster.Environments.PROD or not cluster.require_prod_confirm:
        return
    if confirm_name.strip() != resource_name.strip():
        raise K8sPluginError(
            f"生产集群 {cluster.name} 已启用高危操作保护，请准确输入目标资源名称「{resource_name}」以确认执行。",
            400,
        )


def record_audit_log(
    *,
    cluster: K8sCluster | None,
    operator,
    action: str,
    namespace: str = "",
    resource_kind: str = "",
    resource_name: str = "",
    summary: str = "",
    before_snapshot: str = "",
    after_snapshot: str = "",
    succeeded: bool = True,
    error_message: str = "",
    project: Project | None = None,
    source: str = K8sAuditLog.Sources.CONSOLE,
    task_id: int | None = None,
) -> K8sAuditLog:
    return K8sAuditLog.objects.create(
        cluster=cluster,
        cluster_slug=cluster.slug if cluster else "",
        project=project,
        operator=operator if getattr(operator, "is_authenticated", False) else None,
        source=source,
        task_id=task_id,
        namespace=namespace,
        resource_kind=resource_kind,
        resource_name=resource_name,
        action=action,
        summary=summary[:512],
        before_snapshot=before_snapshot[:65536],
        after_snapshot=after_snapshot[:65536],
        succeeded=succeeded,
        error_message=error_message[:4096],
    )
