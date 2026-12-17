import { useEffect, useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useNavigate, useSearchParams } from 'react-router'
import {
  Badge,
  Button,
  Card,
  Dialog,
  EmptyState,
  Field,
  Input,
  Loading,
  PageBody,
  PageHeader,
  SearchInput,
  SegmentedControl,
  Select,
  StatusDot,
  Switch,
  Tabs,
  buildPluginConfigPath,
  errorMessage,
  formatRelative,
  toast,
  useCurrentProjectId,
  usePermission,
} from '@tasknexus/plugin-sdk'
import { ApplyYamlDialog } from '@/features/console/components/apply-yaml-dialog'
import { ProdConfirmDialog } from '@/features/console/components/prod-confirm-dialog'
import {
  k8sApi,
  k8sKeys,
  type K8sCluster,
  type K8sEnvironment,
  type K8sWorkload,
  type K8sWorkloadKind,
} from '@/service/k8s-api'

type ConsoleTab = 'workloads' | 'pods' | 'jobs' | 'network' | 'configs' | 'nodes' | 'events' | 'audit'

const ENV_BADGE_TONE: Record<Exclude<K8sEnvironment, ''>, 'red' | 'orange' | 'blue' | 'gray'> = {
  prod: 'red',
  staging: 'orange',
  test: 'blue',
  dev: 'gray',
}

function workloadHealthBadge(workload: K8sWorkload) {
  if (workload.health === 'healthy') {
    return (
      <Badge tone="green" size="small">
        <StatusDot tone="success" />
        <span className="ml-1">运行中</span>
      </Badge>
    )
  }
  if (workload.health === 'progressing') {
    return (
      <Badge tone="blue" size="small">
        <StatusDot tone="normal" pulse />
        <span className="ml-1">
          发布中 · {workload.ready_replicas}/{workload.desired_replicas}
        </span>
      </Badge>
    )
  }
  if (workload.health === 'scaled_zero') {
    return (
      <Badge tone="gray" size="small">
        已缩容至 0
      </Badge>
    )
  }
  return (
    <Badge tone="red" size="small">
      <StatusDot tone="error" />
      <span className="ml-1">异常</span>
    </Badge>
  )
}

