import { useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useSearchParams } from 'react-router'
import {
  Badge,
  Button,
  SearchInput,
  Select,
  errorMessage,
  toast,
  usePermission,
} from '@tasknexus/plugin-sdk'
import {
  LensObjectInspector,
  type InspectedResource,
} from '@/features/console/components/lens-object-inspector'
import {
  LensResourceTree,
  MobileLensResourceNav,
  type LensResourceView,
} from '@/features/console/components/lens-resource-tree'
import { ProdConfirmDialog } from '@/features/console/components/prod-confirm-dialog'
import {
  ScaleWorkloadDialog,
  SetImageWorkloadDialog,
} from '@/features/console/components/workload-action-dialogs'
import { useK8sConsoleContext } from '@/features/console/k8s-console-layout'
import { useK8sDockStore } from '@/features/console/k8s-dock-store'
import { OverviewView } from '@/features/console/views/overview-view'
import {
  AuditTableView,
  ConfigMapsTableView,
  CronJobsTableView,
  EventsTableView,
  IngressesTableView,
  JobsTableView,
  NodesTableView,
  PodsTableView,
  SecretsTableView,
  ServicesTableView,
  WorkloadsTableView,
} from '@/features/console/views/resource-tables'
import {
  k8sApi,
  k8sKeys,
  type K8sNodeItem,
  type K8sWorkload,
  type K8sWorkloadKind,
} from '@/service/k8s-api'

const VIEW_TITLES: Record<LensResourceView, string> = {
  overview: 'Cluster Overview',
  nodes: 'Nodes',
  pods: 'Pods',
  deployments: 'Deployments',
  statefulsets: 'StatefulSets',
  daemonsets: 'DaemonSets',
  jobs: 'Jobs',
  cronjobs: 'CronJobs',
  configmaps: 'ConfigMaps',
  secrets: 'Secrets',
  services: 'Services',
  ingresses: 'Ingresses',
  events: 'Events',
  audit: 'Audit Logs',
}

function parseInitialView(searchParams: URLSearchParams): LensResourceView {
  const direct = searchParams.get('view')
  if (direct && direct in VIEW_TITLES) {
    return direct as LensResourceView
  }
  const legacyTab = searchParams.get('tab')
  if (legacyTab === 'workloads') return 'deployments'
  if (legacyTab === 'pods') return 'pods'
  if (legacyTab === 'jobs') return 'jobs'
  if (legacyTab === 'network') return 'services'
  if (legacyTab === 'configs') return 'configmaps'
  if (legacyTab === 'nodes') return 'nodes'
  if (legacyTab === 'events') return 'events'
  if (legacyTab === 'audit') return 'audit'
  return 'overview'
}

function workloadKindForView(view: LensResourceView): K8sWorkloadKind | null {
  if (view === 'deployments') return 'Deployment'
  if (view === 'statefulsets') return 'StatefulSet'
  if (view === 'daemonsets') return 'DaemonSet'
  return null
}

