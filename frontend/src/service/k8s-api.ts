import { http, listOf, tokenStorage, type Paginated } from '@tasknexus/plugin-sdk'

export type K8sEnvironment = '' | 'dev' | 'test' | 'staging' | 'prod'
export type K8sAuthType = 'kubeconfig' | 'token' | 'in_cluster'
export type K8sWorkloadKind = 'Deployment' | 'StatefulSet' | 'DaemonSet'
export type K8sMissingContextPolicy = 'disable' | 'keep' | 'delete'
export type K8sSyncStatus = 'idle' | 'succeeded' | 'skipped' | 'failed'

export type K8sGitLabSyncSource = {
  id: number
  name: string
  slug: string
  gitlab_base_url: string
  repository_path: string
  branch: string
  file_path: string
  has_access_token: boolean
  verify_ssl: boolean
  context_include: string[]
  context_exclude: string[]
  missing_context_policy: K8sMissingContextPolicy
  auto_test_connection: boolean
  default_verify_cluster_ssl: boolean
  last_commit_sha: string
  last_sync_status: K8sSyncStatus
  last_sync_summary: string
  last_sync_error: string
  last_synced_at: string | null
  enabled: boolean
  cluster_count: number
  created_at: string
  updated_at: string
}

export type K8sGitLabSyncSourcePayload = {
  name: string
  slug: string
  gitlab_base_url: string
  repository_path: string
  branch?: string
  file_path?: string
  access_token?: string
  verify_ssl?: boolean
  context_include?: string[]
  context_exclude?: string[]
  missing_context_policy?: K8sMissingContextPolicy
  auto_test_connection?: boolean
  default_verify_cluster_ssl?: boolean
  enabled?: boolean
}

export type K8sSyncTriggerResult = {
  source: K8sGitLabSyncSource
  result: {
    status: string
    commit_sha: string
    created: string[]
    updated: string[]
    unchanged: string[]
    disabled: string[]
    deleted: string[]
    summary: string
    connection_checks: Array<{
      cluster: string
      connected: boolean
      version?: string
      node_count?: number
      latency_ms?: number
      error?: string
    }>
  }
}

export type K8sCluster = {
  id: number
  name: string
  slug: string
  environment: K8sEnvironment
  auth_type: K8sAuthType
  api_server: string
  kube_context: string
  has_kubeconfig: boolean
  has_token: boolean
  has_ca_cert: boolean
  verify_ssl: boolean
  default_namespace: string
  require_prod_confirm: boolean
  allow_ai_write: boolean
  is_default: boolean
  enabled: boolean
  description: string
  last_version: string
  last_node_count: number
  last_latency_ms: number | null
  last_checked_at: string | null
  project_binding_count: number
  sync_source: number | null
  sync_source_name: string
  synced_context: string
  last_synced_at: string | null
  created_at: string
  updated_at: string
}

export type K8sClusterPayload = {
  name: string
  slug: string
  environment: K8sEnvironment
  auth_type: K8sAuthType
  api_server?: string
  kube_context?: string
  kubeconfig?: string
  token?: string
  ca_cert?: string
  verify_ssl?: boolean
  default_namespace?: string
  require_prod_confirm?: boolean
  allow_ai_write?: boolean
  is_default?: boolean
  enabled?: boolean
  description?: string
}

export type K8sProjectBinding = {
  id: number
  project: number
  project_name: string
  cluster: number
  cluster_name: string
  cluster_slug: string
  cluster_environment: K8sEnvironment
  allowed_namespaces: string[]
  default_namespace: string
  allow_exec: boolean
  allow_ai_write: boolean
  created_at: string
  updated_at: string
}

export type K8sWorkload = {
  kind: K8sWorkloadKind
  name: string
  namespace: string
  desired_replicas: number
  ready_replicas: number
  updated_replicas: number
  available_replicas: number
  health: 'healthy' | 'progressing' | 'degraded' | 'scaled_zero'
  strategy: string
  revision: string
  containers: Array<{ name: string; image: string }>
  images: string[]
  selector: Record<string, string>
  labels: Record<string, string>
  annotations: Record<string, string>
  created_at: string
}

