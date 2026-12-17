export const k8sLocale = {
  zh: {
    pluginNav: {
      group: '云原生',
      k8s: 'Kubernetes',
    },
    console: {
      title: 'Kubernetes 控制台',
      description: '统一管理多集群工作负载、实时日志排障、Web Exec 终端与全量运维审计',
      applyYaml: '应用 YAML',
      noClusterTitle: '尚未接入 Kubernetes 集群',
      noClusterDescription: '请联系平台管理员在「设置 → Kubernetes 集群接入」中完成集群配置与项目授权。',
    },
    workflow: {
      stageGroup: 'Kubernetes 发布',
      paramCluster: 'Kubernetes 集群',
      paramNamespace: 'Kubernetes 命名空间',
      paramWorkload: 'Kubernetes 工作负载',
    },
  },
  en: {
    pluginNav: {
      group: 'Cloud Native',
      k8s: 'Kubernetes',
    },
    console: {
      title: 'Kubernetes Console',
      description: 'Manage clusters, workloads, live SSE logs, Web Exec terminals, and audit logs',
      applyYaml: 'Apply YAML',
      noClusterTitle: 'No Kubernetes Cluster Connected',
      noClusterDescription: 'Configure a cluster and project namespace bindings in Kubernetes settings first.',
    },
    workflow: {
      stageGroup: 'Kubernetes Delivery',
      paramCluster: 'Kubernetes Cluster',
      paramNamespace: 'Kubernetes Namespace',
      paramWorkload: 'Kubernetes Workload',
    },
  },
}

export const k8sSettingsLocale = {
  zh: {
    nav: {
      general: '集群接入与授权',
      project: 'Kubernetes',
    },
    generalTitle: 'Kubernetes 集群接入与命名空间授权',
    generalDescription: '加密托管多集群 Kubeconfig 或 Token 凭据（零落盘加载），并按项目粒度隔离命名空间访问权限。',
    projectTitle: 'Kubernetes 命名空间授权',
    projectDescription: '查看与维护当前项目已授权访问的 Kubernetes 集群、命名空间白名单及终端/AI 策略。',
  },
  en: {
    nav: {
      general: 'Clusters & Access',
      project: 'Kubernetes',
    },
    generalTitle: 'Kubernetes Clusters & Namespace Bindings',
    generalDescription: 'Manage encrypted Kubeconfig/Token credentials and per-project namespace isolation policies.',
    projectTitle: 'Kubernetes Namespace Access',
    projectDescription: 'Inspect and configure authorized clusters, namespace allowlists, and Exec/AI policies for this project.',
  },
}