export default function K8sConsolePage() {
  const queryClient = useQueryClient()
  const [searchParams, setSearchParams] = useSearchParams()
  const {
    clusters,
    activeCluster,
    selectedClusterId,
    selectedNamespace,
    namespaces,
    projectId,
    selectCluster,
    selectNamespace,
  } = useK8sConsoleContext()

  const canOperate = usePermission('k8s.operate', projectId)
  const canApply = usePermission('k8s.apply', projectId)
  const canDelete = usePermission('k8s.delete', projectId)
  const canExec = usePermission('k8s.exec', projectId)
  const canManage = usePermission('k8s.manage')
  const openYamlTab = useK8sDockStore((state) => state.openYamlTab)

  const [activeView, setActiveView] = useState<LensResourceView>(() => parseInitialView(searchParams))
  const [treeCollapsed, setTreeCollapsed] = useState(false)
  const [searchText, setSearchText] = useState('')
  const [revealSecrets, setRevealSecrets] = useState(false)
  const [inspected, setInspected] = useState<InspectedResource | null>(null)

  const [scaleTarget, setScaleTarget] = useState<K8sWorkload | null>(null)
  const [imageTarget, setImageTarget] = useState<K8sWorkload | null>(null)
  const [deleteWorkloadTarget, setDeleteWorkloadTarget] = useState<K8sWorkload | null>(null)
  const [deletePodName, setDeletePodName] = useState<string | null>(null)

  useEffect(() => {
    setInspected(null)
    setSearchText('')
  }, [selectedClusterId, selectedNamespace, activeView])

  const handleSelectView = (view: LensResourceView) => {
    setActiveView(view)
    const nextParams = new URLSearchParams(searchParams)
    nextParams.set('clusterId', String(selectedClusterId))
    nextParams.set('namespace', selectedNamespace)
    nextParams.set('view', view)
    nextParams.delete('tab')
    setSearchParams(nextParams, { replace: true })
  }

  const workloadKind = workloadKindForView(activeView)

  const overviewQuery = useQuery({
    queryKey: k8sKeys.overview(selectedClusterId, selectedNamespace, projectId),
    queryFn: () => k8sApi.getOverview(selectedClusterId, selectedNamespace, projectId),
  })

  const nodesQuery = useQuery({
    queryKey: k8sKeys.nodes(selectedClusterId),
    queryFn: () => k8sApi.listNodes(selectedClusterId),
    enabled: activeView === 'overview' || activeView === 'nodes',
  })

  const workloadsQuery = useQuery({
    queryKey: k8sKeys.workloads(
      selectedClusterId,
      selectedNamespace,
      workloadKind ?? 'Deployment',
      projectId,
    ),
    queryFn: () =>
      k8sApi.listWorkloads(selectedClusterId, selectedNamespace, workloadKind!, projectId),
    enabled: workloadKind !== null,
  })

  const podsQuery = useQuery({
    queryKey: k8sKeys.pods(selectedClusterId, selectedNamespace, projectId),
    queryFn: () => k8sApi.listPods(selectedClusterId, selectedNamespace, projectId),
    enabled: activeView === 'pods',
  })

  const jobsQuery = useQuery({
    queryKey: k8sKeys.jobs(selectedClusterId, selectedNamespace, projectId),
    queryFn: () => k8sApi.listJobs(selectedClusterId, selectedNamespace, projectId),
    enabled: activeView === 'jobs' || activeView === 'cronjobs',
  })

  const networkQuery = useQuery({
    queryKey: k8sKeys.network(selectedClusterId, selectedNamespace, projectId),
    queryFn: () => k8sApi.listNetwork(selectedClusterId, selectedNamespace, projectId),
    enabled: activeView === 'services' || activeView === 'ingresses',
  })

  const configsQuery = useQuery({
    queryKey: k8sKeys.configs(selectedClusterId, selectedNamespace, revealSecrets, projectId),
    queryFn: () => k8sApi.listConfigs(selectedClusterId, selectedNamespace, revealSecrets, projectId),
    enabled: activeView === 'configmaps' || activeView === 'secrets',
  })

  const eventsQuery = useQuery({
    queryKey: k8sKeys.events(selectedClusterId, selectedNamespace, projectId),
    queryFn: () => k8sApi.listEvents(selectedClusterId, selectedNamespace, projectId),
    enabled: activeView === 'overview' || activeView === 'events',
  })

  const auditQuery = useQuery({
    queryKey: k8sKeys.auditLogs(selectedClusterId, selectedNamespace, projectId),
    queryFn: () => k8sApi.listAuditLogs(selectedClusterId, selectedNamespace, projectId),
    enabled: activeView === 'audit',
  })

  const refreshAll = () => {
    void queryClient.invalidateQueries({ queryKey: k8sKeys.all })
  }

  const restartMutation = useMutation({
    mutationFn: (workload: K8sWorkload) =>
      k8sApi.restartWorkload(selectedClusterId, selectedNamespace, workload.kind, workload.name, projectId),
    onSuccess: (_, workload) => {
      toast.success(`已触发 ${workload.kind}/${workload.name} 滚动重启。`)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '滚动重启失败。')),
  })

  const deleteWorkloadMutation = useMutation({
    mutationFn: (confirmName: string) =>
      k8sApi.deleteWorkload(
        selectedClusterId,
        selectedNamespace,
        deleteWorkloadTarget!.kind,
        deleteWorkloadTarget!.name,
        confirmName,
        projectId,
      ),
    onSuccess: () => {
      toast.success(`已删除工作负载 ${deleteWorkloadTarget!.name}。`)
      setDeleteWorkloadTarget(null)
      setInspected(null)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '删除工作负载失败。')),
  })

  const deletePodMutation = useMutation({
    mutationFn: (confirmName: string) =>
      k8sApi.deletePod(selectedClusterId, selectedNamespace, deletePodName!, confirmName, projectId),
    onSuccess: () => {
      toast.success(`已删除 Pod ${deletePodName}，控制器将自动重建。`)
      setDeletePodName(null)
      setInspected(null)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '删除 Pod 失败。')),
  })

  const triggerCronJobMutation = useMutation({
    mutationFn: (cronJobName: string) =>
      k8sApi.triggerCronJob(selectedClusterId, selectedNamespace, cronJobName, projectId),
    onSuccess: (data) => {
      toast.success(`已手动创建 Job：${data.job_name}`)
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '触发 CronJob 失败。')),
  })

  const cordonNodeMutation = useMutation({
    mutationFn: (node: K8sNodeItem) =>
      k8sApi.cordonNode(selectedClusterId, node.name, !node.unschedulable),
    onSuccess: (_, node) => {
      toast.success(
        node.unschedulable ? `已恢复节点 ${node.name} 调度。` : `已禁止节点 ${node.name} 调度。`,
      )
      refreshAll()
    },
    onError: (error) => toast.error(errorMessage(error, '更新节点调度状态失败。')),
  })

  const overview = overviewQuery.data
  const requireProdConfirm =
    activeCluster.environment === 'prod' && activeCluster.require_prod_confirm

  let activeItemCount: number | null = null
  if (workloadKind) activeItemCount = (workloadsQuery.data ?? []).length
  else if (activeView === 'pods') activeItemCount = (podsQuery.data ?? []).length
  else if (activeView === 'jobs') activeItemCount = (jobsQuery.data?.jobs ?? []).length
  else if (activeView === 'cronjobs') activeItemCount = (jobsQuery.data?.cronjobs ?? []).length
  else if (activeView === 'services') activeItemCount = (networkQuery.data?.services ?? []).length
  else if (activeView === 'ingresses') activeItemCount = (networkQuery.data?.ingresses ?? []).length
  else if (activeView === 'configmaps') activeItemCount = (configsQuery.data?.configmaps ?? []).length
  else if (activeView === 'secrets') activeItemCount = (configsQuery.data?.secrets ?? []).length
  else if (activeView === 'nodes') activeItemCount = (nodesQuery.data ?? []).length
  else if (activeView === 'events') activeItemCount = (eventsQuery.data ?? []).length
  else if (activeView === 'audit') activeItemCount = (auditQuery.data ?? []).length

  return (
    <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
      <LensResourceTree
        cluster={activeCluster}
        activeView={activeView}
        collapsed={treeCollapsed}
        onToggleCollapse={() => setTreeCollapsed((value) => !value)}
        onSelectView={handleSelectView}
        counts={{
          pods: overview?.pod_total,
          abnormalPods: overview?.abnormal_pods.length,
          deployments: overview?.deployment_total,
          statefulsets: overview?.statefulset_total,
          daemonsets: overview?.daemonset_total,
          nodes: activeCluster.last_node_count || nodesQuery.data?.length,
          warningEvents: overview?.warning_event_count,
          auditCount: overview?.recent_change_count,
        }}
      />

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background-default">
        <MobileLensResourceNav activeView={activeView} onSelectView={handleSelectView} />

        <header className="flex h-12 shrink-0 flex-wrap items-center justify-between gap-2 border-b border-divider-regular bg-components-panel-bg px-4">
          <div className="flex min-w-0 items-center gap-2.5">
            <h1 className="truncate text-text-primary title-lg-bold">{VIEW_TITLES[activeView]}</h1>
            {activeItemCount !== null ? (
              <span className="tabular-nums text-text-tertiary system-xs-regular">
                {activeItemCount} items
              </span>
            ) : null}
            {activeView === 'overview' && (overview?.abnormal_pods.length ?? 0) > 0 ? (
              <Badge tone="red" size="small" className="tabular-nums">
                {overview!.abnormal_pods.length} 异常 Pods
              </Badge>
            ) : null}
          </div>

          <div className="flex items-center gap-2">
            <div className="w-40 pc:hidden">
              <Select
                size="small"
                value={selectedClusterId}
                onChange={(value) => selectCluster(Number(value))}
                options={clusters.map((cluster) => ({ value: cluster.id, label: cluster.name }))}
              />
            </div>

            {activeView !== 'nodes' ? (
              <div className="w-40">
                <Select
                  size="small"
                  value={selectedNamespace}
                  onChange={(value) => selectNamespace(String(value))}
                  options={namespaces.map((item) => ({ value: item, label: `ns: ${item}` }))}
                  placeholder="选择命名空间"
                />
              </div>
            ) : null}

            {activeView !== 'overview' ? (
              <div className="hidden w-48 sm:block">
                <SearchInput
                  value={searchText}
                  onChange={setSearchText}
                  placeholder={`搜索 ${VIEW_TITLES[activeView]}...`}
                />
              </div>
            ) : null}

            <Button size="small" variant="secondary" onClick={refreshAll}>
              <span className="icon-[ri--refresh-line] size-3.5" />
              刷新
            </Button>

            {canApply ? (
              <Button
                size="small"
                variant="primary"
                onClick={() => openYamlTab({ clusterId: selectedClusterId, namespace: selectedNamespace })}
              >
                <span className="icon-[ri--add-line] size-3.5" />
                应用 YAML
              </Button>
            ) : null}
          </div>
        </header>

        <div className="flex min-h-0 flex-1 overflow-hidden">
          <div className="min-h-0 min-w-0 flex-1 overflow-y-auto bg-background-body">
            {activeView === 'overview' ? (
              <OverviewView
                clusterId={selectedClusterId}
                namespace={selectedNamespace}
                overview={overview}
                nodes={nodesQuery.data ?? []}
                events={eventsQuery.data ?? []}
                loading={overviewQuery.isLoading}
                canExec={canExec}
                onNavigateView={handleSelectView}
                onInspectPod={(pod) => setInspected({ type: 'pod', item: pod })}
              />
            ) : null}

            {workloadKind ? (
              <WorkloadsTableView
                clusterId={selectedClusterId}
                namespace={selectedNamespace}
                workloads={workloadsQuery.data ?? []}
                loading={workloadsQuery.isLoading}
                selectedName={inspected?.type === 'workload' ? inspected.item.name : undefined}
                searchText={searchText}
                canOperate={canOperate}
                canDelete={canDelete}
                onSelect={(workload) => setInspected({ type: 'workload', item: workload })}
                onScale={setScaleTarget}
                onSetImage={setImageTarget}
                onRestart={(workload) => restartMutation.mutate(workload)}
                onDelete={setDeleteWorkloadTarget}
              />
            ) : null}

            {activeView === 'pods' ? (
              <PodsTableView
                clusterId={selectedClusterId}
                namespace={selectedNamespace}
                pods={podsQuery.data ?? []}
                loading={podsQuery.isLoading}
                selectedName={inspected?.type === 'pod' ? inspected.item.name : undefined}
                searchText={searchText}
                canExec={canExec}
                canDelete={canDelete}
                onSelect={(pod) => setInspected({ type: 'pod', item: pod })}
                onDeletePod={setDeletePodName}
              />
            ) : null}

            {activeView === 'jobs' ? (
              <JobsTableView
                jobs={jobsQuery.data?.jobs ?? []}
                loading={jobsQuery.isLoading}
                selectedName={inspected?.type === 'job' ? inspected.item.name : undefined}
                searchText={searchText}
                onSelect={(job) => setInspected({ type: 'job', item: job })}
              />
            ) : null}

            {activeView === 'cronjobs' ? (
              <CronJobsTableView
                cronJobs={jobsQuery.data?.cronjobs ?? []}
                loading={jobsQuery.isLoading}
                selectedName={inspected?.type === 'cronjob' ? inspected.item.name : undefined}
                searchText={searchText}
                canOperate={canOperate}
                triggerPending={triggerCronJobMutation.isPending}
                onSelect={(cronJob) => setInspected({ type: 'cronjob', item: cronJob })}
                onTrigger={(name) => triggerCronJobMutation.mutate(name)}
              />
            ) : null}

            {activeView === 'services' ? (
              <ServicesTableView
                services={networkQuery.data?.services ?? []}
                loading={networkQuery.isLoading}
                selectedName={inspected?.type === 'service' ? inspected.item.name : undefined}
                searchText={searchText}
                onSelect={(service) => setInspected({ type: 'service', item: service })}
              />
            ) : null}

            {activeView === 'ingresses' ? (
              <IngressesTableView
                ingresses={networkQuery.data?.ingresses ?? []}
                loading={networkQuery.isLoading}
                selectedName={inspected?.type === 'ingress' ? inspected.item.name : undefined}
                searchText={searchText}
                onSelect={(ingress) => setInspected({ type: 'ingress', item: ingress })}
              />
            ) : null}

            {activeView === 'configmaps' ? (
              <ConfigMapsTableView
                configMaps={configsQuery.data?.configmaps ?? []}
                loading={configsQuery.isLoading}
                selectedName={inspected?.type === 'configmap' ? inspected.item.name : undefined}
                searchText={searchText}
                onSelect={(configMap) => setInspected({ type: 'configmap', item: configMap })}
              />
            ) : null}

            {activeView === 'secrets' ? (
              <SecretsTableView
                secrets={configsQuery.data?.secrets ?? []}
                loading={configsQuery.isLoading}
                selectedName={inspected?.type === 'secret' ? inspected.item.name : undefined}
                searchText={searchText}
                canApply={canApply}
                revealSecrets={revealSecrets}
                onToggleReveal={setRevealSecrets}
                onSelect={(secret) => setInspected({ type: 'secret', item: secret })}
              />
            ) : null}

            {activeView === 'nodes' ? (
              <NodesTableView
                nodes={nodesQuery.data ?? []}
                loading={nodesQuery.isLoading}
                selectedName={inspected?.type === 'node' ? inspected.item.name : undefined}
                searchText={searchText}
                canManage={canManage}
                onSelect={(node) => setInspected({ type: 'node', item: node })}
                onToggleCordon={(node) => cordonNodeMutation.mutate(node)}
              />
            ) : null}

            {activeView === 'events' ? (
              <EventsTableView
                events={eventsQuery.data ?? []}
                loading={eventsQuery.isLoading}
                searchText={searchText}
              />
            ) : null}

            {activeView === 'audit' ? (
              <AuditTableView
                clusterId={selectedClusterId}
                auditLogs={auditQuery.data ?? []}
                loading={auditQuery.isLoading}
                selectedId={inspected?.type === 'audit' ? inspected.item.id : undefined}
                searchText={searchText}
                onSelect={(audit) => setInspected({ type: 'audit', item: audit })}
              />
            ) : null}
          </div>

          <LensObjectInspector
            resource={inspected}
            clusterId={selectedClusterId}
            namespace={selectedNamespace}
            projectId={projectId}
            canOperate={canOperate}
            canApply={canApply}
            canDelete={canDelete}
            canExec={canExec}
            canManage={canManage}
            onClose={() => setInspected(null)}
            onScaleWorkload={setScaleTarget}
            onSetImageWorkload={setImageTarget}
            onRestartWorkload={(workload) => restartMutation.mutate(workload)}
            onDeleteWorkload={setDeleteWorkloadTarget}
            onDeletePod={setDeletePodName}
            onTriggerCronJob={(name) => triggerCronJobMutation.mutate(name)}
            onToggleNodeCordon={(node) => cordonNodeMutation.mutate(node)}
          />
        </div>
      </div>

      <ScaleWorkloadDialog
        open={Boolean(scaleTarget)}
        onOpenChange={(open) => {
          if (!open) setScaleTarget(null)
        }}
        clusterId={selectedClusterId}
        namespace={selectedNamespace}
        workload={scaleTarget}
        requireProdConfirm={requireProdConfirm}
        projectId={projectId}
        onScaled={refreshAll}
      />

      <SetImageWorkloadDialog
        open={Boolean(imageTarget)}
        onOpenChange={(open) => {
          if (!open) setImageTarget(null)
        }}
        clusterId={selectedClusterId}
        namespace={selectedNamespace}
        workload={imageTarget}
        projectId={projectId}
        onUpdated={refreshAll}
      />

      <ProdConfirmDialog
        open={Boolean(deleteWorkloadTarget)}
        onOpenChange={(open) => {
          if (!open) setDeleteWorkloadTarget(null)
        }}
        title={`删除 ${deleteWorkloadTarget?.kind ?? ''}/${deleteWorkloadTarget?.name ?? ''}`}
        description="删除操作不可撤销，请确认目标工作负载。"
        resourceName={deleteWorkloadTarget?.name ?? ''}
        requireExactMatch={requireProdConfirm}
        loading={deleteWorkloadMutation.isPending}
        onConfirm={(confirmName) => deleteWorkloadMutation.mutate(confirmName)}
      />

      <ProdConfirmDialog
        open={Boolean(deletePodName)}
        onOpenChange={(open) => {
          if (!open) setDeletePodName(null)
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