export type K8sPod = {
  name: string
  namespace: string
  phase: string
  status: string
  healthy: boolean
  ready: string
  ready_count: number
  total_count: number
  restarts: number
  node_name: string
  pod_ip: string
  created_at: string
  labels: Record<string, string>
  containers: Array<{
    name: string
    image: string
    ready: boolean
    restart_count: number
    state: string
    reason: string
    exit_code: number | null
    cpu_request: string
    memory_request: string
    cpu_limit: string
    memory_limit: string
  }>
  init_containers: string[]
  last_termination: {
    container: string
    reason: string
    exit_code: number | null
    finished_at: string
  } | null
}

export type K8sEventItem = {
  name: string
  type: string
  reason: string
  message: string
  count: number
  involved_kind: string
  involved_name: string
  last_timestamp: string
}

export type K8sRevisionItem = {
  revision: number
  replica_set: string
  replicas: number
  ready_replicas: number
  images: string[]
  change_cause: string
  created_at: string
}

export type K8sWorkloadDetail = {
  workload: K8sWorkload
  pods: K8sPod[]
  events: K8sEventItem[]
  revisions: K8sRevisionItem[]
  yaml: string
}

export type K8sDiagnosisResult = {
  cluster: string
  namespace: string
  kind: string
  name: string
  health: string
  ready: string
  findings: string[]
  suggestions: string[]
  abnormal_pods: K8sPod[]
  warning_events: K8sEventItem[]
  error_logs: Array<{ pod: string; container: string; tail: string }>
  rollback_candidate: K8sRevisionItem | null
}

export type K8sOverview = {
  namespace: string
  deployment_total: number
  deployment_healthy: number
  statefulset_total: number
  daemonset_total: number
  pod_total: number
  pod_ready: number
  abnormal_pods: K8sPod[]
  warning_event_count: number
  recent_warnings: K8sEventItem[]
  recent_change_count: number
}

export type K8sNodeItem = {
  name: string
  ready: boolean
  unschedulable: boolean
  roles: string[]
  internal_ip: string
  kubelet_version: string
  os_image: string
  cpu_capacity: string
  memory_capacity: string
  cpu_allocatable: string
  memory_allocatable: string
  created_at: string
}

export type K8sJobItem = {
  name: string
  namespace: string
  status: string
  active: number
  succeeded: number
  failed: number
  completions: number
  images: string[]
  start_time: string
  completion_time: string
  created_at: string
}

export type K8sCronJobItem = {
  name: string
  namespace: string
  schedule: string
  suspend: boolean
  active_count: number
  last_schedule_time: string
  images: string[]
  created_at: string
}

export type K8sServiceItem = {
  name: string
  namespace: string
  type: string
  cluster_ip: string
  ports: string[]
  selector: Record<string, string>
  created_at: string
}

export type K8sIngressItem = {
  name: string
  namespace: string
  ingress_class: string
  hosts: string[]
  tls: boolean
  created_at: string
}

export type K8sConfigMapItem = {
  name: string
  namespace: string
  keys: string[]
  data: Record<string, string>
  created_at: string
}

export type K8sSecretItem = {
  name: string
  namespace: string
  type: string
  keys: string[]
  data: Record<string, string>
  created_at: string
}

export type K8sAuditLogItem = {
  id: number
  cluster: number | null
  cluster_slug: string
  project: number | null
  project_name: string
  operator: number | null
  operator_name: string
  operator_avatar_url?: string
  source: string
  task_id: number | null
  namespace: string
  resource_kind: string
  resource_name: string
  action: string
  summary: string
  before_snapshot: string
  after_snapshot: string
  succeeded: boolean
  error_message: string
  created_at: string
}

export type K8sApplyItemResult = {
  kind: string
  name: string
  namespace: string
  operation: 'create' | 'update'
  dry_run: boolean
  diff: string
  before_yaml: string
  after_yaml: string
}

