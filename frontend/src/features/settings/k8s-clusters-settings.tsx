import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { useNavigate } from 'react-router'
import {
  Badge,
  Button,
  Dialog,
  Drawer,
  EmptyState,
  Field,
  Input,
  Panel,
  ResourceToolbar,
  SecretField,
  SegmentedControl,
  Select,
  SettingSwitch,
  SettingsQueryGuard,
  SettingsSection,
  StatusDot,
  Tabs,
  Textarea,
  cn,
  confirm,
  errorMessage,
  formatRelative,
  toast,
  useProjects,
  type PluginGeneralSettingsSectionProps,
  type StatusDotTone,
} from '@tasknexus/plugin-sdk'
import { ClusterMonogramAvatar } from '@/features/console/components/k8s-primitives'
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
  type K8sProjectBinding,
} from '@/service/k8s-api'

type SettingsTab = 'clusters' | 'sync-sources' | 'bindings'
type EnvironmentFilter = 'all' | Exclude<K8sEnvironment, ''>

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
    context_include: source.context_include.join(', '),
    context_exclude: source.context_exclude.join(', '),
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

function resolveClusterStatusTone(cluster: K8sCluster, testError?: string): StatusDotTone {
  if (!cluster.enabled) {
    return 'disabled'
  }
  if (testError) {
    return 'error'
  }
  if (cluster.last_version) {
    return 'success'
  }
  if (cluster.last_checked_at) {
    return 'error'
  }
  return 'disabled'
}

