from plugin_system.base import PluginWorkflowSpecDoc

K8S_WORKFLOW_SPEC_MARKDOWN = """## Kubernetes 工作流组件规范

Kubernetes 插件提供以下原生工作流原子组件（均基于平台加密托管的集群凭据与项目命名空间白名单执行）：

- `k8s_set_image`：更新 Deployment / StatefulSet / DaemonSet 容器镜像，支持 `wait_ready` 等待 Rollout 就绪与 `rollback_on_failure` 超时自动回滚。
- `k8s_rollout`：执行 `restart`（滚动重启）、`undo`（回滚至指定或上一 Revision）、`scale`（调整副本数）。
- `k8s_run_job`：运行一次性 K8s Job，支持通过 `source_deployment` 继承 Deployment 的 `envFrom`/`volumes`/`imagePullSecrets`/`securityContext` 并覆盖镜像与 `args`，支持 `watch_hash` + `state_annotation` 在 `run_mode=auto` 下幂等跳过。
- `k8s_apply_manifest`：应用多文档 YAML 清单，支持 `dry_run=true` 仅执行 Server-Side Dry-Run 预检并输出 Unified Diff。
- `k8s_wait_ready`：等待工作负载全部副本达到 Ready 状态。
"""


def build_k8s_workflow_spec_docs() -> list[PluginWorkflowSpecDoc]:
    return [
        PluginWorkflowSpecDoc(
            title="Kubernetes 发布与运维组件",
            markdown=K8S_WORKFLOW_SPEC_MARKDOWN,
            order=60,
        )
    ]