export const k8sKeys = {
  all: ['k8s'] as const,
  syncSources: () => ['k8s', 'sync-sources'] as const,
  clusters: (projectId?: number | string | null) => ['k8s', 'clusters', projectId ?? 'all'] as const,
  bindings: (projectId?: number | string | null) => ['k8s', 'bindings', projectId ?? 'all'] as const,
  namespaces: (clusterId: number, projectId?: number | string | null) =>
    ['k8s', 'namespaces', clusterId, projectId ?? 'all'] as const,
  overview: (clusterId: number, namespace: string, projectId?: number | string | null) =>
    ['k8s', 'overview', clusterId, namespace, projectId ?? 'all'] as const,
  nodes: (clusterId: number) => ['k8s', 'nodes', clusterId] as const,
  workloads: (clusterId: number, namespace: string, kind: K8sWorkloadKind, projectId?: number | string | null) =>
    ['k8s', 'workloads', clusterId, namespace, kind, projectId ?? 'all'] as const,
  workloadDetail: (
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    projectId?: number | string | null,
  ) => ['k8s', 'workload-detail', clusterId, namespace, kind, name, projectId ?? 'all'] as const,
  diagnose: (clusterId: number, namespace: string, kind: string, name: string) =>
    ['k8s', 'diagnose', clusterId, namespace, kind, name] as const,
  pods: (clusterId: number, namespace: string, projectId?: number | string | null) =>
    ['k8s', 'pods', clusterId, namespace, projectId ?? 'all'] as const,
  jobs: (clusterId: number, namespace: string, projectId?: number | string | null) =>
    ['k8s', 'jobs', clusterId, namespace, projectId ?? 'all'] as const,
  network: (clusterId: number, namespace: string, projectId?: number | string | null) =>
    ['k8s', 'network', clusterId, namespace, projectId ?? 'all'] as const,
  configs: (clusterId: number, namespace: string, reveal: boolean, projectId?: number | string | null) =>
    ['k8s', 'configs', clusterId, namespace, reveal, projectId ?? 'all'] as const,
  events: (clusterId: number, namespace: string, projectId?: number | string | null) =>
    ['k8s', 'events', clusterId, namespace, projectId ?? 'all'] as const,
  resourceYaml: (
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    projectId?: number | string | null,
  ) => ['k8s', 'yaml', clusterId, namespace, kind, name, projectId ?? 'all'] as const,
  auditLogs: (clusterId?: number | null, namespace?: string, projectId?: number | string | null) =>
    ['k8s', 'audit-logs', clusterId ?? 'all', namespace ?? '', projectId ?? 'all'] as const,
}

function buildParams(extra: Record<string, unknown>) {
  const params: Record<string, string | number | boolean> = {}
  for (const [key, value] of Object.entries(extra)) {
    if (value !== undefined && value !== null && value !== '') {
      params[key] = value as string | number | boolean
    }
  }
  return params
}

