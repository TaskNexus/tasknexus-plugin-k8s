from plugin_system.base import (
    PluginCleanupProvider,
    PluginMcpTool,
    PluginParamControlType,
    PluginPermissionGroup,
    PluginUrlMount,
    PluginWorkflowSpecDoc,
    TaskNexusPlugin,
)

from .constants import K8S_PERMISSIONS, PLUGIN_ID


class K8sPlugin(TaskNexusPlugin):
    plugin_id = PLUGIN_ID
    name = "Kubernetes"
    version = "0.3.2"
    description = "企业级 Kubernetes 多集群管理、项目命名空间隔离、实时日志与 Web Exec 排障、CI/CD 工作流原子组件及 AI MCP 诊断插件。"

    def get_django_apps(self) -> list[str]:
        return ["tasknexus_k8s.apps.K8sConfig"]

    def get_component_paths(self) -> list[str]:
        return ["tasknexus_k8s.components"]

    def get_url_mounts(self) -> list[PluginUrlMount]:
        return [
            PluginUrlMount(prefix="api/k8s/", urlconf="tasknexus_k8s.urls"),
            PluginUrlMount(prefix="api/projects/", urlconf="tasknexus_k8s.project_urls"),
            PluginUrlMount(prefix="api/stream/k8s/", urlconf="tasknexus_k8s.stream_urls"),
        ]

    def get_websocket_urlpatterns(self) -> list:
        from .routing import websocket_urlpatterns

        return websocket_urlpatterns

    def get_param_control_types(self) -> list[PluginParamControlType]:
        return [
            PluginParamControlType(
                key="k8s_cluster",
                supported_value_types=("string",),
                multi_value_default=False,
                label_zh="Kubernetes 集群",
                label_en="Kubernetes Cluster",
            ),
            PluginParamControlType(
                key="k8s_namespace",
                supported_value_types=("string",),
                multi_value_default=False,
                label_zh="Kubernetes 命名空间",
                label_en="Kubernetes Namespace",
            ),
            PluginParamControlType(
                key="k8s_workload",
                supported_value_types=("string",),
                multi_value_default=False,
                label_zh="Kubernetes 工作负载",
                label_en="Kubernetes Workload",
            ),
        ]

    def get_permissions(self) -> dict[str, str]:
        return dict(K8S_PERMISSIONS)

    def get_permission_groups(self) -> list[PluginPermissionGroup]:
        return [
            PluginPermissionGroup(
                key="k8s",
                label_zh="Kubernetes 集群运维",
                label_en="Kubernetes Operations",
                permissions=(
                    {"key": "k8s.view", "default_role": "REPORTER", "label_zh": "查看集群、工作负载、Pod 与事件", "label_en": "View clusters, workloads, pods, and events"},
                    {"key": "k8s.logs", "default_role": "REPORTER", "label_zh": "查看与订阅 Pod 实时日志及 AI 诊断", "label_en": "View and stream pod logs and diagnostics"},
                    {"key": "k8s.exec", "default_role": "MAINTAINER", "label_zh": "进入容器 Web Exec 交互终端", "label_en": "Open container Web Exec terminal"},
                    {"key": "k8s.operate", "default_role": "DEVELOPER", "label_zh": "扩缩容、滚动重启、更新镜像、回滚与运行 Job", "label_en": "Scale, restart, update images, rollback, and run jobs"},
                    {"key": "k8s.apply", "default_role": "MAINTAINER", "label_zh": "在线编辑应用 YAML、修改 ConfigMap 与查看明文 Secret", "label_en": "Apply YAML manifests, edit ConfigMaps, and reveal Secrets"},
                    {"key": "k8s.delete", "default_role": "MAINTAINER", "label_zh": "删除工作负载、Pod 与其他资源", "label_en": "Delete workloads, pods, and resources"},
                    {"key": "k8s.manage", "default_role": "OWNER", "label_zh": "管理集群接入凭据、节点调度与项目命名空间授权", "label_en": "Manage cluster credentials, nodes, and project namespace bindings"},
                ),
            )
        ]

    def get_services(self) -> dict:
        from .services import k8s_client_service, k8s_cluster_service

        return {
            "k8s.clusters": k8s_cluster_service,
            "k8s.client": k8s_client_service,
        }

    def get_workflow_spec_docs(self) -> list[PluginWorkflowSpecDoc]:
        from .workflow_docs import build_k8s_workflow_spec_docs

        return build_k8s_workflow_spec_docs()

    def get_mcp_tools(self) -> list[PluginMcpTool]:
        from .mcp_tools import build_k8s_mcp_tools

        return build_k8s_mcp_tools()

    def get_cleanup_providers(self) -> list[PluginCleanupProvider]:
        from .cleanup import build_k8s_cleanup_providers

        return build_k8s_cleanup_providers()
