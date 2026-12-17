from __future__ import annotations

from typing import Any

from plugin_system.base import PluginMcpTool

from .client import (
    diagnose_workload,
    get_pod_logs,
    get_resource_yaml,
    list_events,
    list_namespaces,
    list_pods,
    list_workloads,
    restart_workload,
    scale_workload,
)
from .exceptions import K8sPluginError
from .models import K8sAuditLog, K8sCluster
from .permissions import (
    assert_namespace_allowed,
    filter_allowed_namespaces,
    record_audit_log,
    require_k8s_permission,
    resolve_project,
)


def _resolve_cluster(cluster_ref: str) -> K8sCluster:
    cleaned = str(cluster_ref or "").strip()
    if not cleaned:
        cluster = K8sCluster.objects.filter(enabled=True, is_default=True).first() or K8sCluster.objects.filter(enabled=True).first()
    elif cleaned.isdigit():
        cluster = K8sCluster.objects.filter(id=int(cleaned), enabled=True).first()
    else:
        cluster = K8sCluster.objects.filter(slug=cleaned, enabled=True).first()
    if cluster is None:
        raise K8sPluginError(f"未找到可用的 Kubernetes 集群：{cleaned or '默认集群'}", 404)
    return cluster


def build_k8s_mcp_tools() -> list[PluginMcpTool]:
    def tool_list_clusters(user, arguments: dict[str, Any]):
        project = resolve_project(arguments.get("project_id"))
        require_k8s_permission(user, "k8s.view", project)
        clusters = K8sCluster.objects.filter(enabled=True)
        return {
            "clusters": [
                {
                    "id": item.id,
                    "slug": item.slug,
                    "name": item.name,
                    "environment": item.environment,
                    "default_namespace": item.default_namespace,
                    "allow_ai_write": item.allow_ai_write,
                    "version": item.last_version,
                }
                for item in clusters
            ]
        }

    def tool_list_namespaces(user, arguments: dict[str, Any]):
        project = resolve_project(arguments.get("project_id"))
        require_k8s_permission(user, "k8s.view", project)
        cluster = _resolve_cluster(str(arguments.get("cluster") or ""))
        namespaces = list_namespaces(cluster)
        return {
            "cluster": cluster.slug,
            "namespaces": filter_allowed_namespaces(user, cluster, namespaces, project),
        }

    def tool_list_workloads(user, arguments: dict[str, Any]):
        project = resolve_project(arguments.get("project_id"))
        require_k8s_permission(user, "k8s.view", project)
        cluster = _resolve_cluster(str(arguments.get("cluster") or ""))
        namespace = str(arguments.get("namespace") or cluster.default_namespace)
        kind = str(arguments.get("kind") or "Deployment")
        assert_namespace_allowed(user, cluster, namespace, project)
        return {
            "cluster": cluster.slug,
            "namespace": namespace,
            "kind": kind,
            "items": list_workloads(cluster, namespace, kind),
        }

    def tool_list_pods(user, arguments: dict[str, Any]):
        project = resolve_project(arguments.get("project_id"))
        require_k8s_permission(user, "k8s.view", project)
        cluster = _resolve_cluster(str(arguments.get("cluster") or ""))
        namespace = str(arguments.get("namespace") or cluster.default_namespace)
        label_selector = str(arguments.get("label_selector") or "")
        assert_namespace_allowed(user, cluster, namespace, project)
        return {
            "cluster": cluster.slug,
            "namespace": namespace,
            "items": list_pods(cluster, namespace, label_selector),
        }

    def tool_get_pod_logs(user, arguments: dict[str, Any]):
        project = resolve_project(arguments.get("project_id"))
        require_k8s_permission(user, "k8s.logs", project)
        cluster = _resolve_cluster(str(arguments.get("cluster") or ""))
        namespace = str(arguments.get("namespace") or cluster.default_namespace)
        pod_name = str(arguments.get("pod_name") or "").strip()
        if not pod_name:
            raise K8sPluginError("必须提供 pod_name。", 400)
        assert_namespace_allowed(user, cluster, namespace, project)
        logs = get_pod_logs(
            cluster,
            namespace,
            pod_name,
            container=str(arguments.get("container") or ""),
            tail_lines=int(arguments.get("tail_lines") or 120),
            previous=bool(arguments.get("previous", False)),
        )
        return {"cluster": cluster.slug, "namespace": namespace, "pod": pod_name, "logs": logs}

    def tool_describe_resource(user, arguments: dict[str, Any]):
        project = resolve_project(arguments.get("project_id"))
        require_k8s_permission(user, "k8s.view", project)
        cluster = _resolve_cluster(str(arguments.get("cluster") or ""))
        namespace = str(arguments.get("namespace") or cluster.default_namespace)
        kind = str(arguments.get("kind") or "Deployment")
        name = str(arguments.get("name") or "").strip()
        if not name:
            raise K8sPluginError("必须提供目标资源名称 name。", 400)
        assert_namespace_allowed(user, cluster, namespace, project)
        return {
            "cluster": cluster.slug,
            "namespace": namespace,
            "kind": kind,
            "name": name,
            "yaml": get_resource_yaml(cluster, namespace, kind, name),
            "events": list_events(cluster, namespace, involved_name=name)[:20],
        }

    def tool_diagnose_workload(user, arguments: dict[str, Any]):
        project = resolve_project(arguments.get("project_id"))
        require_k8s_permission(user, "k8s.logs", project)
        cluster = _resolve_cluster(str(arguments.get("cluster") or ""))
        namespace = str(arguments.get("namespace") or cluster.default_namespace)
        kind = str(arguments.get("kind") or "Deployment")
        name = str(arguments.get("name") or "").strip()
        if not name:
            raise K8sPluginError("必须提供目标工作负载名称 name。", 400)
        assert_namespace_allowed(user, cluster, namespace, project)
        return diagnose_workload(cluster, namespace, kind, name)

    def tool_rollout_restart(user, arguments: dict[str, Any]):
        project = resolve_project(arguments.get("project_id"))
        require_k8s_permission(user, "k8s.operate", project)
        cluster = _resolve_cluster(str(arguments.get("cluster") or ""))
        namespace = str(arguments.get("namespace") or cluster.default_namespace)
        kind = str(arguments.get("kind") or "Deployment")
        name = str(arguments.get("name") or "").strip()
        if not name:
            raise K8sPluginError("必须提供目标工作负载名称 name。", 400)
        assert_namespace_allowed(user, cluster, namespace, project, require_ai_write=True)
        result = restart_workload(cluster, namespace, kind, name)
        record_audit_log(
            cluster=cluster,
            project=project,
            operator=user,
            source=K8sAuditLog.Sources.MCP,
            action="mcp.restart",
            namespace=namespace,
            resource_kind=kind,
            resource_name=name,
            summary=f"MCP 触发 {kind}/{name} 滚动重启",
        )
        return result

    def tool_scale_workload(user, arguments: dict[str, Any]):
        project = resolve_project(arguments.get("project_id"))
        require_k8s_permission(user, "k8s.operate", project)
        cluster = _resolve_cluster(str(arguments.get("cluster") or ""))
        namespace = str(arguments.get("namespace") or cluster.default_namespace)
        kind = str(arguments.get("kind") or "Deployment")
        name = str(arguments.get("name") or "").strip()
        replicas = int(arguments.get("replicas"))
        if not name:
            raise K8sPluginError("必须提供目标工作负载名称 name。", 400)
        assert_namespace_allowed(user, cluster, namespace, project, require_ai_write=True)
        result = scale_workload(cluster, namespace, kind, name, replicas)
        record_audit_log(
            cluster=cluster,
            project=project,
            operator=user,
            source=K8sAuditLog.Sources.MCP,
            action="mcp.scale",
            namespace=namespace,
            resource_kind=kind,
            resource_name=name,
            summary=f"MCP 调整 {kind}/{name} 副本数为 {replicas}",
        )
        return result

    return [
        PluginMcpTool(
            name="k8s_list_clusters",
            description="列出当前已启用且可见的 Kubernetes 集群及环境标识。",
            input_schema={
                "type": "object",
                "properties": {"project_id": {"type": "integer", "description": "可选项目 ID"}},
            },
            handler=tool_list_clusters,
        ),
        PluginMcpTool(
            name="k8s_list_namespaces",
            description="列出指定 Kubernetes 集群下当前用户/项目有权限访问的命名空间。",
            input_schema={
                "type": "object",
                "properties": {
                    "cluster": {"type": "string", "description": "集群 slug 或 ID，留空使用默认集群"},
                    "project_id": {"type": "integer", "description": "可选项目 ID"},
                },
            },
            handler=tool_list_namespaces,
        ),
        PluginMcpTool(
            name="k8s_list_workloads",
            description="列出指定集群与命名空间下的 Deployment / StatefulSet / DaemonSet 状态与镜像。",
            input_schema={
                "type": "object",
                "properties": {
                    "cluster": {"type": "string", "description": "集群 slug 或 ID"},
                    "namespace": {"type": "string", "description": "命名空间"},
                    "kind": {"type": "string", "description": "Deployment / StatefulSet / DaemonSet"},
                    "project_id": {"type": "integer", "description": "可选项目 ID"},
                },
            },
            handler=tool_list_workloads,
        ),
        PluginMcpTool(
            name="k8s_list_pods",
            description="列出指定命名空间下的 Pod 状态、重启次数、节点及容器退出原因。",
            input_schema={
                "type": "object",
                "properties": {
                    "cluster": {"type": "string", "description": "集群 slug 或 ID"},
                    "namespace": {"type": "string", "description": "命名空间"},
                    "label_selector": {"type": "string", "description": "可选标签选择器"},
                    "project_id": {"type": "integer", "description": "可选项目 ID"},
                },
            },
            handler=tool_list_pods,
        ),
        PluginMcpTool(
            name="k8s_get_pod_logs",
            description="读取指定 Pod 容器的日志（支持 previous 查看上一次崩溃实例日志）。",
            input_schema={
                "type": "object",
                "properties": {
                    "cluster": {"type": "string", "description": "集群 slug 或 ID"},
                    "namespace": {"type": "string", "description": "命名空间"},
                    "pod_name": {"type": "string", "description": "Pod 名称"},
                    "container": {"type": "string", "description": "可选容器名称"},
                    "tail_lines": {"type": "integer", "description": "读取尾部行数，默认 120"},
                    "previous": {"type": "boolean", "description": "是否读取上一次崩溃容器日志"},
                    "project_id": {"type": "integer", "description": "可选项目 ID"},
                },
                "required": ["pod_name"],
            },
            handler=tool_get_pod_logs,
        ),
        PluginMcpTool(
            name="k8s_describe_resource",
            description="获取指定 Kubernetes 资源的精简 YAML 定义及关联事件列表。",
            input_schema={
                "type": "object",
                "properties": {
                    "cluster": {"type": "string", "description": "集群 slug 或 ID"},
                    "namespace": {"type": "string", "description": "命名空间"},
                    "kind": {"type": "string", "description": "资源类型（Deployment/Pod/Service/ConfigMap 等）"},
                    "name": {"type": "string", "description": "资源名称"},
                    "project_id": {"type": "integer", "description": "可选项目 ID"},
                },
                "required": ["name"],
            },
            handler=tool_describe_resource,
        ),
        PluginMcpTool(
            name="k8s_diagnose_workload",
            description="一键聚合工作负载副本状态、异常 Pod（OOMKilled/CrashLoopBackOff/ImagePullBackOff）、Warning Events、错误日志尾部与修复建议。",
            input_schema={
                "type": "object",
                "properties": {
                    "cluster": {"type": "string", "description": "集群 slug 或 ID"},
                    "namespace": {"type": "string", "description": "命名空间"},
                    "kind": {"type": "string", "description": "Deployment / StatefulSet / DaemonSet"},
                    "name": {"type": "string", "description": "工作负载名称"},
                    "project_id": {"type": "integer", "description": "可选项目 ID"},
                },
                "required": ["name"],
            },
            handler=tool_diagnose_workload,
        ),
        PluginMcpTool(
            name="k8s_rollout_restart",
            description="触发工作负载滚动重启（受集群与项目 allow_ai_write 安全策略与 RBAC 门控）。",
            input_schema={
                "type": "object",
                "properties": {
                    "cluster": {"type": "string", "description": "集群 slug 或 ID"},
                    "namespace": {"type": "string", "description": "命名空间"},
                    "kind": {"type": "string", "description": "Deployment / StatefulSet / DaemonSet"},
                    "name": {"type": "string", "description": "工作负载名称"},
                    "project_id": {"type": "integer", "description": "可选项目 ID"},
                },
                "required": ["name"],
            },
            handler=tool_rollout_restart,
        ),
        PluginMcpTool(
            name="k8s_scale_workload",
            description="调整 Deployment/StatefulSet 副本数（受集群与项目 allow_ai_write 安全策略与 RBAC 门控）。",
            input_schema={
                "type": "object",
                "properties": {
                    "cluster": {"type": "string", "description": "集群 slug 或 ID"},
                    "namespace": {"type": "string", "description": "命名空间"},
                    "kind": {"type": "string", "description": "Deployment / StatefulSet"},
                    "name": {"type": "string", "description": "工作负载名称"},
                    "replicas": {"type": "integer", "description": "目标副本数"},
                    "project_id": {"type": "integer", "description": "可选项目 ID"},
                },
                "required": ["name", "replicas"],
            },
            handler=tool_scale_workload,
        ),
    ]