export const k8sApi = {
  async listSyncSources(): Promise<K8sGitLabSyncSource[]> {
    const response = await http.get<K8sGitLabSyncSource[]>('/api/k8s/sync-sources/')
    return response.data
  },

  async createSyncSource(payload: K8sGitLabSyncSourcePayload): Promise<K8sGitLabSyncSource> {
    const response = await http.post<K8sGitLabSyncSource>('/api/k8s/sync-sources/', payload)
    return response.data
  },

  async updateSyncSource(
    sourceId: number,
    payload: Partial<K8sGitLabSyncSourcePayload>,
  ): Promise<K8sGitLabSyncSource> {
    const response = await http.patch<K8sGitLabSyncSource>(`/api/k8s/sync-sources/${sourceId}/`, payload)
    return response.data
  },

  async deleteSyncSource(sourceId: number): Promise<void> {
    await http.delete(`/api/k8s/sync-sources/${sourceId}/`)
  },

  async triggerSyncSource(sourceId: number, force = false): Promise<K8sSyncTriggerResult> {
    const response = await http.post<K8sSyncTriggerResult>(`/api/k8s/sync-sources/${sourceId}/sync/`, {
      force,
    })
    return response.data
  },

  async listClusters(projectId?: number | string | null): Promise<K8sCluster[]> {
    const response = await http.get<K8sCluster[]>('/api/k8s/clusters/', {
      params: buildParams({ project_id: projectId }),
    })
    return response.data
  },

  async createCluster(payload: K8sClusterPayload): Promise<K8sCluster> {
    const response = await http.post<K8sCluster>('/api/k8s/clusters/', payload)
    return response.data
  },

  async updateCluster(clusterId: number, payload: Partial<K8sClusterPayload>): Promise<K8sCluster> {
    const response = await http.patch<K8sCluster>(`/api/k8s/clusters/${clusterId}/`, payload)
    return response.data
  },

  async deleteCluster(clusterId: number): Promise<void> {
    await http.delete(`/api/k8s/clusters/${clusterId}/`)
  },

  async parseKubeconfig(kubeconfig: string): Promise<{
    contexts: string[]
    current_context: string
    api_server: string
  }> {
    const response = await http.post('/api/k8s/clusters/parse-kubeconfig/', { kubeconfig })
    return response.data
  },

  async testCluster(clusterId: number): Promise<{
    connected: boolean
    version: string
    node_count: number
    latency_ms: number
  }> {
    const response = await http.post(`/api/k8s/clusters/${clusterId}/test/`)
    return response.data
  },

  async listBindings(projectId?: number | string | null): Promise<K8sProjectBinding[]> {
    const response = await http.get<K8sProjectBinding[]>('/api/k8s/bindings/', {
      params: buildParams({ project_id: projectId }),
    })
    return response.data
  },

  async createBinding(payload: {
    project: number
    cluster: number
    allowed_namespaces: string[]
    default_namespace?: string
    allow_exec?: boolean
    allow_ai_write?: boolean
  }): Promise<K8sProjectBinding> {
    const response = await http.post<K8sProjectBinding>('/api/k8s/bindings/', payload)
    return response.data
  },

  async updateBinding(
    bindingId: number,
    payload: Partial<{
      allowed_namespaces: string[]
      default_namespace: string
      allow_exec: boolean
      allow_ai_write: boolean
    }>,
  ): Promise<K8sProjectBinding> {
    const response = await http.patch<K8sProjectBinding>(`/api/k8s/bindings/${bindingId}/`, payload)
    return response.data
  },

  async deleteBinding(bindingId: number): Promise<void> {
    await http.delete(`/api/k8s/bindings/${bindingId}/`)
  },

  async listNamespaces(
    clusterId: number,
    projectId?: number | string | null,
  ): Promise<{ namespaces: string[]; default_namespace: string }> {
    const response = await http.get(`/api/k8s/clusters/${clusterId}/namespaces/`, {
      params: buildParams({ project_id: projectId }),
    })
    return response.data
  },

  async getOverview(
    clusterId: number,
    namespace: string,
    projectId?: number | string | null,
  ): Promise<K8sOverview> {
    const response = await http.get<K8sOverview>(`/api/k8s/clusters/${clusterId}/overview/`, {
      params: buildParams({ namespace, project_id: projectId }),
    })
    return response.data
  },

  async listNodes(clusterId: number): Promise<K8sNodeItem[]> {
    const response = await http.get<{ nodes: K8sNodeItem[] }>(`/api/k8s/clusters/${clusterId}/nodes/`)
    return response.data.nodes
  },

  async cordonNode(clusterId: number, nodeName: string, unschedulable: boolean): Promise<void> {
    await http.post(`/api/k8s/clusters/${clusterId}/nodes/${encodeURIComponent(nodeName)}/cordon/`, {
      unschedulable,
    })
  },

  async listWorkloads(
    clusterId: number,
    namespace: string,
    kind: K8sWorkloadKind,
    projectId?: number | string | null,
  ): Promise<K8sWorkload[]> {
    const response = await http.get<{ items: K8sWorkload[] }>(`/api/k8s/clusters/${clusterId}/workloads/`, {
      params: buildParams({ namespace, kind, project_id: projectId }),
    })
    return response.data.items
  },

  async getWorkloadDetail(
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    projectId?: number | string | null,
  ): Promise<K8sWorkloadDetail> {
    const response = await http.get<K8sWorkloadDetail>(
      `/api/k8s/clusters/${clusterId}/workloads/${encodeURIComponent(kind)}/${encodeURIComponent(name)}/`,
      { params: buildParams({ namespace, project_id: projectId }) },
    )
    return response.data
  },

  async scaleWorkload(
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    replicas: number,
    confirmName?: string,
    projectId?: number | string | null,
  ) {
    const response = await http.post(
      `/api/k8s/clusters/${clusterId}/workloads/${encodeURIComponent(kind)}/${encodeURIComponent(name)}/scale/`,
      { namespace, replicas, confirm_name: confirmName, project_id: projectId },
    )
    return response.data
  },

  async restartWorkload(
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    projectId?: number | string | null,
  ) {
    const response = await http.post(
      `/api/k8s/clusters/${clusterId}/workloads/${encodeURIComponent(kind)}/${encodeURIComponent(name)}/restart/`,
      { namespace, project_id: projectId },
    )
    return response.data
  },

  async setWorkloadImages(
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    images: Record<string, string>,
    projectId?: number | string | null,
  ) {
    const response = await http.post(
      `/api/k8s/clusters/${clusterId}/workloads/${encodeURIComponent(kind)}/${encodeURIComponent(name)}/set-image/`,
      { namespace, images, project_id: projectId },
    )
    return response.data
  },

  async rollbackWorkload(
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    revision?: number,
    confirmName?: string,
    projectId?: number | string | null,
  ) {
    const response = await http.post(
      `/api/k8s/clusters/${clusterId}/workloads/${encodeURIComponent(kind)}/${encodeURIComponent(name)}/rollback/`,
      { namespace, revision, confirm_name: confirmName, project_id: projectId },
    )
    return response.data
  },

  async deleteWorkload(
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    confirmName?: string,
    projectId?: number | string | null,
  ) {
    await http.delete(
      `/api/k8s/clusters/${clusterId}/workloads/${encodeURIComponent(kind)}/${encodeURIComponent(name)}/`,
      { params: buildParams({ namespace, confirm_name: confirmName, project_id: projectId }) },
    )
  },

  async diagnoseWorkload(
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    projectId?: number | string | null,
  ): Promise<K8sDiagnosisResult> {
    const response = await http.get<K8sDiagnosisResult>(
      `/api/k8s/clusters/${clusterId}/workloads/${encodeURIComponent(kind)}/${encodeURIComponent(name)}/diagnose/`,
      { params: buildParams({ namespace, project_id: projectId }) },
    )
    return response.data
  },

  async listPods(
    clusterId: number,
    namespace: string,
    projectId?: number | string | null,
  ): Promise<K8sPod[]> {
    const response = await http.get<{ items: K8sPod[] }>(`/api/k8s/clusters/${clusterId}/pods/`, {
      params: buildParams({ namespace, project_id: projectId }),
    })
    return response.data.items
  },

  async deletePod(
    clusterId: number,
    namespace: string,
    podName: string,
    confirmName?: string,
    projectId?: number | string | null,
  ) {
    await http.delete(`/api/k8s/clusters/${clusterId}/pods/${encodeURIComponent(podName)}/`, {
      params: buildParams({ namespace, confirm_name: confirmName, project_id: projectId }),
    })
  },

  async getPodLogs(
    clusterId: number,
    namespace: string,
    podName: string,
    options: { container?: string; tailLines?: number; previous?: boolean; projectId?: number | string | null },
  ): Promise<string> {
    const response = await http.get<{ logs: string }>(
      `/api/k8s/clusters/${clusterId}/pods/${encodeURIComponent(podName)}/logs/`,
      {
        params: buildParams({
          namespace,
          container: options.container,
          tail_lines: options.tailLines ?? 200,
          previous: options.previous ?? false,
          project_id: options.projectId,
        }),
      },
    )
    return response.data.logs
  },

  async listJobs(
    clusterId: number,
    namespace: string,
    projectId?: number | string | null,
  ): Promise<{ jobs: K8sJobItem[]; cronjobs: K8sCronJobItem[] }> {
    const response = await http.get(`/api/k8s/clusters/${clusterId}/jobs/`, {
      params: buildParams({ namespace, project_id: projectId }),
    })
    return response.data
  },

  async triggerCronJob(
    clusterId: number,
    namespace: string,
    cronJobName: string,
    projectId?: number | string | null,
  ): Promise<{ job_name: string }> {
    const response = await http.post(
      `/api/k8s/clusters/${clusterId}/cronjobs/${encodeURIComponent(cronJobName)}/trigger/`,
      { namespace, project_id: projectId },
    )
    return response.data
  },

  async listNetwork(
    clusterId: number,
    namespace: string,
    projectId?: number | string | null,
  ): Promise<{ services: K8sServiceItem[]; ingresses: K8sIngressItem[] }> {
    const response = await http.get(`/api/k8s/clusters/${clusterId}/network/`, {
      params: buildParams({ namespace, project_id: projectId }),
    })
    return response.data
  },

  async listConfigs(
    clusterId: number,
    namespace: string,
    revealSecrets: boolean,
    projectId?: number | string | null,
  ): Promise<{ configmaps: K8sConfigMapItem[]; secrets: K8sSecretItem[] }> {
    const response = await http.get(`/api/k8s/clusters/${clusterId}/configs/`, {
      params: buildParams({ namespace, reveal_secrets: revealSecrets, project_id: projectId }),
    })
    return response.data
  },

  async updateConfigMap(
    clusterId: number,
    namespace: string,
    name: string,
    data: Record<string, string>,
    projectId?: number | string | null,
  ): Promise<K8sConfigMapItem> {
    const response = await http.patch<K8sConfigMapItem>(
      `/api/k8s/clusters/${clusterId}/configmaps/${encodeURIComponent(name)}/`,
      { namespace, data, project_id: projectId },
    )
    return response.data
  },

  async getResourceYaml(
    clusterId: number,
    namespace: string,
    kind: string,
    name: string,
    projectId?: number | string | null,
  ): Promise<{ kind: string; name: string; namespace: string; yaml: string }> {
    const response = await http.get(`/api/k8s/clusters/${clusterId}/yaml/`, {
      params: buildParams({ namespace, kind, name, project_id: projectId }),
    })
    return response.data
  },

  async listEvents(
    clusterId: number,
    namespace: string,
    projectId?: number | string | null,
  ): Promise<K8sEventItem[]> {
    const response = await http.get<{ items: K8sEventItem[] }>(`/api/k8s/clusters/${clusterId}/events/`, {
      params: buildParams({ namespace, project_id: projectId }),
    })
    return response.data.items
  },

  async applyYaml(
    clusterId: number,
    namespace: string,
    yamlContent: string,
    dryRun: boolean,
    projectId?: number | string | null,
  ): Promise<{ dry_run: boolean; results: K8sApplyItemResult[] }> {
    const response = await http.post(`/api/k8s/clusters/${clusterId}/yaml/`, {
      namespace,
      yaml: yamlContent,
      dry_run: dryRun,
      project_id: projectId,
    })
    return response.data
  },

  async listAuditLogs(
    clusterId?: number | null,
    namespace?: string,
    projectId?: number | string | null,
  ): Promise<K8sAuditLogItem[]> {
    const response = await http.get<Paginated<K8sAuditLogItem> | K8sAuditLogItem[]>('/api/k8s/audit-logs/', {
      params: buildParams({ cluster_id: clusterId, namespace, project_id: projectId, page_size: 50 }),
    })
    return listOf(response.data)
  },

  buildLogStreamPath(clusterId: number, podName: string): string {
    return `/api/stream/k8s/clusters/${clusterId}/pods/${encodeURIComponent(podName)}/logs/`
  },

  buildExecWebSocketUrl(
    clusterId: number,
    namespace: string,
    podName: string,
    container?: string,
    projectId?: number | string | null,
  ): string {
    const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:'
    const query = new URLSearchParams()
    query.set('namespace', namespace)
    if (container) {
      query.set('container', container)
    }
    if (projectId !== undefined && projectId !== null && projectId !== '') {
      query.set('project_id', String(projectId))
    }
    const accessToken = tokenStorage.access
    if (accessToken) {
      query.set('token', accessToken)
    }
    return `${protocol}//${window.location.host}/ws/k8s/clusters/${clusterId}/pods/${encodeURIComponent(podName)}/exec/?${query.toString()}`
  },
}
