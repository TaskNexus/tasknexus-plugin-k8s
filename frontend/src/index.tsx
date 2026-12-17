import { definePlugin } from '@tasknexus/plugin-sdk'
import { K8sConsoleLayout } from '@/features/console/k8s-console-layout'
import K8sConsolePage from '@/features/console/pages/k8s-console-page'
import K8sWorkloadDetailPage from '@/features/console/pages/k8s-workload-detail-page'
import { K8sClustersSettingsPanel } from '@/features/settings/k8s-clusters-settings'
import { K8sProjectSettingsPanel } from '@/features/settings/k8s-project-settings'
import { k8sWorkflowDesignerExtension } from '@/features/workflow/k8s-node-panels'
import { k8sParamControls } from '@/features/workflow/k8s-param-controls'
import { k8sLocale, k8sSettingsLocale } from '@/locales'
import './style.css'

const k8sPlugin = definePlugin({
  id: 'k8s',
  version: __TASKNEXUS_PLUGIN_VERSION__,
  routes: [
    {
      path: 'k8s',
      element: <K8sConsoleLayout />,
      children: [
        {
          index: true,
          handle: { name: 'k8s-console' },
          element: <K8sConsolePage />,
        },
        {
          path: 'clusters/:clusterId/namespaces/:namespace/workloads/:kind/:name',
          handle: { name: 'k8s-workload-detail' },
          element: <K8sWorkloadDetailPage />,
        },
      ],
    },
  ],
  navigation: [
    {
      id: 'k8s',
      labelKey: 'pluginNav.group',
      namespace: 'k8s',
      order: 45,
      items: [
        {
          id: 'k8s',
          to: '/k8s',
          labelKey: 'pluginNav.k8s',
          namespace: 'k8s',
          icon: 'icon-[ri--ship-2-line]',
          activeIcon: 'icon-[ri--ship-2-fill]',
          routeNames: ['k8s-console', 'k8s-workload-detail'],
          keywords: 'kubernetes k8s pod deployment cluster yaml exec logs',
          permission: 'k8s.view',
        },
      ],
    },
  ],
  settings: {
    general: [
      {
        key: 'general',
        labelKey: 'nav.general',
        titleKey: 'generalTitle',
        descriptionKey: 'generalDescription',
        namespace: 'k8sSettings',
        icon: 'icon-[ri--ship-2-line]',
        wide: true,
        component: K8sClustersSettingsPanel,
      },
    ],
    project: [
      {
        key: 'k8s',
        labelKey: 'nav.project',
        titleKey: 'projectTitle',
        descriptionKey: 'projectDescription',
        namespace: 'k8sSettings',
        icon: 'icon-[ri--ship-2-line]',
        group: 'integration',
        wide: true,
        component: K8sProjectSettingsPanel,
      },
    ],
  },
  permissionGroups: [
    {
      key: 'k8s',
      labelZh: 'Kubernetes 集群运维',
      labelEn: 'Kubernetes Operations',
      permissions: [
        {
          key: 'k8s.view',
          defaultRole: 'REPORTER',
          labelZh: '查看集群、工作负载、Pod 与事件',
          labelEn: 'View clusters, workloads, pods, and events',
        },
        {
          key: 'k8s.logs',
          defaultRole: 'REPORTER',
          labelZh: '查看与订阅 Pod 实时日志及 AI 诊断',
          labelEn: 'View and stream pod logs and diagnostics',
        },
        {
          key: 'k8s.exec',
          defaultRole: 'MAINTAINER',
          labelZh: '进入容器 Web Exec 交互终端',
          labelEn: 'Open container Web Exec terminal',
        },
        {
          key: 'k8s.operate',
          defaultRole: 'DEVELOPER',
          labelZh: '扩缩容、滚动重启、更新镜像、回滚与运行 Job',
          labelEn: 'Scale, restart, update images, rollback, and run jobs',
        },
        {
          key: 'k8s.apply',
          defaultRole: 'MAINTAINER',
          labelZh: '在线编辑应用 YAML、修改 ConfigMap 与查看明文 Secret',
          labelEn: 'Apply YAML manifests, edit ConfigMaps, and reveal Secrets',
        },
        {
          key: 'k8s.delete',
          defaultRole: 'MAINTAINER',
          labelZh: '删除工作负载、Pod 与其他资源',
          labelEn: 'Delete workloads, pods, and resources',
        },
        {
          key: 'k8s.manage',
          defaultRole: 'OWNER',
          labelZh: '管理集群接入凭据、节点调度与项目命名空间授权',
          labelEn: 'Manage cluster credentials, nodes, and project namespace bindings',
        },
      ],
    },
  ],
  workflowDesigner: k8sWorkflowDesignerExtension,
  paramControls: k8sParamControls,
  locales: {
    zh: {
      k8s: k8sLocale.zh,
      k8sSettings: k8sSettingsLocale.zh,
    },
    en: {
      k8s: k8sLocale.en,
      k8sSettings: k8sSettingsLocale.en,
    },
  },
})

export default k8sPlugin
