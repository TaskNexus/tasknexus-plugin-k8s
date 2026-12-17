import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  Badge,
  Button,
  Card,
  Dialog,
  Drawer,
  EmptyState,
  Field,
  Input,
  Loading,
  SegmentedControl,
  Select,
  StatusDot,
  Switch,
  Textarea,
  errorMessage,
  formatRelative,
  toast,
  useProjects,
  type PluginGeneralSettingsSectionProps,
} from '@tasknexus/plugin-sdk'
import {
  k8sApi,
  k8sKeys,
  type K8sAuthType,
  type K8sCluster,
  type K8sClusterPayload,
  type K8sEnvironment,
  type K8sGitLabSyncSource,
  type K8sGitLabSyncSourcePayload,
  type K8sMissingContextPolicy,
} from '@/service/k8s-api'

const ENV_TONE: Record<Exclude<K8sEnvironment, ''>, 'red' | 'orange' | 'blue' | 'gray'> = {
  prod: 'red',
  staging: 'orange',
  test: 'blue',
  dev: 'gray',
}

type ClusterFormState = {
  name: string
  slug: string
  environment: K8sEnvironment
  auth_type: K8sAuthType
  api_server: string
  kube_context: string
  kubeconfig: string
  token: string
  ca_cert: string
  verify_ssl: boolean
  default_namespace: string
  require_prod_confirm: boolean
  allow_ai_write: boolean
  is_default: boolean
  enabled: boolean
  description: string
}

function createInitialForm(cluster?: K8sCluster): ClusterFormState {
  if (!cluster) {
    return {
      name: '',
      slug: '',
      environment: '',
      auth_type: 'kubeconfig',
      api_server: '',
      kube_context: '',
      kubeconfig: '',
      token: '',
      ca_cert: '',
      verify_ssl: true,
      default_namespace: 'default',
      require_prod_confirm: true,
      allow_ai_write: false,
      is_default: false,
      enabled: true,
      description: '',
    }
  }
  return {
    name: cluster.name,
    slug: cluster.slug,
    environment: cluster.environment,
    auth_type: cluster.auth_type,
    api_server: cluster.api_server,
    kube_context: cluster.kube_context,
    kubeconfig: '',
    token: '',
    ca_cert: '',
    verify_ssl: cluster.verify_ssl,
    default_namespace: cluster.default_namespace,
    require_prod_confirm: cluster.require_prod_confirm,
    allow_ai_write: cluster.allow_ai_write,
    is_default: cluster.is_default,
    enabled: cluster.enabled,
    description: cluster.description,
  }
}

type SyncSourceFormState = {
  name: string
  slug: string
  gitlab_base_url: string
  repository_path: string
  branch: string
  file_path: string
  access_token: string
  verify_ssl: boolean
  context_include: string
  context_exclude: string
  missing_context_policy: K8sMissingContextPolicy
  auto_test_connection: boolean
  default_verify_cluster_ssl: boolean
}

function createInitialSyncForm(source?: K8sGitLabSyncSource): SyncSourceFormState {
  if (!source) {
    return {
      name: '',
      slug: '',
      gitlab_base_url: '',
      repository_path: '',
      branch: 'main',
      file_path: 'k8s/config',
      access_token: '',
      verify_ssl: true,
      context_include: '',
      context_exclude: '',
      missing_context_policy: 'disable',
      auto_test_connection: true,
      default_verify_cluster_ssl: true,
    }
  }
  return {
    name: source.name,
    slug: source.slug,
    gitlab_base_url: source.gitlab_base_url,
    repository_path: source.repository_path,
    branch: source.branch,
    file_path: source.file_path,
    access_token: '',
    verify_ssl: source.verify_ssl,
    context_include: (source.context_include ?? []).join(', '),
    context_exclude: (source.context_exclude ?? []).join(', '),
    missing_context_policy: source.missing_context_policy,
    auto_test_connection: source.auto_test_connection,
    default_verify_cluster_ssl: source.default_verify_cluster_ssl,
  }
}

function parsePatternText(raw: string): string[] {
  return raw
    .split(/[\n,]+/)
    .map((item) => item.trim())
    .filter(Boolean)
}