export function K8sClustersSettingsPanel(_props: PluginGeneralSettingsSectionProps) {
  const { t } = useTranslation('k8sSettings')
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const projectsQuery = useProjects()
  const projects = projectsQuery.data ?? []

  const [activeTab, setActiveTab] = useState<SettingsTab>('clusters')
  const [clusterSearch, setClusterSearch] = useState('')
  const [environmentFilter, setEnvironmentFilter] = useState<EnvironmentFilter>('all')
  const [syncSourceSearch, setSyncSourceSearch] = useState('')
  const [bindingSearch, setBindingSearch] = useState('')

  const [testingClusterId, setTestingClusterId] = useState<number | null>(null)
  const [clusterTestErrors, setClusterTestErrors] = useState<Record<number, string>>({})

  const [syncDrawerOpen, setSyncDrawerOpen] = useState(false)
  const [editingSyncSource, setEditingSyncSource] = useState<K8sGitLabSyncSource | null>(null)
  const [syncForm, setSyncForm] = useState<SyncSourceFormState>(() => createInitialSyncForm())
  const [syncingSourceId, setSyncingSourceId] = useState<number | null>(null)
  const [syncingForce, setSyncingForce] = useState(false)

  const [drawerOpen, setDrawerOpen] = useState(false)
  const [editingCluster, setEditingCluster] = useState<K8sCluster | null>(null)
  const [formState, setFormState] = useState<ClusterFormState>(() => createInitialForm())
  const [parsedContexts, setParsedContexts] = useState<string[]>([])

  const [bindingDialogOpen, setBindingDialogOpen] = useState(false)
  const [editingBinding, setEditingBinding] = useState<K8sProjectBinding | null>(null)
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

  const refetchAll = () => {
    void Promise.all([clustersQuery.refetch(), syncSourcesQuery.refetch(), bindingsQuery.refetch()])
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
      toast.success(editingSyncSource ? t('syncSources.updatedSuccess') : t('syncSources.createdSuccess'))
      setSyncDrawerOpen(false)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, t('syncSources.saveFailed'))),
  })

  const deleteSyncSourceMutation = useMutation({
    mutationFn: (sourceId: number) => k8sApi.deleteSyncSource(sourceId),
    onSuccess: () => {
      toast.success(t('syncSources.deletedSuccess'))
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, t('syncSources.deleteFailed'))),
  })

  const handleDeleteSyncSource = async (source: K8sGitLabSyncSource) => {
    const confirmed = await confirm({
      title: t('syncSources.deleteConfirmTitle'),
      description: t('syncSources.deleteConfirmDescription', { name: source.name }),
      confirmText: t('common.delete'),
      cancelText: t('common.cancel'),
      destructive: true,
    })
    if (confirmed) {
      deleteSyncSourceMutation.mutate(source.id)
    }
  }

  const handleTriggerSync = async (source: K8sGitLabSyncSource, force = false) => {
    setSyncingSourceId(source.id)
    setSyncingForce(force)
    try {
      const response = await k8sApi.triggerSyncSource(source.id, force)
      toast.success(t('syncSources.syncSuccess', { name: source.name, summary: response.result.summary }))
      refreshAll()
    } catch (error) {
      toast.error(errorMessage(error, t('syncSources.syncFailed')))
      refreshAll()
    } finally {
      setSyncingSourceId(null)
      setSyncingForce(false)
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
      if (editingCluster) {
        setClusterTestErrors((current) => {
          const next = { ...current }
          delete next[editingCluster.id]
          return next
        })
      }
      toast.success(editingCluster ? t('clusters.updatedSuccess') : t('clusters.createdSuccess'))
      setDrawerOpen(false)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, t('clusters.saveFailed'))),
  })

  const testClusterMutation = useMutation({
    mutationFn: (clusterId: number) => k8sApi.testCluster(clusterId),
    onMutate: (clusterId) => {
      setTestingClusterId(clusterId)
    },
    onSuccess: (result, clusterId) => {
      setClusterTestErrors((current) => {
        const next = { ...current }
        delete next[clusterId]
        return next
      })
      toast.success(
        t('clusters.testSuccess', {
          version: result.version,
          nodeCount: result.node_count,
          latency: result.latency_ms,
        }),
      )
      refreshAll()
    },
    onError: (error, clusterId) => {
      const message = errorMessage(error, t('clusters.testFailed'))
      setClusterTestErrors((current) => ({ ...current, [clusterId]: message }))
      toast.error(message)
    },
    onSettled: () => {
      setTestingClusterId(null)
    },
  })

  const deleteClusterMutation = useMutation({
    mutationFn: (clusterId: number) => k8sApi.deleteCluster(clusterId),
    onSuccess: () => {
      toast.success(t('clusters.deletedSuccess'))
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, t('clusters.deleteFailed'))),
  })

  const handleDeleteCluster = async (cluster: K8sCluster) => {
    const confirmed = await confirm({
      title: t('clusters.deleteConfirmTitle'),
      description: t('clusters.deleteConfirmDescription', { name: cluster.name }),
      confirmText: t('common.delete'),
      cancelText: t('common.cancel'),
      destructive: true,
    })
    if (confirmed) {
      deleteClusterMutation.mutate(cluster.id)
    }
  }

  const saveBindingMutation = useMutation({
    mutationFn: () => {
      const namespaces = parsePatternText(bindingNamespaces)
      const defaultNamespace = bindingDefaultNamespace.trim() || namespaces[0] || 'default'
      if (editingBinding) {
        return k8sApi.updateBinding(editingBinding.id, {
          allowed_namespaces: namespaces,
          default_namespace: defaultNamespace,
          allow_exec: bindingAllowExec,
          allow_ai_write: bindingAllowAiWrite,
        })
      }
      return k8sApi.createBinding({
        project: Number(bindingProjectId),
        cluster: Number(bindingClusterId),
        allowed_namespaces: namespaces,
        default_namespace: defaultNamespace,
        allow_exec: bindingAllowExec,
        allow_ai_write: bindingAllowAiWrite,
      })
    },
    onSuccess: () => {
      toast.success(editingBinding ? t('bindings.updatedSuccess') : t('bindings.createdSuccess'))
      setBindingDialogOpen(false)
      setEditingBinding(null)
      refreshAll()
    },
    onError: (error) =>
      toast.error(errorMessage(error, editingBinding ? t('bindings.updateFailed') : t('bindings.createFailed'))),
  })

  const deleteBindingMutation = useMutation({
    mutationFn: (bindingId: number) => k8sApi.deleteBinding(bindingId),
    onSuccess: () => {
      toast.success(t('bindings.deletedSuccess'))
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, t('bindings.deleteFailed'))),
  })

  const handleRevokeBinding = async (bindingId: number, projectName: string, clusterName: string) => {
    const confirmed = await confirm({
      title: t('bindings.revokeConfirmTitle'),
      description: t('bindings.revokeConfirmDescription', {
        project: projectName,
        cluster: clusterName,
      }),
      confirmText: t('common.revoke'),
      cancelText: t('common.cancel'),
      destructive: true,
    })
    if (confirmed) {
      deleteBindingMutation.mutate(bindingId)
    }
  }

  const handleOpenCreateCluster = () => {
    setEditingCluster(null)
    setFormState(createInitialForm())
    setParsedContexts([])
    setDrawerOpen(true)
  }

  const handleOpenEditCluster = (cluster: K8sCluster) => {
    setEditingCluster(cluster)
    setFormState(createInitialForm(cluster))
    setParsedContexts(cluster.kube_context ? [cluster.kube_context] : [])
    setDrawerOpen(true)
  }

  const handleOpenCreateSyncSource = () => {
    setEditingSyncSource(null)
    setSyncForm(createInitialSyncForm())
    setSyncDrawerOpen(true)
  }

  const handleOpenEditSyncSource = (source: K8sGitLabSyncSource) => {
    setEditingSyncSource(source)
    setSyncForm(createInitialSyncForm(source))
    setSyncDrawerOpen(true)
  }

  const handleOpenCreateBinding = () => {
    setEditingBinding(null)
    setBindingProjectId(String(projects[0]?.id ?? ''))
    setBindingClusterId(String(clusters[0]?.id ?? ''))
    setBindingNamespaces('default')
    setBindingDefaultNamespace('default')
    setBindingAllowExec(true)
    setBindingAllowAiWrite(false)
    setBindingDialogOpen(true)
  }

  const handleOpenEditBinding = (binding: K8sProjectBinding) => {
    setEditingBinding(binding)
    setBindingProjectId(String(binding.project))
    setBindingClusterId(String(binding.cluster))
    setBindingNamespaces(binding.allowed_namespaces.join(', '))
    setBindingDefaultNamespace(binding.default_namespace)
    setBindingAllowExec(binding.allow_exec)
    setBindingAllowAiWrite(binding.allow_ai_write)
    setBindingDialogOpen(true)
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
      toast.success(t('clusters.parseSuccess', { count: metadata.contexts.length }))
    } catch (error) {
      toast.error(errorMessage(error, t('clusters.parseFailed')))
    }
  }

  const syncSources = syncSourcesQuery.data ?? []
  const clusters = clustersQuery.data ?? []
  const bindings = bindingsQuery.data ?? []

  const filteredClusters = useMemo(() => {
    const keyword = clusterSearch.trim().toLowerCase()
    return clusters.filter((cluster) => {
      if (environmentFilter !== 'all' && cluster.environment !== environmentFilter) {
        return false
      }
      if (!keyword) {
        return true
      }
      return (
        cluster.name.toLowerCase().includes(keyword) ||
        cluster.slug.toLowerCase().includes(keyword) ||
        cluster.api_server.toLowerCase().includes(keyword)
      )
    })
  }, [clusters, clusterSearch, environmentFilter])

  const filteredSyncSources = useMemo(() => {
    const keyword = syncSourceSearch.trim().toLowerCase()
    if (!keyword) {
      return syncSources
    }
    return syncSources.filter(
      (source) =>
        source.name.toLowerCase().includes(keyword) ||
        source.slug.toLowerCase().includes(keyword) ||
        source.repository_path.toLowerCase().includes(keyword) ||
        source.branch.toLowerCase().includes(keyword),
    )
  }, [syncSources, syncSourceSearch])

  const filteredBindings = useMemo(() => {
    const keyword = bindingSearch.trim().toLowerCase()
    if (!keyword) {
      return bindings
    }
    return bindings.filter(
      (binding) =>
        binding.project_name.toLowerCase().includes(keyword) ||
        binding.cluster_name.toLowerCase().includes(keyword) ||
        binding.cluster_slug.toLowerCase().includes(keyword) ||
        binding.default_namespace.toLowerCase().includes(keyword) ||
        binding.allowed_namespaces.some((pattern) => pattern.toLowerCase().includes(keyword)),
    )
  }, [bindings, bindingSearch])

  const isClusterFormValid =
    Boolean(formState.name.trim()) &&
    Boolean(formState.slug.trim()) &&
    (formState.auth_type === 'kubeconfig'
      ? Boolean(editingCluster?.has_kubeconfig || formState.kubeconfig.trim())
      : formState.auth_type === 'token'
        ? Boolean(formState.api_server.trim()) && Boolean(editingCluster?.has_token || formState.token.trim())
        : true)

  const isSyncFormValid =
    Boolean(syncForm.name.trim()) &&
    Boolean(syncForm.slug.trim()) &&
    Boolean(syncForm.gitlab_base_url.trim()) &&
    Boolean(syncForm.repository_path.trim())

  const isBindingFormValid =
    Boolean(bindingProjectId) &&
    Boolean(bindingClusterId) &&
    parsePatternText(bindingNamespaces).length > 0

  const isLoading = clustersQuery.isLoading || syncSourcesQuery.isLoading || bindingsQuery.isLoading
  const isError = clustersQuery.isError || syncSourcesQuery.isError || bindingsQuery.isError
  const queryError = clustersQuery.error ?? syncSourcesQuery.error ?? bindingsQuery.error

  return (
    <SettingsQueryGuard
      isLoading={isLoading}
      isError={isError}
      error={queryError}
      errorTitle={t('common.loadFailed')}
      onRetry={refetchAll}
    >
      <div className="flex flex-col gap-5">
        <Tabs
          value={activeTab}
          onChange={setActiveTab}
          items={[
            {
              value: 'clusters',
              label: t('tabs.clusters'),
              icon: 'icon-[ri--ship-2-line]',
              badge: (
                <Badge tone="gray" size="small" className="tabular-nums">
                  {clusters.length}
                </Badge>
              ),
            },
            {
              value: 'sync-sources',
              label: t('tabs.syncSources'),
              icon: 'icon-[ri--git-branch-line]',
              badge: (
                <Badge tone="gray" size="small" className="tabular-nums">
                  {syncSources.length}
                </Badge>
              ),
            },
            {
              value: 'bindings',
              label: t('tabs.bindings'),
              icon: 'icon-[ri--shield-keyhole-line]',
              badge: (
                <Badge tone="gray" size="small" className="tabular-nums">
                  {bindings.length}
                </Badge>
              ),
            },
          ]}
        />

        {activeTab === 'clusters' ? (
          <div className="flex flex-col gap-4">
            <ResourceToolbar
              search={clusterSearch}
              onSearchChange={setClusterSearch}
              searchPlaceholder={t('clusters.searchPlaceholder')}
              filters={
                <SegmentedControl
                  size="small"
                  value={environmentFilter}
                  onChange={setEnvironmentFilter}
                  options={[
                    { value: 'all', label: t('common.all') },
                    { value: 'prod', label: 'PROD' },
                    { value: 'staging', label: 'STAGING' },
                    { value: 'test', label: 'TEST' },
                    { value: 'dev', label: 'DEV' },
                  ]}
                />
              }
              summary={t('clusters.summary', { count: filteredClusters.length, total: clusters.length })}
              actions={
                <Button size="small" variant="primary" onClick={handleOpenCreateCluster}>
                  <span className="icon-[ri--add-line] size-4" />
                  {t('clusters.connectAction')}
                </Button>
              }
            />

            {clusters.length === 0 ? (
              <EmptyState
                icon="icon-[ri--ship-2-line]"
                title={t('clusters.emptyTitle')}
                description={t('clusters.emptyDescription')}
                action={
                  <Button size="small" variant="primary" onClick={handleOpenCreateCluster}>
                    <span className="icon-[ri--add-line] size-4" />
                    {t('clusters.connectAction')}
                  </Button>
                }
              />
            ) : filteredClusters.length === 0 ? (
              <EmptyState
                icon="icon-[ri--search-line]"
                title={t('clusters.filteredEmptyTitle')}
                description={t('clusters.filteredEmptyDescription')}
                action={
                  <Button
                    size="small"
                    variant="secondary"
                    onClick={() => {
                      setClusterSearch('')
                      setEnvironmentFilter('all')
                    }}
                  >
                    {t('common.resetFilter')}
                  </Button>
                }
              />
            ) : (
              <div className="grid grid-cols-1 gap-3.5 md:grid-cols-2 2xl:grid-cols-3">
                {filteredClusters.map((cluster) => {
                  const testError = clusterTestErrors[cluster.id]
                  const statusTone = resolveClusterStatusTone(cluster, testError)
                  return (
                    <Panel
                      key={cluster.id}
                      className={cn(
                        'flex flex-col justify-between gap-3 border-l-2 p-4 transition-colors hover:bg-background-default-hover/50',
                        !cluster.enabled
                          ? 'border-l-divider-deep opacity-75'
                          : statusTone === 'success'
                            ? 'border-l-state-success-solid'
                            : statusTone === 'error'
                              ? 'border-l-state-destructive-solid'
                              : 'border-l-state-accent-solid',
                      )}
                    >
                      <div className="flex flex-col gap-2.5">
                        <div className="flex items-start justify-between gap-2">
                          <div className="flex min-w-0 items-center gap-2.5">
                            <ClusterMonogramAvatar cluster={cluster} size="sm" />
                            <div className="flex min-w-0 flex-col gap-0.5">
                              <div className="flex flex-wrap items-center gap-1.5">
                                <span className="text-text-primary system-sm-semibold">{cluster.name}</span>
                                {cluster.environment ? (
                                  <Badge tone={ENV_TONE[cluster.environment]} size="small" uppercase>
                                    {cluster.environment}
                                  </Badge>
                                ) : null}
                                {cluster.is_default ? (
                                  <Badge tone="blue" size="small">
                                    {t('clusters.defaultBadge')}
                                  </Badge>
                                ) : null}
                                {!cluster.enabled ? (
                                  <Badge tone="red" size="small">
                                    {t('clusters.disabledBadge')}
                                  </Badge>
                                ) : null}
                              </div>
                              <span className="truncate text-text-tertiary system-xs-regular">{cluster.slug}</span>
                            </div>
                          </div>

                          <div className="flex shrink-0 items-center gap-1">
                            <Button
                              size="small"
                              variant="secondary"
                              loading={testingClusterId === cluster.id}
                              onClick={() => testClusterMutation.mutate(cluster.id)}
                            >
                              {t('clusters.testAction')}
                            </Button>
                            <Button
                              size="small"
                              variant="ghost"
                              onClick={() => handleOpenEditCluster(cluster)}
                            >
                              {t('common.edit')}
                            </Button>
                            <Button
                              size="small"
                              variant="ghost"
                              tone="destructive"
                              onClick={() => void handleDeleteCluster(cluster)}
                            >
                              {t('common.delete')}
                            </Button>
                          </div>
                        </div>

                        <div className="flex flex-wrap items-center gap-2 rounded-lg bg-background-section px-2.5 py-1.5 text-text-secondary system-xs-regular">
                          <StatusDot tone={statusTone} />
                          {!cluster.enabled ? (
                            <span className="text-text-tertiary">{t('clusters.disabledStatus')}</span>
                          ) : testError ? (
                            <span className="text-text-destructive">{testError}</span>
                          ) : cluster.last_version ? (
                            <>
                              <span className="tabular-nums text-text-primary system-xs-semibold">
                                {cluster.last_version}
                              </span>
                              {cluster.last_node_count > 0 ? (
                                <span className="tabular-nums">
                                  · {t('clusters.nodeCount', { count: cluster.last_node_count })}
                                </span>
                              ) : null}
                              {cluster.last_latency_ms !== null ? (
                                <span className="tabular-nums text-text-success">· {cluster.last_latency_ms}ms</span>
                              ) : null}
                            </>
                          ) : cluster.last_checked_at ? (
                            <span className="text-text-destructive">{t('clusters.probeFailed')}</span>
                          ) : (
                            <span className="text-text-tertiary">{t('clusters.notProbed')}</span>
                          )}
                        </div>

                        <div className="truncate text-text-tertiary system-xs-regular">
                          {t('clusters.apiServerLabel', {
                            server: cluster.api_server || (cluster.auth_type === 'in_cluster' ? 'In-Cluster' : '-'),
                          })}
                        </div>

                        {cluster.description ? (
                          <div className="line-clamp-2 text-text-secondary system-xs-regular">
                            {cluster.description}
                          </div>
                        ) : null}

                        <div className="flex flex-wrap gap-1.5 pt-1">
                          <Badge tone="gray" size="small">
                            {cluster.auth_type === 'kubeconfig'
                              ? t('clusters.authKubeconfig')
                              : cluster.auth_type === 'token'
                                ? t('clusters.authToken')
                                : t('clusters.authInCluster')}
                          </Badge>
                          {cluster.require_prod_confirm && cluster.environment === 'prod' ? (
                            <Badge tone="orange" size="small">
                              {t('clusters.prodConfirmBadge')}
                            </Badge>
                          ) : null}
                          <Badge tone={cluster.allow_ai_write ? 'blue' : 'gray'} size="small">
                            {cluster.allow_ai_write ? t('clusters.aiWriteEnabled') : t('clusters.aiWriteDisabled')}
                          </Badge>
                          <Badge tone="gray" size="small" className="tabular-nums">
                            {t('clusters.bindingCount', { count: cluster.project_binding_count })}
                          </Badge>
                          {cluster.sync_source_name ? (
                            <Badge tone="blue" size="small">
                              {t('clusters.syncSourceBadge', {
                                context: cluster.synced_context || cluster.kube_context,
                              })}
                            </Badge>
                          ) : null}
                        </div>
                      </div>
                    </Panel>
                  )
                })}
              </div>
            )}
          </div>
        ) : null}

        {activeTab === 'sync-sources' ? (
          <div className="flex flex-col gap-4">
            <ResourceToolbar
              search={syncSourceSearch}
              onSearchChange={setSyncSourceSearch}
              searchPlaceholder={t('syncSources.searchPlaceholder')}
              summary={t('syncSources.summary', { count: filteredSyncSources.length })}
              actions={
                <Button size="small" variant="primary" onClick={handleOpenCreateSyncSource}>
                  <span className="icon-[ri--git-branch-line] size-4" />
                  {t('syncSources.addAction')}
                </Button>
              }
            />

            <SettingsSection
              icon="icon-[ri--git-branch-line]"
              iconTone="accent"
              title={t('syncSources.sectionTitle')}
              description={t('syncSources.sectionDescription')}
              badge={
                <Badge tone="gray" size="small" className="tabular-nums">
                  {filteredSyncSources.length}
                </Badge>
              }
              noPadding
            >
              {syncSources.length === 0 ? (
                <div className="p-6">
                  <EmptyState
                    icon="icon-[ri--git-branch-line]"
                    title={t('syncSources.emptyTitle')}
                    description={t('syncSources.emptyDescription')}
                    action={
                      <Button size="small" variant="primary" onClick={handleOpenCreateSyncSource}>
                        <span className="icon-[ri--git-branch-line] size-4" />
                        {t('syncSources.addAction')}
                      </Button>
                    }
                  />
                </div>
              ) : filteredSyncSources.length === 0 ? (
                <div className="p-6">
                  <EmptyState
                    icon="icon-[ri--search-line]"
                    title={t('syncSources.filteredEmptyTitle')}
                    description={t('syncSources.filteredEmptyDescription')}
                    action={
                      <Button size="small" variant="secondary" onClick={() => setSyncSourceSearch('')}>
                        {t('common.resetFilter')}
                      </Button>
                    }
                  />
                </div>
              ) : (
                <div className="divide-y divide-divider-subtle">
                  {filteredSyncSources.map((source) => (
                    <div
                      key={source.id}
                      className="flex flex-wrap items-center justify-between gap-3 px-5 py-3.5"
                    >
                      <div className="flex min-w-0 flex-col gap-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-text-primary system-sm-semibold">{source.name}</span>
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
                              ? t('syncSources.statusSucceeded')
                              : source.last_sync_status === 'failed'
                                ? t('syncSources.statusFailed')
                                : source.last_sync_status === 'skipped'
                                  ? t('syncSources.statusSkipped')
                                  : t('syncSources.statusIdle')}
                          </Badge>
                          <Badge tone="gray" size="small" className="tabular-nums">
                            {t('syncSources.clusterCount', { count: source.cluster_count })}
                          </Badge>
                        </div>
                        <div className="text-text-secondary system-xs-regular">
                          {source.gitlab_base_url} · {source.repository_path} ({source.branch} : {source.file_path})
                        </div>
                        {source.last_sync_summary ? (
                          <div
                            className={`system-xs-regular ${
                              source.last_sync_status === 'failed' ? 'text-text-destructive' : 'text-text-tertiary'
                            }`}
                          >
                            {source.last_sync_summary}
                            {source.last_commit_sha ? ` · Commit ${source.last_commit_sha.slice(0, 8)}` : ''}
                            {source.last_synced_at ? ` · ${formatRelative(source.last_synced_at)}` : ''}
                          </div>
                        ) : null}
                      </div>

                      <div className="flex shrink-0 items-center gap-1.5">
                        <Button
                          size="small"
                          variant="secondary"
                          loading={syncingSourceId === source.id && !syncingForce}
                          disabled={syncingSourceId === source.id && syncingForce}
                          onClick={() => void handleTriggerSync(source, false)}
                        >
                          <span className="icon-[ri--refresh-line] size-3.5" />
                          {t('syncSources.syncNow')}
                        </Button>
                        <Button
                          size="small"
                          variant="secondary"
                          loading={syncingSourceId === source.id && syncingForce}
                          disabled={syncingSourceId === source.id && !syncingForce}
                          onClick={() => void handleTriggerSync(source, true)}
                        >
                          {t('syncSources.forceRefresh')}
                        </Button>
                        <Button
                          size="small"
                          variant="ghost"
                          onClick={() => handleOpenEditSyncSource(source)}
                        >
                          {t('common.edit')}
                        </Button>
                        <Button
                          size="small"
                          variant="ghost"
                          tone="destructive"
                          onClick={() => void handleDeleteSyncSource(source)}
                        >
                          {t('common.delete')}
                        </Button>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </SettingsSection>
          </div>
        ) : null}

        {activeTab === 'bindings' ? (
          <div className="flex flex-col gap-4">
            <ResourceToolbar
              search={bindingSearch}
              onSearchChange={setBindingSearch}
              searchPlaceholder={t('bindings.searchPlaceholder')}
              summary={t('bindings.summary', { count: filteredBindings.length })}
              actions={
                <Button
                  size="small"
                  variant="primary"
                  disabled={clusters.length === 0 || projects.length === 0}
                  onClick={handleOpenCreateBinding}
                >
                  <span className="icon-[ri--add-line] size-4" />
                  {t('bindings.addAction')}
                </Button>
              }
            />

            <SettingsSection
              icon="icon-[ri--shield-keyhole-line]"
              iconTone="accent"
              title={t('bindings.sectionTitle')}
              description={t('bindings.sectionDescription')}
              badge={
                <Badge tone="gray" size="small" className="tabular-nums">
                  {filteredBindings.length}
                </Badge>
              }
              noPadding
            >
              <div className="overflow-x-auto">
                <table className="w-full border-collapse text-left">
                  <thead>
                    <tr className="border-b border-divider-regular bg-background-section text-text-tertiary system-xs-medium">
                      <th className="px-5 py-2.5">{t('bindings.colProject')}</th>
                      <th className="px-4 py-2.5">{t('bindings.colCluster')}</th>
                      <th className="px-4 py-2.5">{t('bindings.colNamespaces')}</th>
                      <th className="px-4 py-2.5">{t('bindings.colDefaultNamespace')}</th>
                      <th className="px-4 py-2.5">{t('bindings.colExec')}</th>
                      <th className="px-4 py-2.5">{t('bindings.colAiWrite')}</th>
                      <th className="px-5 py-2.5 text-right">{t('bindings.colActions')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {filteredBindings.length === 0 ? (
                      <tr>
                        <td
                          colSpan={7}
                          className="px-5 py-10 text-center text-text-tertiary system-xs-regular"
                        >
                          {bindings.length === 0 ? t('bindings.emptyText') : t('bindings.filteredEmptyText')}
                        </td>
                      </tr>
                    ) : (
                      filteredBindings.map((binding) => (
                        <tr key={binding.id} className="border-b border-divider-subtle last:border-b-0">
                          <td className="px-5 py-3 text-text-primary system-sm-medium">
                            {binding.project_name}
                          </td>
                          <td className="px-4 py-3">
                            <div className="flex items-center gap-1.5">
                              <span className="text-text-primary system-xs-medium">{binding.cluster_name}</span>
                              {binding.cluster_environment ? (
                                <Badge tone={ENV_TONE[binding.cluster_environment]} size="small" uppercase>
                                  {binding.cluster_environment}
                                </Badge>
                              ) : null}
                            </div>
                          </td>
                          <td className="px-4 py-3">
                            <div className="flex flex-wrap gap-1">
                              {binding.allowed_namespaces.map((pattern) =>
                                pattern.includes('*') ? (
                                  <Badge key={pattern} tone="gray" size="small">
                                    {pattern}
                                  </Badge>
                                ) : (
                                  <button
                                    key={pattern}
                                    type="button"
                                    onClick={() =>
                                      navigate(
                                        `/k8s?clusterId=${binding.cluster}&namespace=${encodeURIComponent(pattern)}`,
                                      )
                                    }
                                    className="inline-flex items-center gap-1 rounded-md bg-badge-accent-bg px-1.5 py-0.5 text-text-accent transition-colors system-2xs-semibold hover:bg-state-accent-hover-alt"
                                  >
                                    <span>{pattern}</span>
                                    <span className="icon-[ri--arrow-right-up-line] size-3" />
                                  </button>
                                ),
                              )}
                            </div>
                          </td>
                          <td className="px-4 py-3 text-text-secondary system-xs-regular">
                            {binding.default_namespace || '-'}
                          </td>
                          <td className="px-4 py-3">
                            <Badge tone={binding.allow_exec ? 'green' : 'gray'} size="small">
                              {binding.allow_exec ? t('bindings.execAllowed') : t('bindings.execDenied')}
                            </Badge>
                          </td>
                          <td className="px-4 py-3">
                            <Badge tone={binding.allow_ai_write ? 'blue' : 'gray'} size="small">
                              {binding.allow_ai_write ? t('bindings.aiWriteEnabled') : t('bindings.aiWriteDisabled')}
                            </Badge>
                          </td>
                          <td className="px-5 py-3 text-right">
                            <div className="flex items-center justify-end gap-1">
                              <Button
                                size="small"
                                variant="secondary"
                                onClick={() => handleOpenEditBinding(binding)}
                              >
                                {t('common.edit')}
                              </Button>
                              <Button
                                size="small"
                                variant="ghost"
                                tone="destructive"
                                onClick={() =>
                                  void handleRevokeBinding(binding.id, binding.project_name, binding.cluster_name)
                                }
                              >
                                {t('common.revoke')}
                              </Button>
                            </div>
                          </td>
                        </tr>
                      ))
                    )}
                  </tbody>
                </table>
              </div>
            </SettingsSection>
          </div>
        ) : null}

        <Drawer
          open={syncDrawerOpen}
          onOpenChange={setSyncDrawerOpen}
          title={
            editingSyncSource
              ? t('syncDrawer.editTitle', { name: editingSyncSource.name })
              : t('syncDrawer.createTitle')
          }
          description={t('syncDrawer.description')}
          width={560}
          footer={
            <div className="flex justify-end gap-2">
              <Button variant="secondary" onClick={() => setSyncDrawerOpen(false)}>
                {t('common.cancel')}
              </Button>
              <Button
                variant="primary"
                disabled={!isSyncFormValid}
                loading={saveSyncSourceMutation.isPending}
                onClick={() => saveSyncSourceMutation.mutate()}
              >
                {t('syncDrawer.saveAction')}
              </Button>
            </div>
          }
        >
          <div className="flex flex-col gap-4">
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field label={t('syncDrawer.nameLabel')} required>
                <Input
                  value={syncForm.name}
                  onChange={(event) => setSyncForm((current) => ({ ...current, name: event.target.value }))}
                  placeholder={t('syncDrawer.namePlaceholder')}
                />
              </Field>
              <Field label={t('syncDrawer.slugLabel')} required>
                <Input
                  value={syncForm.slug}
                  onChange={(event) => setSyncForm((current) => ({ ...current, slug: event.target.value }))}
                  placeholder={t('syncDrawer.slugPlaceholder')}
                />
              </Field>
            </div>
            <Field label={t('syncDrawer.gitlabUrlLabel')} required>
              <Input
                value={syncForm.gitlab_base_url}
                onChange={(event) =>
                  setSyncForm((current) => ({ ...current, gitlab_base_url: event.target.value }))
                }
                placeholder={t('syncDrawer.gitlabUrlPlaceholder')}
              />
            </Field>
            <Field label={t('syncDrawer.repoPathLabel')} required>
              <Input
                value={syncForm.repository_path}
                onChange={(event) =>
                  setSyncForm((current) => ({ ...current, repository_path: event.target.value }))
                }
                placeholder={t('syncDrawer.repoPathPlaceholder')}
              />
            </Field>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field label={t('syncDrawer.branchLabel')}>
                <Input
                  value={syncForm.branch}
                  onChange={(event) => setSyncForm((current) => ({ ...current, branch: event.target.value }))}
                  placeholder="main"
                />
              </Field>
              <Field label={t('syncDrawer.filePathLabel')}>
                <Input
                  value={syncForm.file_path}
                  onChange={(event) => setSyncForm((current) => ({ ...current, file_path: event.target.value }))}
                  placeholder="k8s/config"
                />
              </Field>
            </div>
            <SecretField
              label={t('syncDrawer.accessTokenLabel')}
              value={syncForm.access_token}
              configured={editingSyncSource?.has_access_token}
              hint={t('syncDrawer.accessTokenHint')}
              placeholder={
                editingSyncSource?.has_access_token
                  ? t('syncDrawer.accessTokenConfiguredPlaceholder')
                  : t('syncDrawer.accessTokenPlaceholder')
              }
              onChange={(value) => setSyncForm((current) => ({ ...current, access_token: value }))}
            />
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field label={t('syncDrawer.contextIncludeLabel')}>
                <Input
                  value={syncForm.context_include}
                  onChange={(event) =>
                    setSyncForm((current) => ({ ...current, context_include: event.target.value }))
                  }
                  placeholder={t('syncDrawer.contextIncludePlaceholder')}
                />
              </Field>
              <Field label={t('syncDrawer.contextExcludeLabel')}>
                <Input
                  value={syncForm.context_exclude}
                  onChange={(event) =>
                    setSyncForm((current) => ({ ...current, context_exclude: event.target.value }))
                  }
                  placeholder={t('syncDrawer.contextExcludePlaceholder')}
                />
              </Field>
            </div>
            <Field label={t('syncDrawer.missingPolicyLabel')}>
              <SegmentedControl
                value={syncForm.missing_context_policy}
                onChange={(value) =>
                  setSyncForm((current) => ({ ...current, missing_context_policy: value }))
                }
                options={[
                  { value: 'disable', label: t('syncDrawer.policyDisable') },
                  { value: 'keep', label: t('syncDrawer.policyKeep') },
                  { value: 'delete', label: t('syncDrawer.policyDelete') },
                ]}
              />
            </Field>
            <div className="flex flex-col gap-2">
              <SettingSwitch
                compact
                title={t('syncDrawer.autoTestTitle')}
                checked={syncForm.auto_test_connection}
                onChange={(checked) =>
                  setSyncForm((current) => ({ ...current, auto_test_connection: checked }))
                }
              />
              <SettingSwitch
                compact
                title={t('syncDrawer.verifySslTitle')}
                checked={syncForm.verify_ssl}
                onChange={(checked) => setSyncForm((current) => ({ ...current, verify_ssl: checked }))}
              />
              <SettingSwitch
                compact
                title={t('syncDrawer.defaultVerifyClusterSslTitle')}
                checked={syncForm.default_verify_cluster_ssl}
                onChange={(checked) =>
                  setSyncForm((current) => ({ ...current, default_verify_cluster_ssl: checked }))
                }
              />
            </div>
          </div>
        </Drawer>

        <Drawer
          open={drawerOpen}
          onOpenChange={setDrawerOpen}
          title={
            editingCluster
              ? t('clusterDrawer.editTitle', { name: editingCluster.name })
              : t('clusterDrawer.createTitle')
          }
          description={t('clusterDrawer.description')}
          width={560}
          footer={
            <div className="flex justify-end gap-2">
              <Button variant="secondary" onClick={() => setDrawerOpen(false)}>
                {t('common.cancel')}
              </Button>
              <Button
                variant="primary"
                disabled={!isClusterFormValid}
                loading={saveClusterMutation.isPending}
                onClick={() => saveClusterMutation.mutate()}
              >
                {t('clusterDrawer.saveAction')}
              </Button>
            </div>
          }
        >
          <div className="flex flex-col gap-4">
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field label={t('clusterDrawer.nameLabel')} required>
                <Input
                  value={formState.name}
                  onChange={(event) => setFormState((current) => ({ ...current, name: event.target.value }))}
                  placeholder={t('clusterDrawer.namePlaceholder')}
                />
              </Field>
              <Field label={t('clusterDrawer.slugLabel')} required>
                <Input
                  value={formState.slug}
                  onChange={(event) => setFormState((current) => ({ ...current, slug: event.target.value }))}
                  placeholder={t('clusterDrawer.slugPlaceholder')}
                />
              </Field>
            </div>

            <Field label={t('clusterDrawer.environmentLabel')}>
              <SegmentedControl
                value={formState.environment}
                onChange={(value) => setFormState((current) => ({ ...current, environment: value }))}
                options={[
                  { value: '', label: t('common.unset') },
                  { value: 'dev', label: 'DEV' },
                  { value: 'test', label: 'TEST' },
                  { value: 'staging', label: 'STAGING' },
                  { value: 'prod', label: 'PROD' },
                ]}
              />
            </Field>

            <Field label={t('clusterDrawer.authTypeLabel')}>
              <SegmentedControl
                value={formState.auth_type}
                onChange={(value) => setFormState((current) => ({ ...current, auth_type: value }))}
                options={[
                  { value: 'kubeconfig', label: t('clusterDrawer.authKubeconfigOption') },
                  { value: 'token', label: t('clusterDrawer.authTokenOption') },
                  { value: 'in_cluster', label: t('clusterDrawer.authInClusterOption') },
                ]}
              />
            </Field>

            {formState.auth_type === 'kubeconfig' ? (
              <>
                <Field
                  label={t('clusterDrawer.kubeconfigLabel')}
                  required={!editingCluster?.has_kubeconfig}
                  action={
                    <Button size="small" variant="ghost" onClick={handleParseKubeconfig}>
                      {t('clusterDrawer.parseContextAction')}
                    </Button>
                  }
                >
                  <Textarea
                    mono
                    rows={6}
                    value={formState.kubeconfig}
                    onChange={(event) =>
                      setFormState((current) => ({ ...current, kubeconfig: event.target.value }))
                    }
                    placeholder={
                      editingCluster?.has_kubeconfig
                        ? t('clusterDrawer.kubeconfigConfiguredPlaceholder')
                        : t('clusterDrawer.kubeconfigPlaceholder')
                    }
                  />
                </Field>
                <Field label={t('clusterDrawer.contextLabel')}>
                  {parsedContexts.length > 0 ? (
                    <Select
                      value={formState.kube_context}
                      onChange={(value) =>
                        setFormState((current) => ({ ...current, kube_context: String(value) }))
                      }
                      options={parsedContexts.map((context) => ({ value: context, label: context }))}
                    />
                  ) : (
                    <Input
                      value={formState.kube_context}
                      onChange={(event) =>
                        setFormState((current) => ({ ...current, kube_context: event.target.value }))
                      }
                      placeholder={t('clusterDrawer.contextPlaceholder')}
                    />
                  )}
                </Field>
              </>
            ) : null}

            {formState.auth_type === 'token' ? (
              <>
                <Field label={t('clusterDrawer.apiServerLabel')} required>
                  <Input
                    value={formState.api_server}
                    onChange={(event) =>
                      setFormState((current) => ({ ...current, api_server: event.target.value }))
                    }
                    placeholder={t('clusterDrawer.apiServerPlaceholder')}
                  />
                </Field>
                <Field label={t('clusterDrawer.tokenLabel')} required={!editingCluster?.has_token}>
                  <Textarea
                    mono
                    rows={3}
                    value={formState.token}
                    onChange={(event) => setFormState((current) => ({ ...current, token: event.target.value }))}
                    placeholder={
                      editingCluster?.has_token
                        ? t('clusterDrawer.tokenConfiguredPlaceholder')
                        : t('clusterDrawer.tokenPlaceholder')
                    }
                  />
                </Field>
                <Field label={t('clusterDrawer.caCertLabel')}>
                  <Textarea
                    mono
                    rows={3}
                    value={formState.ca_cert}
                    onChange={(event) => setFormState((current) => ({ ...current, ca_cert: event.target.value }))}
                    placeholder={t('clusterDrawer.caCertPlaceholder')}
                  />
                </Field>
              </>
            ) : null}

            <Field label={t('clusterDrawer.defaultNamespaceLabel')}>
              <Input
                value={formState.default_namespace}
                onChange={(event) =>
                  setFormState((current) => ({ ...current, default_namespace: event.target.value }))
                }
              />
            </Field>

            <Field label={t('clusterDrawer.descriptionLabel')}>
              <Textarea
                rows={2}
                value={formState.description}
                onChange={(event) =>
                  setFormState((current) => ({ ...current, description: event.target.value }))
                }
                placeholder={t('clusterDrawer.descriptionPlaceholder')}
              />
            </Field>

            <div className="flex flex-col gap-2">
              <SettingSwitch
                compact
                title={t('clusterDrawer.enabledTitle')}
                description={t('clusterDrawer.enabledDescription')}
                checked={formState.enabled}
                onChange={(checked) => setFormState((current) => ({ ...current, enabled: checked }))}
              />
              <SettingSwitch
                compact
                title={t('clusterDrawer.verifySslTitle')}
                checked={formState.verify_ssl}
                onChange={(checked) => setFormState((current) => ({ ...current, verify_ssl: checked }))}
              />
              <SettingSwitch
                compact
                title={t('clusterDrawer.requireProdConfirmTitle')}
                checked={formState.require_prod_confirm}
                onChange={(checked) =>
                  setFormState((current) => ({ ...current, require_prod_confirm: checked }))
                }
              />
              <SettingSwitch
                compact
                title={t('clusterDrawer.allowAiWriteTitle')}
                checked={formState.allow_ai_write}
                onChange={(checked) => setFormState((current) => ({ ...current, allow_ai_write: checked }))}
              />
              <SettingSwitch
                compact
                title={t('clusterDrawer.isDefaultTitle')}
                checked={formState.is_default}
                onChange={(checked) => setFormState((current) => ({ ...current, is_default: checked }))}
              />
            </div>
          </div>
        </Drawer>

        <Dialog
          open={bindingDialogOpen}
          onOpenChange={(open) => {
            setBindingDialogOpen(open)
            if (!open) {
              setEditingBinding(null)
            }
          }}
          title={
            editingBinding
              ? t('bindingDialog.editTitle', {
                  project: editingBinding.project_name,
                  cluster: editingBinding.cluster_name,
                })
              : t('bindingDialog.title')
          }
          footer={
            <div className="flex justify-end gap-2">
              <Button variant="secondary" onClick={() => setBindingDialogOpen(false)}>
                {t('common.cancel')}
              </Button>
              <Button
                variant="primary"
                disabled={!isBindingFormValid}
                loading={saveBindingMutation.isPending}
                onClick={() => saveBindingMutation.mutate()}
              >
                {editingBinding ? t('bindingDialog.saveAction') : t('bindingDialog.confirmAction')}
              </Button>
            </div>
          }
        >
          <div className="flex flex-col gap-3">
            <Field label={t('bindingDialog.projectLabel')} required>
              <Select
                disabled={Boolean(editingBinding)}
                value={bindingProjectId}
                onChange={(value) => setBindingProjectId(String(value))}
                options={projects.map((project) => ({ value: String(project.id), label: project.name }))}
              />
            </Field>
            <Field label={t('bindingDialog.clusterLabel')} required>
              <Select
                disabled={Boolean(editingBinding)}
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
            <Field label={t('bindingDialog.namespacesLabel')} required>
              <Textarea
                rows={3}
                value={bindingNamespaces}
                onChange={(event) => setBindingNamespaces(event.target.value)}
                placeholder={t('bindingDialog.namespacesPlaceholder')}
              />
            </Field>
            <Field label={t('bindingDialog.defaultNamespaceLabel')}>
              <Input
                value={bindingDefaultNamespace}
                onChange={(event) => setBindingDefaultNamespace(event.target.value)}
              />
            </Field>
            <div className="flex flex-col gap-2">
              <SettingSwitch
                compact
                title={t('bindingDialog.allowExecTitle')}
                checked={bindingAllowExec}
                onChange={setBindingAllowExec}
              />
              <SettingSwitch
                compact
                title={t('bindingDialog.allowAiWriteTitle')}
                checked={bindingAllowAiWrite}
                onChange={setBindingAllowAiWrite}
              />
            </div>
          </div>
        </Dialog>
      </div>
    </SettingsQueryGuard>
  )
}