export default function K8sConsolePage() {
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const currentProjectId = useCurrentProjectId()
  const [searchParams, setSearchParams] = useSearchParams()

  const canOperate = usePermission('k8s.operate', currentProjectId)
  const canApply = usePermission('k8s.apply', currentProjectId)
  const canDelete = usePermission('k8s.delete', currentProjectId)
  const canManage = usePermission('k8s.manage')

  const [activeTab, setActiveTab] = useState<ConsoleTab>(
    (searchParams.get('tab') as ConsoleTab) || 'workloads',
  )
  const [selectedClusterId, setSelectedClusterId] = useState<number | null>(() => {
    const raw = searchParams.get('clusterId')
    return raw ? Number(raw) : null
  })
  const [selectedNamespace, setSelectedNamespace] = useState<string>(searchParams.get('namespace') || '')
  const [workloadKind, setWorkloadKind] = useState<K8sWorkloadKind>('Deployment')
  const [statusFilter, setStatusFilter] = useState<'all' | 'healthy' | 'progressing' | 'degraded'>('all')
  const [searchText, setSearchText] = useState('')
  const [revealSecrets, setRevealSecrets] = useState(false)
  const [applyOpen, setApplyOpen] = useState(false)

  const [scaleTarget, setScaleTarget] = useState<K8sWorkload | null>(null)
  const [scaleReplicas, setScaleReplicas] = useState('1')
  const [scaleConfirmName, setScaleConfirmName] = useState('')

  const [imageTarget, setImageTarget] = useState<K8sWorkload | null>(null)
  const [imageEdits, setImageEdits] = useState<Record<string, string>>({})

  const [deletePodName, setDeletePodName] = useState<string | null>(null)

  const clustersQuery = useQuery({
    queryKey: k8sKeys.clusters(currentProjectId),
    queryFn: () => k8sApi.listClusters(currentProjectId),
  })

  const clusters = clustersQuery.data ?? []

  useEffect(() => {
    if (clusters.length === 0) {
      return
    }
    if (!selectedClusterId || !clusters.some((item) => item.id === selectedClusterId)) {
      const preferred = clusters.find((item) => item.is_default) ?? clusters[0]
      setSelectedClusterId(preferred.id)
    }
  }, [clusters, selectedClusterId])

  const activeCluster: K8sCluster | undefined = useMemo(
    () => clusters.find((item) => item.id === selectedClusterId),
    [clusters, selectedClusterId],
  )

  const namespacesQuery = useQuery({
    queryKey: k8sKeys.namespaces(selectedClusterId ?? 0, currentProjectId),
    queryFn: () => k8sApi.listNamespaces(selectedClusterId!, currentProjectId),
    enabled: Boolean(selectedClusterId),
  })

  const namespaces = namespacesQuery.data?.namespaces ?? []

  useEffect(() => {
    if (!namespacesQuery.data) {
      return
    }
    const available = namespacesQuery.data.namespaces
    if (!selectedNamespace || (available.length > 0 && !available.includes(selectedNamespace))) {
      setSelectedNamespace(namespacesQuery.data.default_namespace || available[0] || 'default')
    }
  }, [namespacesQuery.data, selectedNamespace])

  useEffect(() => {
    if (!selectedClusterId || !selectedNamespace) {
      return
    }
    setSearchParams(
      {
        clusterId: String(selectedClusterId),
        namespace: selectedNamespace,
        tab: activeTab,
      },
      { replace: true },
    )
  }, [selectedClusterId, selectedNamespace, activeTab, setSearchParams])

  const overviewQuery = useQuery({
    queryKey: k8sKeys.overview(selectedClusterId ?? 0, selectedNamespace, currentProjectId),
    queryFn: () => k8sApi.getOverview(selectedClusterId!, selectedNamespace, currentProjectId),
    enabled: Boolean(selectedClusterId && selectedNamespace),
  })

  const workloadsQuery = useQuery({
    queryKey: k8sKeys.workloads(selectedClusterId ?? 0, selectedNamespace, workloadKind, currentProjectId),
    queryFn: () => k8sApi.listWorkloads(selectedClusterId!, selectedNamespace, workloadKind, currentProjectId),
    enabled: Boolean(selectedClusterId && selectedNamespace && activeTab === 'workloads'),
  })

  const podsQuery = useQuery({
    queryKey: k8sKeys.pods(selectedClusterId ?? 0, selectedNamespace, currentProjectId),
    queryFn: () => k8sApi.listPods(selectedClusterId!, selectedNamespace, currentProjectId),
    enabled: Boolean(selectedClusterId && selectedNamespace && activeTab === 'pods'),
  })

  const jobsQuery = useQuery({
    queryKey: k8sKeys.jobs(selectedClusterId ?? 0, selectedNamespace, currentProjectId),
    queryFn: () => k8sApi.listJobs(selectedClusterId!, selectedNamespace, currentProjectId),
    enabled: Boolean(selectedClusterId && selectedNamespace && activeTab === 'jobs'),
  })

  const networkQuery = useQuery({
    queryKey: k8sKeys.network(selectedClusterId ?? 0, selectedNamespace, currentProjectId),
    queryFn: () => k8sApi.listNetwork(selectedClusterId!, selectedNamespace, currentProjectId),
    enabled: Boolean(selectedClusterId && selectedNamespace && activeTab === 'network'),
  })

  const configsQuery = useQuery({
    queryKey: k8sKeys.configs(selectedClusterId ?? 0, selectedNamespace, revealSecrets, currentProjectId),
    queryFn: () => k8sApi.listConfigs(selectedClusterId!, selectedNamespace, revealSecrets, currentProjectId),
    enabled: Boolean(selectedClusterId && selectedNamespace && activeTab === 'configs'),
  })

  const nodesQuery = useQuery({
    queryKey: k8sKeys.nodes(selectedClusterId ?? 0),
    queryFn: () => k8sApi.listNodes(selectedClusterId!),
    enabled: Boolean(selectedClusterId && activeTab === 'nodes'),
  })

  const eventsQuery = useQuery({
    queryKey: k8sKeys.events(selectedClusterId ?? 0, selectedNamespace, currentProjectId),
    queryFn: () => k8sApi.listEvents(selectedClusterId!, selectedNamespace, currentProjectId),
    enabled: Boolean(selectedClusterId && selectedNamespace && activeTab === 'events'),
  })

  const auditQuery = useQuery({
    queryKey: k8sKeys.auditLogs(selectedClusterId, selectedNamespace, currentProjectId),
    queryFn: () => k8sApi.listAuditLogs(selectedClusterId, selectedNamespace, currentProjectId),
    enabled: Boolean(activeTab === 'audit'),
  })

  const refreshActiveQueries = () => {
    void queryClient.invalidateQueries({ queryKey: k8sKeys.all })
  }

  const restartMutation = useMutation({
    mutationFn: (workload: K8sWorkload) =>
      k8sApi.restartWorkload(selectedClusterId!, selectedNamespace, workload.kind, workload.name, currentProjectId),
    onSuccess: (_, workload) => {
      toast.success(`已触发 ${workload.kind}/${workload.name} 滚动重启。`)
      refreshActiveQueries()
    },
    onError: (error) => toast.error(errorMessage(error, '滚动重启失败。')),
  })

  const scaleMutation = useMutation({
    mutationFn: () =>
      k8sApi.scaleWorkload(
        selectedClusterId!,
        selectedNamespace,
        scaleTarget!.kind,
        scaleTarget!.name,
        Number(scaleReplicas),
        scaleConfirmName,
        currentProjectId,
      ),
    onSuccess: () => {
      toast.success(`已更新 ${scaleTarget!.name} 副本数为 ${scaleReplicas}。`)
      setScaleTarget(null)
      setScaleConfirmName('')
      refreshActiveQueries()
    },
    onError: (error) => toast.error(errorMessage(error, '调整副本数失败。')),
  })

  const setImageMutation = useMutation({
    mutationFn: () =>
      k8sApi.setWorkloadImages(
        selectedClusterId!,
        selectedNamespace,
        imageTarget!.kind,
        imageTarget!.name,
        imageEdits,
        currentProjectId,
      ),
    onSuccess: () => {
      toast.success(`已更新 ${imageTarget!.name} 容器镜像。`)
      setImageTarget(null)
      refreshActiveQueries()
    },
    onError: (error) => toast.error(errorMessage(error, '更新容器镜像失败。')),
  })

  const deletePodMutation = useMutation({
    mutationFn: (confirmName: string) =>
      k8sApi.deletePod(selectedClusterId!, selectedNamespace, deletePodName!, confirmName, currentProjectId),
    onSuccess: () => {
      toast.success(`已删除 Pod ${deletePodName}，控制器将自动重建。`)
      setDeletePodName(null)
      refreshActiveQueries()
    },
    onError: (error) => toast.error(errorMessage(error, '删除 Pod 失败。')),
  })

  const triggerCronJobMutation = useMutation({
    mutationFn: (cronJobName: string) =>
      k8sApi.triggerCronJob(selectedClusterId!, selectedNamespace, cronJobName, currentProjectId),
    onSuccess: (data) => {
      toast.success(`已手动创建 Job：${data.job_name}`)
      refreshActiveQueries()
    },
    onError: (error) => toast.error(errorMessage(error, '触发 CronJob 失败。')),
  })

  const filteredWorkloads = useMemo(() => {
    const items = workloadsQuery.data ?? []
    const keyword = searchText.trim().toLowerCase()
    return items.filter((item) => {
      if (statusFilter !== 'all' && item.health !== statusFilter) {
        return false
      }
      if (!keyword) {
        return true
      }
      return (
        item.name.toLowerCase().includes(keyword) ||
        item.images.some((image) => image.toLowerCase().includes(keyword))
      )
    })
  }, [workloadsQuery.data, statusFilter, searchText])

  if (clustersQuery.isLoading) {
    return (
      <PageBody>
        <Loading label="正在加载 Kubernetes 集群列表..." />
      </PageBody>
    )
  }

  if (clusters.length === 0) {
    return (
      <div className="flex min-h-full flex-col">
        <PageHeader title="Kubernetes 控制台" description="统一管理多集群工作负载、实时日志与运维审计" />
        <PageBody>
          <EmptyState
            icon="icon-[ri--ship-2-line]"
            title="尚未接入可用的 Kubernetes 集群"
            description="请前往插件配置页接入集群并配置项目命名空间授权。"
            action={
              canManage ? (
                <Button onClick={() => navigate(buildPluginConfigPath('k8s'))}>前往配置集群</Button>
              ) : undefined
            }
          />
        </PageBody>
      </div>
    )
  }

  const overview = overviewQuery.data
  const podReadyRatio =
    overview && overview.pod_total > 0 ? Math.round((overview.pod_ready / overview.pod_total) * 100) : 0
  const requireProdConfirm = Boolean(activeCluster?.environment === 'prod' && activeCluster?.require_prod_confirm)

  return (
    <div className="flex min-h-full flex-col">
      <PageHeader
        title="Kubernetes 控制台"
        description={
          activeCluster
            ? `${activeCluster.name}${activeCluster.last_version ? ` · ${activeCluster.last_version}` : ''}${
                activeCluster.last_latency_ms !== null ? ` · ${activeCluster.last_latency_ms}ms` : ''
              }`
            : '多集群可视化运维与排障控制台'
        }
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <div className="flex items-center gap-2">
              <div className="w-52">
                <Select
                  size="small"
                  value={selectedClusterId ?? ''}
                  onChange={(value) => {
                    setSelectedClusterId(Number(value))
                    setSelectedNamespace('')
                  }}
                  options={clusters.map((cluster) => ({
                    value: cluster.id,
                    label: cluster.environment
                      ? `${cluster.name} (${cluster.environment.toUpperCase()})`
                      : cluster.name,
                  }))}
                  placeholder="选择集群"
                />
              </div>
              {activeCluster && activeCluster.environment ? (
                <Badge tone={ENV_BADGE_TONE[activeCluster.environment]} size="small" uppercase>
                  {activeCluster.environment}
                </Badge>
              ) : null}
              <div className="w-44">
                <Select
                  size="small"
                  value={selectedNamespace}
                  onChange={(value) => setSelectedNamespace(String(value))}
                  options={namespaces.map((namespace) => ({ value: namespace, label: namespace }))}
                  placeholder="选择命名空间"
                />
              </div>
            </div>
            <Button size="small" variant="secondary" onClick={refreshActiveQueries}>
              <span className="icon-[ri--refresh-line] mr-1 h-4 w-4" />
              刷新
            </Button>
            {canApply ? (
              <Button size="small" onClick={() => setApplyOpen(true)}>
                <span className="icon-[ri--add-line] mr-1 h-4 w-4" />
                应用 YAML
              </Button>
            ) : null}
          </div>
        }
      >
        <Tabs
          value={activeTab}
          onChange={setActiveTab}
          items={[
            { value: 'workloads', label: '工作负载' },
            { value: 'pods', label: 'Pods' },
            { value: 'jobs', label: 'Jobs & CronJobs' },
            { value: 'network', label: '服务与网络' },
            { value: 'configs', label: '配置与密钥' },
            { value: 'nodes', label: '节点 Nodes' },
            {
              value: 'events',
              label: overview?.warning_event_count ? `事件 Events (${overview.warning_event_count})` : '事件 Events',
            },
            { value: 'audit', label: '审计日志' },
          ]}
        />
      </PageHeader>

      <PageBody>
        <div className="flex flex-col gap-4">
          <div className="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-4">
            <Card className="p-4">
              <div className="flex items-center justify-between text-xs text-text-tertiary">
                <span>运行中 Deployments</span>
                <span className="icon-[ri--stack-line] h-4 w-4" />
              </div>
              <div className="mt-2 flex items-baseline justify-between">
                <span className="text-2xl font-semibold tabular-nums text-text-primary">
                  {overview ? `${overview.deployment_healthy} / ${overview.deployment_total}` : '--'}
                </span>
                {overview && overview.deployment_total > overview.deployment_healthy ? (
                  <Badge tone="red" size="small">
                    {overview.deployment_total - overview.deployment_healthy} 异常
                  </Badge>
                ) : (
                  <Badge tone="green" size="small">
                    全部健康
                  </Badge>
                )}
              </div>
            </Card>

            <Card className="p-4">
              <div className="flex items-center justify-between text-xs text-text-tertiary">
                <span>就绪 Pods</span>
                <span className="icon-[ri--apps-2-line] h-4 w-4" />
              </div>
              <div className="mt-2 flex items-baseline justify-between">
                <span className="text-2xl font-semibold tabular-nums text-text-primary">
                  {overview ? `${overview.pod_ready} / ${overview.pod_total}` : '--'}
                </span>
                <span className="text-xs font-medium tabular-nums text-text-accent">{podReadyRatio}%</span>
              </div>
              <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-background-default-burn">
                <div
                  className="h-full rounded-full bg-state-accent-solid transition-all"
                  style={{ width: `${podReadyRatio}%` }}
                />
              </div>
            </Card>

            <Card className="p-4">
              <div className="flex items-center justify-between text-xs text-text-tertiary">
                <span>异常告警 Pods</span>
                <span className="icon-[ri--alarm-warning-line] h-4 w-4 text-text-destructive" />
              </div>
              <div className="mt-2 flex items-center justify-between gap-2">
                <span className="text-2xl font-semibold tabular-nums text-text-primary">
                  {overview ? overview.abnormal_pods.length : '--'}
                </span>
                {overview && overview.abnormal_pods.length > 0 ? (
                  <Badge tone="red" size="small">
                    {overview.abnormal_pods[0].status}
                  </Badge>
                ) : (
                  <span className="text-xs text-text-success">当前无异常 Pod</span>
                )}
              </div>
            </Card>

            <Card className="p-4">
              <div className="flex items-center justify-between text-xs text-text-tertiary">
                <span>命名空间审计变更</span>
                <span className="icon-[ri--history-line] h-4 w-4" />
              </div>
              <div className="mt-2 flex items-baseline justify-between">
                <span className="text-2xl font-semibold tabular-nums text-text-primary">
                  {overview ? `${overview.recent_change_count} 次` : '--'}
                </span>
                <Button size="small" variant="ghost" onClick={() => setActiveTab('audit')}>
                  查看记录
                </Button>
              </div>
            </Card>
          </div>

          {activeTab === 'workloads' ? (
            <Card className="overflow-hidden">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-divider-regular px-4 py-3">
                <div className="flex flex-wrap items-center gap-3">
                  <SegmentedControl
                    size="small"
                    value={workloadKind}
                    onChange={setWorkloadKind}
                    options={[
                      { value: 'Deployment', label: 'Deployment' },
                      { value: 'StatefulSet', label: 'StatefulSet' },
                      { value: 'DaemonSet', label: 'DaemonSet' },
                    ]}
                  />
                  <SegmentedControl
                    size="small"
                    value={statusFilter}
                    onChange={setStatusFilter}
                    options={[
                      { value: 'all', label: '全部' },
                      { value: 'healthy', label: '健康' },
                      { value: 'progressing', label: '发布中' },
                      { value: 'degraded', label: '异常' },
                    ]}
                  />
                </div>
                <div className="w-64">
                  <SearchInput
                    value={searchText}
                    onChange={setSearchText}
                    placeholder="搜索工作负载名称或镜像 Tag..."
                  />
                </div>
              </div>

              {workloadsQuery.isLoading ? (
                <div className="p-8">
                  <Loading label="正在拉取工作负载列表..." />
                </div>
              ) : filteredWorkloads.length === 0 ? (
                <div className="p-8">
                  <EmptyState
                    icon="icon-[ri--stack-line]"
                    title="暂无匹配的工作负载"
                    description={`当前命名空间 ${selectedNamespace} 下没有符合条件的 ${workloadKind}。`}
                  />
                </div>
              ) : (
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-4 py-2.5 font-medium">工作负载名称</th>
                        <th className="px-4 py-2.5 font-medium">状态</th>
                        <th className="px-4 py-2.5 font-medium">副本数</th>
                        <th className="px-4 py-2.5 font-medium">当前容器镜像</th>
                        <th className="px-4 py-2.5 font-medium">更新策略</th>
                        <th className="px-4 py-2.5 font-medium">创建时间</th>
                        <th className="px-4 py-2.5 text-right font-medium">操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {filteredWorkloads.map((workload) => (
                        <tr
                          key={`${workload.kind}-${workload.name}`}
                          className={`border-b border-divider-subtle transition-colors hover:bg-background-default-hover ${
                            workload.health === 'degraded' ? 'bg-state-destructive-hover/40' : ''
                          }`}
                        >
                          <td className="px-4 py-3">
                            <button
                              type="button"
                              className="font-medium text-text-primary hover:text-text-accent"
                              onClick={() =>
                                navigate(
                                  `/k8s/clusters/${selectedClusterId}/namespaces/${encodeURIComponent(
                                    selectedNamespace,
                                  )}/workloads/${encodeURIComponent(workload.kind)}/${encodeURIComponent(
                                    workload.name,
                                  )}`,
                                )
                              }
                            >
                              {workload.name}
                            </button>
                          </td>
                          <td className="px-4 py-3">{workloadHealthBadge(workload)}</td>
                          <td className="px-4 py-3 tabular-nums text-text-primary">
                            {workload.ready_replicas} / {workload.desired_replicas}
                          </td>
                          <td className="max-w-xs truncate px-4 py-3 text-text-secondary" title={workload.images.join(', ')}>
                            {workload.images[0] || '-'}
                          </td>
                          <td className="px-4 py-3 text-text-secondary">{workload.strategy}</td>
                          <td className="px-4 py-3 tabular-nums text-text-tertiary">
                            {workload.created_at ? formatRelative(workload.created_at) : '-'}
                          </td>
                          <td className="px-4 py-3 text-right">
                            <div className="flex items-center justify-end gap-1.5">
                              <Button
                                size="small"
                                variant={workload.health === 'degraded' ? 'primary' : 'secondary'}
                                tone={workload.health === 'degraded' ? 'destructive' : undefined}
                                onClick={() =>
                                  navigate(
                                    `/k8s/clusters/${selectedClusterId}/namespaces/${encodeURIComponent(
                                      selectedNamespace,
                                    )}/workloads/${encodeURIComponent(workload.kind)}/${encodeURIComponent(
                                      workload.name,
                                    )}`,
                                  )
                                }
                              >
                                {workload.health === 'degraded' ? '排查排障' : '详情'}
                              </Button>
                              {canOperate && workload.kind !== 'DaemonSet' ? (
                                <Button
                                  size="small"
                                  variant="ghost"
                                  onClick={() => {
                                    setScaleTarget(workload)
                                    setScaleReplicas(String(workload.desired_replicas))
                                    setScaleConfirmName('')
                                  }}
                                >
                                  扩缩容
                                </Button>
                              ) : null}
                              {canOperate ? (
                                <>
                                  <Button
                                    size="small"
                                    variant="ghost"
                                    onClick={() => {
                                      const initialMap: Record<string, string> = {}
                                      for (const container of workload.containers) {
                                        initialMap[container.name] = container.image
                                      }
                                      setImageEdits(initialMap)
                                      setImageTarget(workload)
                                    }}
                                  >
                                    换镜像
                                  </Button>
                                  <Button
                                    size="small"
                                    variant="ghost"
                                    loading={restartMutation.isPending}
                                    onClick={() => restartMutation.mutate(workload)}
                                  >
                                    重启
                                  </Button>
                                </>
                              ) : null}
                            </div>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </Card>
          ) : null}

          {activeTab === 'pods' ? (
            <Card className="overflow-hidden">
              {podsQuery.isLoading ? (
                <div className="p-8">
                  <Loading label="正在拉取 Pod 列表..." />
                </div>
              ) : (
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-4 py-2.5 font-medium">Pod 名称</th>
                        <th className="px-4 py-2.5 font-medium">状态</th>
                        <th className="px-4 py-2.5 font-medium">就绪</th>
                        <th className="px-4 py-2.5 font-medium">重启次数</th>
                        <th className="px-4 py-2.5 font-medium">节点 / IP</th>
                        <th className="px-4 py-2.5 font-medium">创建时间</th>
                        <th className="px-4 py-2.5 text-right font-medium">操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(podsQuery.data ?? []).map((pod) => (
                        <tr key={pod.name} className="border-b border-divider-subtle hover:bg-background-default-hover">
                          <td className="px-4 py-3 font-medium text-text-primary">{pod.name}</td>
                          <td className="px-4 py-3">
                            <Badge tone={pod.healthy ? 'green' : pod.phase === 'Succeeded' ? 'gray' : 'red'} size="small">
                              {pod.status}
                            </Badge>
                          </td>
                          <td className="px-4 py-3 tabular-nums">{pod.ready}</td>
                          <td className={`px-4 py-3 tabular-nums ${pod.restarts > 0 ? 'font-semibold text-text-destructive' : ''}`}>
                            {pod.restarts}
                          </td>
                          <td className="px-4 py-3 text-text-secondary">
                            {pod.node_name || '-'} {pod.pod_ip ? `(${pod.pod_ip})` : ''}
                          </td>
                          <td className="px-4 py-3 tabular-nums text-text-tertiary">
                            {pod.created_at ? formatRelative(pod.created_at) : '-'}
                          </td>
                          <td className="px-4 py-3 text-right">
                            {canDelete ? (
                              <Button
                                size="small"
                                variant="ghost"
                                tone="destructive"
                                onClick={() => setDeletePodName(pod.name)}
                              >
                                重建 Pod
                              </Button>
                            ) : null}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </Card>
          ) : null}

          {activeTab === 'jobs' ? (
            <div className="flex flex-col gap-4">
              <Card className="overflow-hidden">
                <div className="border-b border-divider-regular px-4 py-3 text-sm font-medium text-text-primary">
                  CronJobs（定时任务）
                </div>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-4 py-2.5 font-medium">名称</th>
                        <th className="px-4 py-2.5 font-medium">Cron 计划</th>
                        <th className="px-4 py-2.5 font-medium">状态</th>
                        <th className="px-4 py-2.5 font-medium">上次调度</th>
                        <th className="px-4 py-2.5 text-right font-medium">操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(jobsQuery.data?.cronjobs ?? []).map((item) => (
                        <tr key={item.name} className="border-b border-divider-subtle">
                          <td className="px-4 py-3 font-medium text-text-primary">{item.name}</td>
                          <td className="px-4 py-3 text-text-secondary">{item.schedule}</td>
                          <td className="px-4 py-3">
                            <Badge tone={item.suspend ? 'gray' : 'green'} size="small">
                              {item.suspend ? '已暂停' : '启用中'}
                            </Badge>
                          </td>
                          <td className="px-4 py-3 text-text-tertiary">
                            {item.last_schedule_time ? formatRelative(item.last_schedule_time) : '-'}
                          </td>
                          <td className="px-4 py-3 text-right">
                            {canOperate ? (
                              <Button
                                size="small"
                                variant="secondary"
                                loading={triggerCronJobMutation.isPending}
                                onClick={() => triggerCronJobMutation.mutate(item.name)}
                              >
                                手动触发一次
                              </Button>
                            ) : null}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </Card>

              <Card className="overflow-hidden">
                <div className="border-b border-divider-regular px-4 py-3 text-sm font-medium text-text-primary">
                  Jobs（一次性任务）
                </div>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-4 py-2.5 font-medium">Job 名称</th>
                        <th className="px-4 py-2.5 font-medium">状态</th>
                        <th className="px-4 py-2.5 font-medium">完成进度</th>
                        <th className="px-4 py-2.5 font-medium">镜像</th>
                        <th className="px-4 py-2.5 font-medium">创建时间</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(jobsQuery.data?.jobs ?? []).map((job) => (
                        <tr key={job.name} className="border-b border-divider-subtle">
                          <td className="px-4 py-3 font-medium text-text-primary">{job.name}</td>
                          <td className="px-4 py-3">
                            <Badge
                              tone={job.status === 'Complete' ? 'green' : job.status === 'Failed' ? 'red' : 'blue'}
                              size="small"
                            >
                              {job.status}
                            </Badge>
                          </td>
                          <td className="px-4 py-3 tabular-nums">
                            {job.succeeded} / {job.completions}
                          </td>
                          <td className="max-w-xs truncate px-4 py-3 text-text-secondary">{job.images[0] || '-'}</td>
                          <td className="px-4 py-3 text-text-tertiary">
                            {job.created_at ? formatRelative(job.created_at) : '-'}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </Card>
            </div>
          ) : null}

          {activeTab === 'network' ? (
            <div className="flex flex-col gap-4">
              <Card className="overflow-hidden">
                <div className="border-b border-divider-regular px-4 py-3 text-sm font-medium text-text-primary">
                  Services
                </div>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-4 py-2.5 font-medium">名称</th>
                        <th className="px-4 py-2.5 font-medium">类型</th>
                        <th className="px-4 py-2.5 font-medium">Cluster IP</th>
                        <th className="px-4 py-2.5 font-medium">端口映射</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(networkQuery.data?.services ?? []).map((service) => (
                        <tr key={service.name} className="border-b border-divider-subtle">
                          <td className="px-4 py-3 font-medium text-text-primary">{service.name}</td>
                          <td className="px-4 py-3">
                            <Badge tone="gray" size="small">
                              {service.type}
                            </Badge>
                          </td>
                          <td className="px-4 py-3 tabular-nums text-text-secondary">{service.cluster_ip || '-'}</td>
                          <td className="px-4 py-3 text-text-secondary">{service.ports.join(', ') || '-'}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </Card>
              <Card className="overflow-hidden">
                <div className="border-b border-divider-regular px-4 py-3 text-sm font-medium text-text-primary">
                  Ingresses
                </div>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-4 py-2.5 font-medium">名称</th>
                        <th className="px-4 py-2.5 font-medium">IngressClass</th>
                        <th className="px-4 py-2.5 font-medium">域名路由</th>
                        <th className="px-4 py-2.5 font-medium">TLS</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(networkQuery.data?.ingresses ?? []).map((ingress) => (
                        <tr key={ingress.name} className="border-b border-divider-subtle">
                          <td className="px-4 py-3 font-medium text-text-primary">{ingress.name}</td>
                          <td className="px-4 py-3 text-text-secondary">{ingress.ingress_class || '-'}</td>
                          <td className="px-4 py-3 text-text-secondary">{ingress.hosts.join(', ') || '-'}</td>
                          <td className="px-4 py-3">
                            <Badge tone={ingress.tls ? 'green' : 'gray'} size="small">
                              {ingress.tls ? 'HTTPS' : 'HTTP'}
                            </Badge>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </Card>
            </div>
          ) : null}

          {activeTab === 'configs' ? (
            <div className="flex flex-col gap-4">
              <Card className="overflow-hidden">
                <div className="border-b border-divider-regular px-4 py-3 text-sm font-medium text-text-primary">
                  ConfigMaps
                </div>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-4 py-2.5 font-medium">名称</th>
                        <th className="px-4 py-2.5 font-medium">配置键列表</th>
                        <th className="px-4 py-2.5 font-medium">创建时间</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(configsQuery.data?.configmaps ?? []).map((item) => (
                        <tr key={item.name} className="border-b border-divider-subtle">
                          <td className="px-4 py-3 font-medium text-text-primary">{item.name}</td>
                          <td className="px-4 py-3 text-text-secondary">{item.keys.join(', ') || '-'}</td>
                          <td className="px-4 py-3 text-text-tertiary">
                            {item.created_at ? formatRelative(item.created_at) : '-'}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </Card>
              <Card className="overflow-hidden">
                <div className="flex items-center justify-between border-b border-divider-regular px-4 py-3">
                  <span className="text-sm font-medium text-text-primary">Secrets（默认脱敏展示）</span>
                  {canApply ? (
                    <Switch
                      size="sm"
                      checked={revealSecrets}
                      onChange={setRevealSecrets}
                      label="明文查看（记录审计）"
                    />
                  ) : null}
                </div>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-4 py-2.5 font-medium">名称</th>
                        <th className="px-4 py-2.5 font-medium">类型</th>
                        <th className="px-4 py-2.5 font-medium">键名</th>
                      </tr>
                    </thead>
                    <tbody>
                      {(configsQuery.data?.secrets ?? []).map((secret) => (
                        <tr key={secret.name} className="border-b border-divider-subtle">
                          <td className="px-4 py-3 font-medium text-text-primary">{secret.name}</td>
                          <td className="px-4 py-3 text-text-secondary">{secret.type}</td>
                          <td className="px-4 py-3 text-text-secondary">
                            {revealSecrets
                              ? Object.entries(secret.data)
                                  .map(([key, value]) => `${key}=${value.slice(0, 32)}`)
                                  .join(' | ')
                              : secret.keys.join(', ')}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </Card>
            </div>
          ) : null}

          {activeTab === 'nodes' ? (
            <Card className="overflow-hidden">
              <div className="overflow-x-auto">
                <table className="w-full border-collapse text-left text-xs">
                  <thead>
                    <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                      <th className="px-4 py-2.5 font-medium">节点名称</th>
                      <th className="px-4 py-2.5 font-medium">状态</th>
                      <th className="px-4 py-2.5 font-medium">角色</th>
                      <th className="px-4 py-2.5 font-medium">内网 IP</th>
                      <th className="px-4 py-2.5 font-medium">Kubelet 版本</th>
                      <th className="px-4 py-2.5 font-medium">CPU / 内存总量</th>
                      <th className="px-4 py-2.5 text-right font-medium">操作</th>
                    </tr>
                  </thead>
                  <tbody>
                    {(nodesQuery.data ?? []).map((node) => (
                      <tr key={node.name} className="border-b border-divider-subtle">
                        <td className="px-4 py-3 font-medium text-text-primary">{node.name}</td>
                        <td className="px-4 py-3">
                          <div className="flex items-center gap-1.5">
                            <Badge tone={node.ready ? 'green' : 'red'} size="small">
                              {node.ready ? 'Ready' : 'NotReady'}
                            </Badge>
                            {node.unschedulable ? (
                              <Badge tone="orange" size="small">
                                SchedulingDisabled
                              </Badge>
                            ) : null}
                          </div>
                        </td>
                        <td className="px-4 py-3 text-text-secondary">{node.roles.join(', ')}</td>
                        <td className="px-4 py-3 tabular-nums text-text-secondary">{node.internal_ip || '-'}</td>
                        <td className="px-4 py-3 text-text-secondary">{node.kubelet_version}</td>
                        <td className="px-4 py-3 tabular-nums text-text-secondary">
                          {node.cpu_capacity} Core / {node.memory_capacity}
                        </td>
                        <td className="px-4 py-3 text-right">
                          {canManage ? (
                            <Button
                              size="small"
                              variant="secondary"
                              onClick={async () => {
                                try {
                                  await k8sApi.cordonNode(selectedClusterId!, node.name, !node.unschedulable)
                                  toast.success(
                                    node.unschedulable ? `已恢复节点 ${node.name} 调度。` : `已禁止节点 ${node.name} 调度。`,
                                  )
                                  refreshActiveQueries()
                                } catch (error) {
                                  toast.error(errorMessage(error, '更新节点调度状态失败。'))
                                }
                              }}
                            >
                              {node.unschedulable ? '恢复调度' : '禁止调度'}
                            </Button>
                          ) : null}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </Card>
          ) : null}

          {activeTab === 'events' ? (
            <Card className="overflow-hidden">
              <div className="overflow-x-auto">
                <table className="w-full border-collapse text-left text-xs">
                  <thead>
                    <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                      <th className="px-4 py-2.5 font-medium">级别</th>
                      <th className="px-4 py-2.5 font-medium">原因</th>
                      <th className="px-4 py-2.5 font-medium">关联对象</th>
                      <th className="px-4 py-2.5 font-medium">消息详情</th>
                      <th className="px-4 py-2.5 font-medium">次数</th>
                      <th className="px-4 py-2.5 font-medium">最近发生</th>
                    </tr>
                  </thead>
                  <tbody>
                    {(eventsQuery.data ?? []).map((event) => (
                      <tr key={event.name} className="border-b border-divider-subtle">
                        <td className="px-4 py-3">
                          <Badge tone={event.type === 'Warning' ? 'orange' : 'gray'} size="small">
                            {event.type}
                          </Badge>
                        </td>
                        <td className="px-4 py-3 font-medium text-text-primary">{event.reason}</td>
                        <td className="px-4 py-3 text-text-secondary">
                          {event.involved_kind}/{event.involved_name}
                        </td>
                        <td className="max-w-lg px-4 py-3 text-text-secondary">{event.message}</td>
                        <td className="px-4 py-3 tabular-nums">{event.count}</td>
                        <td className="px-4 py-3 tabular-nums text-text-tertiary">
                          {event.last_timestamp ? formatRelative(event.last_timestamp) : '-'}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </Card>
          ) : null}

          {activeTab === 'audit' ? (
            <Card className="overflow-hidden">
              <div className="overflow-x-auto">
                <table className="w-full border-collapse text-left text-xs">
                  <thead>
                    <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                      <th className="px-4 py-2.5 font-medium">时间</th>
                      <th className="px-4 py-2.5 font-medium">操作人</th>
                      <th className="px-4 py-2.5 font-medium">来源</th>
                      <th className="px-4 py-2.5 font-medium">动作</th>
                      <th className="px-4 py-2.5 font-medium">目标资源</th>
                      <th className="px-4 py-2.5 font-medium">变更摘要</th>
                    </tr>
                  </thead>
                  <tbody>
                    {(auditQuery.data ?? []).map((log) => (
                      <tr key={log.id} className="border-b border-divider-subtle">
                        <td className="px-4 py-3 tabular-nums text-text-tertiary">
                          {formatRelative(log.created_at)}
                        </td>
                        <td className="px-4 py-3 text-text-primary">{log.operator_name}</td>
                        <td className="px-4 py-3">
                          <Badge tone="gray" size="small">
                            {log.source}
                            {log.task_id ? ` #${log.task_id}` : ''}
                          </Badge>
                        </td>
                        <td className="px-4 py-3 font-medium text-text-primary">{log.action}</td>
                        <td className="px-4 py-3 text-text-secondary">
                          {log.namespace ? `${log.namespace} / ` : ''}
                          {log.resource_kind} {log.resource_name}
                        </td>
                        <td className="max-w-md px-4 py-3 text-text-secondary">{log.summary}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </Card>
          ) : null}
        </div>
      </PageBody>

      {selectedClusterId && selectedNamespace ? (
        <ApplyYamlDialog
          open={applyOpen}
          onOpenChange={setApplyOpen}
          clusterId={selectedClusterId}
          namespace={selectedNamespace}
          projectId={currentProjectId}
          onApplied={refreshActiveQueries}
        />
      ) : null}

      <Dialog
        open={Boolean(scaleTarget)}
        onOpenChange={(open) => {
          if (!open) {
            setScaleTarget(null)
          }
        }}
        title={`扩缩容 · ${scaleTarget?.name ?? ''}`}
        footer={
          <div className="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => setScaleTarget(null)}>
              取消
            </Button>
            <Button
              loading={scaleMutation.isPending}
              disabled={
                Number(scaleReplicas) === 0 &&
                requireProdConfirm &&
                scaleConfirmName.trim() !== (scaleTarget?.name ?? '')
              }
              onClick={() => scaleMutation.mutate()}
            >
              确认调整
            </Button>
          </div>
        }
      >
        <div className="flex flex-col gap-3">
          <Field label="目标副本数" required>
            <Input
              type="number"
              min={0}
              value={scaleReplicas}
              onChange={(event) => setScaleReplicas(event.target.value)}
            />
          </Field>
          {Number(scaleReplicas) === 0 && requireProdConfirm && scaleTarget ? (
            <Field label={`生产环境缩容至 0 确认：请输入 ${scaleTarget.name}`} required>
              <Input
                value={scaleConfirmName}
                onChange={(event) => setScaleConfirmName(event.target.value)}
                placeholder={scaleTarget.name}
              />
            </Field>
          ) : null}
        </div>
      </Dialog>

      <Dialog
        open={Boolean(imageTarget)}
        onOpenChange={(open) => {
          if (!open) {
            setImageTarget(null)
          }
        }}
        title={`更新容器镜像 · ${imageTarget?.name ?? ''}`}
        footer={
          <div className="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => setImageTarget(null)}>
              取消
            </Button>
            <Button loading={setImageMutation.isPending} onClick={() => setImageMutation.mutate()}>
              确认更新
            </Button>
          </div>
        }
      >
        <div className="flex flex-col gap-3">
          {(imageTarget?.containers ?? []).map((container) => (
            <Field key={container.name} label={`容器 ${container.name} 镜像`} required>
              <Input
                value={imageEdits[container.name] ?? ''}
                onChange={(event) =>
                  setImageEdits((current) => ({ ...current, [container.name]: event.target.value }))
                }
              />
            </Field>
          ))}
        </div>
      </Dialog>

      <ProdConfirmDialog
        open={Boolean(deletePodName)}
        onOpenChange={(open) => {
          if (!open) {
            setDeletePodName(null)
          }
        }}
        title="删除 / 重建 Pod"
        description={`将删除命名空间 ${selectedNamespace} 中的 Pod ${deletePodName ?? ''}。`}
        resourceName={deletePodName ?? ''}
        requireExactMatch={requireProdConfirm}
        loading={deletePodMutation.isPending}
        onConfirm={(confirmName) => deletePodMutation.mutate(confirmName)}
      />
    </div>
  )
}