export function K8sClustersSettingsPanel(_props: PluginGeneralSettingsSectionProps) {
  const queryClient = useQueryClient()
  const projectsQuery = useProjects()
  const projects = projectsQuery.data ?? []

  const [syncDrawerOpen, setSyncDrawerOpen] = useState(false)
  const [editingSyncSource, setEditingSyncSource] = useState<K8sGitLabSyncSource | null>(null)
  const [syncForm, setSyncForm] = useState<SyncSourceFormState>(() => createInitialSyncForm())
  const [syncingSourceId, setSyncingSourceId] = useState<number | null>(null)

  const [drawerOpen, setDrawerOpen] = useState(false)
  const [editingCluster, setEditingCluster] = useState<K8sCluster | null>(null)
  const [formState, setFormState] = useState<ClusterFormState>(() => createInitialForm())
  const [parsedContexts, setParsedContexts] = useState<string[]>([])

  const [bindingDialogOpen, setBindingDialogOpen] = useState(false)
  const [bindingProjectId, setBindingProjectId] = useState<string>('')
  const [bindingClusterId, setBindingClusterId] = useState<string>('')
  const [bindingNamespaces, setBindingNamespaces] = useState('default')
  const [bindingDefaultNamespace, setBindingDefaultNamespace] = useState('default')
  const [bindingAllowExec, setBindingAllowExec] = useState(true)
  const [bindingAllowAiWrite, setBindingAllowAiWrite] = useState(false)

  const syncSourcesQuery = useQuery({
    queryKey: k8sKeys.syncSources(),
    queryFn: () => k8sApi.listSyncSources(),
  })

  const clustersQuery = useQuery({
    queryKey: k8sKeys.clusters(),
    queryFn: () => k8sApi.listClusters(),
  })

  const bindingsQuery = useQuery({
    queryKey: k8sKeys.bindings(),
    queryFn: () => k8sApi.listBindings(),
  })

  const refreshAll = () => {
    void queryClient.invalidateQueries({ queryKey: k8sKeys.all })
  }

  const saveSyncSourceMutation = useMutation({
    mutationFn: () => {
      const payload: K8sGitLabSyncSourcePayload = {
        name: syncForm.name.trim(),
        slug: syncForm.slug.trim(),
        gitlab_base_url: syncForm.gitlab_base_url.trim(),
        repository_path: syncForm.repository_path.trim(),
        branch: syncForm.branch.trim() || 'main',
        file_path: syncForm.file_path.trim() || 'k8s/config',
        verify_ssl: syncForm.verify_ssl,
        context_include: parsePatternText(syncForm.context_include),
        context_exclude: parsePatternText(syncForm.context_exclude),
        missing_context_policy: syncForm.missing_context_policy,
        auto_test_connection: syncForm.auto_test_connection,
        default_verify_cluster_ssl: syncForm.default_verify_cluster_ssl,
      }
      if (syncForm.access_token.trim()) {
        payload.access_token = syncForm.access_token.trim()
      }
      if (editingSyncSource) {
        return k8sApi.updateSyncSource(editingSyncSource.id, payload)
      }
      return k8sApi.createSyncSource(payload)
    },
    onSuccess: () => {
      toast.success(editingSyncSource ? 'GitLab 同步源已更新。' : 'GitLab 同步源已添加。')
      setSyncDrawerOpen(false)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '保存 GitLab 同步源失败。')),
  })

  const deleteSyncSourceMutation = useMutation({
    mutationFn: (sourceId: number) => k8sApi.deleteSyncSource(sourceId),
    onSuccess: () => {
      toast.success('已移除 GitLab 同步源。')
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '移除 GitLab 同步源失败。')),
  })

  const handleTriggerSync = async (source: K8sGitLabSyncSource, force = false) => {
    setSyncingSourceId(source.id)
    try {
      const response = await k8sApi.triggerSyncSource(source.id, force)
      toast.success(`${source.name}：${response.result.summary}`)
      refreshAll()
    } catch (error) {
      toast.error(errorMessage(error, '从 GitLab 同步集群失败。'))
      refreshAll()
    } finally {
      setSyncingSourceId(null)
    }
  }

  const saveClusterMutation = useMutation({
    mutationFn: () => {
      const payload: K8sClusterPayload = {
        name: formState.name.trim(),
        slug: formState.slug.trim(),
        environment: formState.environment,
        auth_type: formState.auth_type,
        api_server: formState.api_server.trim(),
        kube_context: formState.kube_context.trim(),
        verify_ssl: formState.verify_ssl,
        default_namespace: formState.default_namespace.trim() || 'default',
        require_prod_confirm: formState.require_prod_confirm,
        allow_ai_write: formState.allow_ai_write,
        is_default: formState.is_default,
        enabled: formState.enabled,
        description: formState.description.trim(),
      }
      if (formState.kubeconfig.trim()) {
        payload.kubeconfig = formState.kubeconfig
      }
      if (formState.token.trim()) {
        payload.token = formState.token
      }
      if (formState.ca_cert.trim()) {
        payload.ca_cert = formState.ca_cert
      }
      if (editingCluster) {
        return k8sApi.updateCluster(editingCluster.id, payload)
      }
      return k8sApi.createCluster(payload)
    },
    onSuccess: () => {
      toast.success(editingCluster ? '集群配置已更新。' : 'Kubernetes 集群已接入。')
      setDrawerOpen(false)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '保存集群配置失败。')),
  })

  const testClusterMutation = useMutation({
    mutationFn: (clusterId: number) => k8sApi.testCluster(clusterId),
    onSuccess: (result) => {
      toast.success(`连接成功：${result.version} · ${result.node_count} 节点 · ${result.latency_ms}ms`)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '集群连通性检测失败。')),
  })

  const deleteClusterMutation = useMutation({
    mutationFn: (clusterId: number) => k8sApi.deleteCluster(clusterId),
    onSuccess: () => {
      toast.success('已移除集群配置。')
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '移除集群失败。')),
  })

  const createBindingMutation = useMutation({
    mutationFn: () => {
      const namespaces = bindingNamespaces
        .split(/[\n,]+/)
        .map((item) => item.trim())
        .filter(Boolean)
      return k8sApi.createBinding({
        project: Number(bindingProjectId),
        cluster: Number(bindingClusterId),
        allowed_namespaces: namespaces,
        default_namespace: bindingDefaultNamespace.trim() || namespaces[0] || 'default',
        allow_exec: bindingAllowExec,
        allow_ai_write: bindingAllowAiWrite,
      })
    },
    onSuccess: () => {
      toast.success('项目命名空间授权已添加。')
      setBindingDialogOpen(false)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '添加项目授权失败。')),
  })

  const deleteBindingMutation = useMutation({
    mutationFn: (bindingId: number) => k8sApi.deleteBinding(bindingId),
    onSuccess: () => {
      toast.success('已撤销项目命名空间授权。')
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '撤销授权失败。')),
  })

  const handleOpenCreate = () => {
    setEditingCluster(null)
    setFormState(createInitialForm())
    setParsedContexts([])
    setDrawerOpen(true)
  }

  const handleOpenEdit = (cluster: K8sCluster) => {
    setEditingCluster(cluster)
    setFormState(createInitialForm(cluster))
    setParsedContexts(cluster.kube_context ? [cluster.kube_context] : [])
    setDrawerOpen(true)
  }

  const handleParseKubeconfig = async () => {
    if (!formState.kubeconfig.trim()) {
      return
    }
    try {
      const metadata = await k8sApi.parseKubeconfig(formState.kubeconfig)
      setParsedContexts(metadata.contexts)
      setFormState((current) => ({
        ...current,
        kube_context: current.kube_context || metadata.current_context,
        api_server: current.api_server || metadata.api_server,
      }))
      toast.success(`已识别 ${metadata.contexts.length} 个 Context。`)
    } catch (error) {
      toast.error(errorMessage(error, '解析 Kubeconfig 失败。'))
    }
  }

  const syncSources = syncSourcesQuery.data ?? []
  const clusters = clustersQuery.data ?? []
  const bindings = bindingsQuery.data ?? []

  return (
    <div className="flex flex-col gap-6">
      <Card className="overflow-hidden">
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-divider-regular px-4 py-3">
          <div>
            <h3 className="text-sm font-semibold text-text-primary">
              GitLab 同步源 ({syncSources.length})
            </h3>
            <p className="mt-0.5 text-xs text-text-tertiary">
              手动从 GitLab 仓库拉取多 Context kubeconfig 并自动拆包加密同步，完整保留手动设置的集群名称与项目授权。
            </p>
          </div>
          <Button
            size="small"
            variant="secondary"
            onClick={() => {
              setEditingSyncSource(null)
              setSyncForm(createInitialSyncForm())
              setSyncDrawerOpen(true)
            }}
          >
            <span className="icon-[ri--git-branch-line] mr-1 h-4 w-4" />
            添加 GitLab 同步源
          </Button>
        </div>

        {syncSources.length === 0 ? (
          <div className="px-4 py-6 text-center text-xs text-text-tertiary">
            尚未配置 GitLab 同步源，点击右上角添加后可一键同步仓库中的最新 kubeconfig 集群。
          </div>
        ) : (
          <div className="divide-y divide-divider-subtle">
            {syncSources.map((source) => (
              <div key={source.id} className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                <div className="flex flex-col gap-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-sm font-medium text-text-primary">{source.name}</span>
                    <Badge
                      tone={
                        source.last_sync_status === 'succeeded'
                          ? 'green'
                          : source.last_sync_status === 'failed'
                            ? 'red'
                            : source.last_sync_status === 'skipped'
                              ? 'blue'
                              : 'gray'
                      }
                      size="small"
                    >
                      {source.last_sync_status === 'succeeded'
                        ? '同步成功'
                        : source.last_sync_status === 'failed'
                          ? '同步失败'
                          : source.last_sync_status === 'skipped'
                            ? '无变更'
                            : '未同步'}
                    </Badge>
                    <Badge tone="gray" size="small">
                      已关联 {source.cluster_count} 个集群
                    </Badge>
                  </div>
                  <div className="text-xs text-text-secondary">
                    {source.gitlab_base_url} · {source.repository_path} ({source.branch} : {source.file_path})
                  </div>
                  {source.last_sync_summary ? (
                    <div
                      className={`text-xs ${
                        source.last_sync_status === 'failed' ? 'text-text-destructive' : 'text-text-tertiary'
                      }`}
                    >
                      {source.last_sync_summary}
                      {source.last_commit_sha ? ` · Commit ${source.last_commit_sha.slice(0, 8)}` : ''}
                      {source.last_synced_at ? ` · ${formatRelative(source.last_synced_at)}` : ''}
                    </div>
                  ) : null}
                </div>
                <div className="flex items-center gap-1.5">
                  <Button
                    size="small"
                    loading={syncingSourceId === source.id}
                    onClick={() => void handleTriggerSync(source, false)}
                  >
                    <span className="icon-[ri--refresh-line] mr-1 h-4 w-4" />
                    立即同步
                  </Button>
                  <Button
                    size="small"
                    variant="secondary"
                    loading={syncingSourceId === source.id}
                    onClick={() => void handleTriggerSync(source, true)}
                  >
                    强制刷新
                  </Button>
                  <Button
                    size="small"
                    variant="ghost"
                    onClick={() => {
                      setEditingSyncSource(source)
                      setSyncForm(createInitialSyncForm(source))
                      setSyncDrawerOpen(true)
                    }}
                  >
                    编辑
                  </Button>
                  <Button
                    size="small"
                    variant="ghost"
                    tone="destructive"
                    onClick={() => deleteSyncSourceMutation.mutate(source.id)}
                  >
                    删除
                  </Button>
                </div>
              </div>
            ))}
          </div>
        )}
      </Card>

      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h3 className="text-sm font-semibold text-text-primary">已接入集群 ({clusters.length})</h3>
          <p className="mt-0.5 text-xs text-text-tertiary">
            凭据通过平台密钥加密落库、内存零落盘加载，永不向前端回传明文。
          </p>
        </div>
        <Button size="small" onClick={handleOpenCreate}>
          <span className="icon-[ri--add-line] mr-1 h-4 w-4" />
          接入集群
        </Button>
      </div>

      {clustersQuery.isLoading ? (
        <Loading label="正在加载集群列表..." />
      ) : clusters.length === 0 ? (
        <EmptyState
          icon="icon-[ri--ship-2-line]"
          title="尚未接入任何 Kubernetes 集群"
          description="点击右上角「接入集群」，支持 Kubeconfig、Bearer Token 与 In-Cluster 模式。"
        />
      ) : (
        <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
          {clusters.map((cluster) => (
            <Card key={cluster.id} className="flex flex-col justify-between gap-3 p-4">
              <div className="flex flex-col gap-2">
                <div className="flex items-start justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-sm font-semibold text-text-primary">{cluster.name}</span>
                    {cluster.environment ? (
                      <Badge tone={ENV_TONE[cluster.environment]} size="small" uppercase>
                        {cluster.environment}
                      </Badge>
                    ) : null}
                    {cluster.is_default ? (
                      <Badge tone="blue" size="small">
                        默认集群
                      </Badge>
                    ) : null}
                  </div>
                  <div className="flex items-center gap-1.5">
                    <Button
                      size="small"
                      variant="secondary"
                      loading={testClusterMutation.isPending}
                      onClick={() => testClusterMutation.mutate(cluster.id)}
                    >
                      测试连通
                    </Button>
                    <Button size="small" variant="ghost" onClick={() => handleOpenEdit(cluster)}>
                      编辑
                    </Button>
                    <Button
                      size="small"
                      variant="ghost"
                      tone="destructive"
                      onClick={() => deleteClusterMutation.mutate(cluster.id)}
                    >
                      删除
                    </Button>
                  </div>
                </div>

                <div className="flex flex-wrap items-center gap-2 text-xs text-text-secondary">
                  <StatusDot tone={cluster.last_version ? 'success' : 'disabled'} />
                  <span>{cluster.last_version || '尚未探测版本'}</span>
                  {cluster.last_node_count > 0 ? <span>· {cluster.last_node_count} Nodes</span> : null}
                  {cluster.last_latency_ms !== null ? <span>· {cluster.last_latency_ms}ms</span> : null}
                </div>

                <div className="truncate text-xs text-text-tertiary">
                  API Server: {cluster.api_server || (cluster.auth_type === 'in_cluster' ? 'In-Cluster' : '-')}
                </div>

                <div className="flex flex-wrap gap-1.5 pt-1">
                  <Badge tone="gray" size="small">
                    {cluster.auth_type === 'kubeconfig'
                      ? 'Kubeconfig 加密托管'
                      : cluster.auth_type === 'token'
                        ? 'ServiceAccount Token'
                        : 'In-Cluster'}
                  </Badge>
                  {cluster.require_prod_confirm && cluster.environment === 'prod' ? (
                    <Badge tone="orange" size="small">
                      生产二次确认保护
                    </Badge>
                  ) : null}
                  <Badge tone={cluster.allow_ai_write ? 'blue' : 'gray'} size="small">
                    {cluster.allow_ai_write ? '允许 AI MCP 写操作' : 'AI 写操作已禁用'}
                  </Badge>
                  <Badge tone="gray" size="small">
                    已授权 {cluster.project_binding_count} 个项目
                  </Badge>
                  {cluster.sync_source_name ? (
                    <Badge tone="blue" size="small">
                      GitLab 同步 · {cluster.synced_context || cluster.kube_context}
                    </Badge>
                  ) : null}
                  {!cluster.enabled ? (
                    <Badge tone="red" size="small">
                      已停用
                    </Badge>
                  ) : null}
                </div>
              </div>
            </Card>
          ))}
        </div>
      )}

      <Card className="overflow-hidden">
        <div className="flex items-center justify-between border-b border-divider-regular px-4 py-3">
          <div>
            <h3 className="text-sm font-semibold text-text-primary">项目命名空间授权矩阵</h3>
            <p className="mt-0.5 text-xs text-text-tertiary">
              支持精确命名空间名称或通配前缀（例如 game-*、perfsight）。
            </p>
          </div>
          <Button
            size="small"
            variant="secondary"
            disabled={clusters.length === 0 || projects.length === 0}
            onClick={() => {
              setBindingProjectId(String(projects[0]?.id ?? ''))
              setBindingClusterId(String(clusters[0]?.id ?? ''))
              setBindingNamespaces('default')
              setBindingDefaultNamespace('default')
              setBindingAllowExec(true)
              setBindingAllowAiWrite(false)
              setBindingDialogOpen(true)
            }}
          >
            + 添加项目授权
          </Button>
        </div>

        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                <th className="px-4 py-2.5 font-medium">所属项目</th>
                <th className="px-4 py-2.5 font-medium">授权集群</th>
                <th className="px-4 py-2.5 font-medium">允许的 Namespaces</th>
                <th className="px-4 py-2.5 font-medium">默认命名空间</th>
                <th className="px-4 py-2.5 font-medium">Exec 终端</th>
                <th className="px-4 py-2.5 font-medium">AI 写操作</th>
                <th className="px-4 py-2.5 text-right font-medium">操作</th>
              </tr>
            </thead>
            <tbody>
              {bindings.length === 0 ? (
                <tr>
                  <td colSpan={7} className="px-4 py-8 text-center text-text-tertiary">
                    尚未配置项目命名空间授权。
                  </td>
                </tr>
              ) : (
                bindings.map((binding) => (
                  <tr key={binding.id} className="border-b border-divider-subtle">
                    <td className="px-4 py-3 font-medium text-text-primary">{binding.project_name}</td>
                    <td className="px-4 py-3">
                      <div className="flex items-center gap-1.5">
                        <span className="text-text-primary">{binding.cluster_name}</span>
                        {binding.cluster_environment ? (
                          <Badge tone={ENV_TONE[binding.cluster_environment]} size="small" uppercase>
                            {binding.cluster_environment}
                          </Badge>
                        ) : null}
                      </div>
                    </td>
                    <td className="px-4 py-3">
                      <div className="flex flex-wrap gap-1">
                        {binding.allowed_namespaces.map((pattern) => (
                          <Badge key={pattern} tone="gray" size="small">
                            {pattern}
                          </Badge>
                        ))}
                      </div>
                    </td>
                    <td className="px-4 py-3 text-text-secondary">{binding.default_namespace || '-'}</td>
                    <td className="px-4 py-3">
                      <Badge tone={binding.allow_exec ? 'green' : 'gray'} size="small">
                        {binding.allow_exec ? '允许' : '禁止'}
                      </Badge>
                    </td>
                    <td className="px-4 py-3">
                      <Badge tone={binding.allow_ai_write ? 'blue' : 'gray'} size="small">
                        {binding.allow_ai_write ? '开启' : '关闭'}
                      </Badge>
                    </td>
                    <td className="px-4 py-3 text-right">
                      <Button
                        size="small"
                        variant="ghost"
                        tone="destructive"
                        onClick={() => deleteBindingMutation.mutate(binding.id)}
                      >
                        撤销
                      </Button>
                    </td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      </Card>

      <Drawer
        open={syncDrawerOpen}
        onOpenChange={setSyncDrawerOpen}
        title={editingSyncSource ? `编辑 GitLab 同步源 · ${editingSyncSource.name}` : '添加 GitLab 同步源'}
        description="点击「立即同步」后，将通过 GitLab API 读取指定 kubeconfig 文件并按 Context 自动拆分为独立加密集群。"
        width={520}
        footer={
          <div className="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => setSyncDrawerOpen(false)}>
              取消
            </Button>
            <Button loading={saveSyncSourceMutation.isPending} onClick={() => saveSyncSourceMutation.mutate()}>
              保存同步源
            </Button>
          </div>
        }
      >
        <div className="flex flex-col gap-4">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Field label="同步源名称" required>
              <Input
                value={syncForm.name}
                onChange={(event) => setSyncForm((current) => ({ ...current, name: event.target.value }))}
                placeholder="例如：GEM 发布集群配置"
              />
            </Field>
            <Field label="唯一标识（slug）" required>
              <Input
                value={syncForm.slug}
                onChange={(event) => setSyncForm((current) => ({ ...current, slug: event.target.value }))}
                placeholder="例如：gem-publish"
              />
            </Field>
          </div>
          <Field label="GitLab 地址" required>
            <Input
              value={syncForm.gitlab_base_url}
              onChange={(event) => setSyncForm((current) => ({ ...current, gitlab_base_url: event.target.value }))}
              placeholder="http://git.gem.io"
            />
          </Field>
          <Field label="仓库路径或项目 ID" required>
            <Input
              value={syncForm.repository_path}
              onChange={(event) => setSyncForm((current) => ({ ...current, repository_path: event.target.value }))}
              placeholder="tasknexus/tasknexus-gem-publish"
            />
          </Field>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Field label="分支">
              <Input
                value={syncForm.branch}
                onChange={(event) => setSyncForm((current) => ({ ...current, branch: event.target.value }))}
                placeholder="main"
              />
            </Field>
            <Field label="Kubeconfig 文件路径">
              <Input
                value={syncForm.file_path}
                onChange={(event) => setSyncForm((current) => ({ ...current, file_path: event.target.value }))}
                placeholder="k8s/config"
              />
            </Field>
          </div>
          <Field label="GitLab Access Token（需 read_repository 或 read_api）">
            <Input
              type="password"
              value={syncForm.access_token}
              onChange={(event) => setSyncForm((current) => ({ ...current, access_token: event.target.value }))}
              placeholder={editingSyncSource?.has_access_token ? '已加密存储，留空保持不变...' : '输入 GitLab Personal / Project Token'}
            />
          </Field>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Field label="仅包含 Context（逗号分隔，留空同步全部）">
              <Input
                value={syncForm.context_include}
                onChange={(event) => setSyncForm((current) => ({ ...current, context_include: event.target.value }))}
                placeholder="例如：internal, *-test"
              />
            </Field>
            <Field label="排除 Context（逗号分隔，可选）">
              <Input
                value={syncForm.context_exclude}
                onChange={(event) => setSyncForm((current) => ({ ...current, context_exclude: event.target.value }))}
                placeholder="例如：deprecated-*"
              />
            </Field>
          </div>
          <Field label="远端移除旧 Context 时的处理策略">
            <SegmentedControl
              value={syncForm.missing_context_policy}
              onChange={(value) => setSyncForm((current) => ({ ...current, missing_context_policy: value }))}
              options={[
                { value: 'disable', label: '自动停用' },
                { value: 'keep', label: '保留不变' },
                { value: 'delete', label: '自动删除' },
              ]}
            />
          </Field>
          <div className="flex flex-col gap-2.5 rounded-lg border border-divider-regular bg-background-section p-3">
            <Switch
              checked={syncForm.auto_test_connection}
              onChange={(checked) => setSyncForm((current) => ({ ...current, auto_test_connection: checked }))}
              label="新增或变更集群后自动测试连通性"
            />
            <Switch
              checked={syncForm.verify_ssl}
              onChange={(checked) => setSyncForm((current) => ({ ...current, verify_ssl: checked }))}
              label="校验 GitLab HTTPS 证书"
            />
            <Switch
              checked={syncForm.default_verify_cluster_ssl}
              onChange={(checked) => setSyncForm((current) => ({ ...current, default_verify_cluster_ssl: checked }))}
              label="新建集群默认校验 K8s API TLS 证书"
            />
          </div>
        </div>
      </Drawer>

      <Drawer
        open={drawerOpen}
        onOpenChange={setDrawerOpen}
        title={editingCluster ? `编辑集群 · ${editingCluster.name}` : '接入 Kubernetes 集群'}
        description="凭据保存后将由宿主密钥加密存储，编辑时留空凭据字段将保持原有密钥不变。"
        width={520}
        footer={
          <div className="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => setDrawerOpen(false)}>
              取消
            </Button>
            <Button loading={saveClusterMutation.isPending} onClick={() => saveClusterMutation.mutate()}>
              保存集群
            </Button>
          </div>
        }
      >
        <div className="flex flex-col gap-4">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Field label="集群名称" required>
              <Input
                value={formState.name}
                onChange={(event) => setFormState((current) => ({ ...current, name: event.target.value }))}
                placeholder="例如：杭州生产集群"
              />
            </Field>
            <Field label="集群标识（slug）" required>
              <Input
                value={formState.slug}
                onChange={(event) => setFormState((current) => ({ ...current, slug: event.target.value }))}
                placeholder="例如：prod-cn-hangzhou"
              />
            </Field>
          </div>

          <Field label="环境标签（可选）">
            <SegmentedControl
              value={formState.environment}
              onChange={(value) => setFormState((current) => ({ ...current, environment: value }))}
              options={[
                { value: '', label: '不设置' },
                { value: 'dev', label: 'DEV' },
                { value: 'test', label: 'TEST' },
                { value: 'staging', label: 'STAGING' },
                { value: 'prod', label: 'PROD' },
              ]}
            />
          </Field>

          <Field label="接入认证方式">
            <SegmentedControl
              value={formState.auth_type}
              onChange={(value) => setFormState((current) => ({ ...current, auth_type: value }))}
              options={[
                { value: 'kubeconfig', label: 'Kubeconfig YAML' },
                { value: 'token', label: 'Bearer Token' },
                { value: 'in_cluster', label: 'In-Cluster' },
              ]}
            />
          </Field>

          {formState.auth_type === 'kubeconfig' ? (
            <>
              <Field
                label="Kubeconfig YAML 内容"
                required={!editingCluster}
                action={
                  <Button size="small" variant="ghost" onClick={handleParseKubeconfig}>
                    解析 Context
                  </Button>
                }
              >
                <Textarea
                  mono
                  rows={6}
                  value={formState.kubeconfig}
                  onChange={(event) => setFormState((current) => ({ ...current, kubeconfig: event.target.value }))}
                  placeholder={editingCluster?.has_kubeconfig ? '已加密存储，留空保持不变...' : '粘贴完整的 kubeconfig YAML'}
                />
              </Field>
              <Field label="Context 名称">
                {parsedContexts.length > 0 ? (
                  <Select
                    value={formState.kube_context}
                    onChange={(value) => setFormState((current) => ({ ...current, kube_context: String(value) }))}
                    options={parsedContexts.map((context) => ({ value: context, label: context }))}
                  />
                ) : (
                  <Input
                    value={formState.kube_context}
                    onChange={(event) => setFormState((current) => ({ ...current, kube_context: event.target.value }))}
                    placeholder="留空默认使用 current-context"
                  />
                )}
              </Field>
            </>
          ) : null}

          {formState.auth_type === 'token' ? (
            <>
              <Field label="API Server 地址" required>
                <Input
                  value={formState.api_server}
                  onChange={(event) => setFormState((current) => ({ ...current, api_server: event.target.value }))}
                  placeholder="https://10.16.10.2:6443"
                />
              </Field>
              <Field label="ServiceAccount Bearer Token" required={!editingCluster}>
                <Textarea
                  mono
                  rows={3}
                  value={formState.token}
                  onChange={(event) => setFormState((current) => ({ ...current, token: event.target.value }))}
                  placeholder={editingCluster?.has_token ? '已加密存储，留空保持不变...' : '输入 Bearer Token'}
                />
              </Field>
              <Field label="CA 证书（PEM，可选）">
                <Textarea
                  mono
                  rows={3}
                  value={formState.ca_cert}
                  onChange={(event) => setFormState((current) => ({ ...current, ca_cert: event.target.value }))}
                  placeholder="可选 PEM 格式集群根证书"
                />
              </Field>
            </>
          ) : null}

          <Field label="默认命名空间">
            <Input
              value={formState.default_namespace}
              onChange={(event) => setFormState((current) => ({ ...current, default_namespace: event.target.value }))}
            />
          </Field>

          <div className="flex flex-col gap-2.5 rounded-lg border border-divider-regular bg-background-section p-3">
            <Switch
              checked={formState.verify_ssl}
              onChange={(checked) => setFormState((current) => ({ ...current, verify_ssl: checked }))}
              label="校验 API Server TLS 证书"
            />
            <Switch
              checked={formState.require_prod_confirm}
              onChange={(checked) => setFormState((current) => ({ ...current, require_prod_confirm: checked }))}
              label="生产环境危险操作二次输入名称确认"
            />
            <Switch
              checked={formState.allow_ai_write}
              onChange={(checked) => setFormState((current) => ({ ...current, allow_ai_write: checked }))}
              label="允许 AI MCP 执行写操作（重启 / 扩缩容）"
            />
            <Switch
              checked={formState.is_default}
              onChange={(checked) => setFormState((current) => ({ ...current, is_default: checked }))}
              label="设为平台默认集群"
            />
          </div>
        </div>
      </Drawer>

      <Dialog
        open={bindingDialogOpen}
        onOpenChange={setBindingDialogOpen}
        title="添加项目命名空间授权"
        footer={
          <div className="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => setBindingDialogOpen(false)}>
              取消
            </Button>
            <Button loading={createBindingMutation.isPending} onClick={() => createBindingMutation.mutate()}>
              确认授权
            </Button>
          </div>
        }
      >
        <div className="flex flex-col gap-3">
          <Field label="目标项目" required>
            <Select
              value={bindingProjectId}
              onChange={(value) => setBindingProjectId(String(value))}
              options={projects.map((project) => ({ value: String(project.id), label: project.name }))}
            />
          </Field>
          <Field label="授权集群" required>
            <Select
              value={bindingClusterId}
              onChange={(value) => setBindingClusterId(String(value))}
              options={clusters.map((cluster) => ({
                value: String(cluster.id),
                label: cluster.environment
                  ? `${cluster.name} (${cluster.environment.toUpperCase()})`
                  : cluster.name,
              }))}
            />
          </Field>
          <Field label="允许的命名空间（逗号或换行分隔，支持 * 通配前缀）" required>
            <Textarea
              rows={3}
              value={bindingNamespaces}
              onChange={(event) => setBindingNamespaces(event.target.value)}
              placeholder="例如：game-prod, perfsight, qa-*"
            />
          </Field>
          <Field label="默认命名空间">
            <Input
              value={bindingDefaultNamespace}
              onChange={(event) => setBindingDefaultNamespace(event.target.value)}
            />
          </Field>
          <Switch checked={bindingAllowExec} onChange={setBindingAllowExec} label="允许项目成员打开容器 Web Exec 终端" />
          <Switch checked={bindingAllowAiWrite} onChange={setBindingAllowAiWrite} label="允许 AI MCP 对该项目命名空间执行写操作" />
        </div>
      </Dialog>
    </div>
  )
}
