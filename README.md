# TaskNexus Kubernetes 插件（`tasknexus-plugin-k8s`）

TaskNexus 官方 Kubernetes 插件（`plugin_id: k8s`），提供企业级多集群纳管、项目级命名空间隔离、可视化资源与实时排障控制台（SSE 实时日志 + Web Exec 终端）、CI/CD 工作流原生组件与参数控件、跨插件服务及 AI MCP 故障诊断能力。

## 核心能力

- **多集群安全接入**：支持 Kubeconfig（多 Context 内存零落盘加载）、Bearer Token 与 In-Cluster 三种接入模式，凭据使用宿主 `encrypt_secret` 加密托管，永不回传明文。
- **项目隔离与 RBAC 护栏**：按项目粒度授权集群与 Namespace 白名单（支持精确匹配与前缀通配），支持 7 项细粒度权限、生产集群二次确认保护、AI 写操作开关及全量操作审计日志。
- **可视化控制台与排障工作台（`/k8s`）**：集群概览与 Nodes、Deployment / StatefulSet / DaemonSet / Job / CronJob / Pod / Service / Ingress / ConfigMap / Secret / Events 浏览与运维，支持扩缩容、滚动重启、更换镜像、Rollout 历史与回滚、YAML Server-Side Dry-Run 预检与 Apply、ASGI SSE 实时 Pod 日志（含 Previous 崩溃日志）、Channels WebSocket + `xterm.js` 容器交互终端。
- **CI/CD 工作流原生集成**：内置 `k8s_set_image`、`k8s_rollout`、`k8s_run_job`（支持从现有 Deployment 派生一次性 Job 与 Annotation SHA256 幂等跳过）、`k8s_apply_manifest`、`k8s_wait_ready` 五大 Bamboo 原子组件，提供 `k8s_cluster` / `k8s_namespace` / `k8s_workload` 级联参数控件、自定义节点配置面板与标准发布工作流预设模板。
- **AI 运维（MCP）与跨插件服务**：暴露 9 项受控 MCP 工具（含 `k8s_diagnose_workload` 一键聚合排障）及 `k8s.clusters` / `k8s.client` 跨插件服务（预留线上镜像引用反查接口供容器镜像中心联动）。

## 构建与校验

```bash
cd frontend
npm install
npm run type-check
npm run test
npm run build
```

打包 `.tnpkg` 插件包：

```bash
python /path/to/tasknexus/ops/plugins/build_plugin.py /path/to/tasknexus-plugin-k8s --skip-frontend-build
```
