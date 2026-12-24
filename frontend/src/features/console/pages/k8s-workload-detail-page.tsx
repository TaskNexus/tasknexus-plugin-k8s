import { useEffect, useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useNavigate, useParams } from 'react-router'
import {
  Badge,
  Button,
  DataTable,
  EmptyState,
  Loading,
  Panel,
  StatusDot,
  cn,
  errorMessage,
  formatRelative,
  toast,
  usePermission,
  type Column,
} from '@tasknexus/plugin-sdk'
import {
  CopyableChip,
  EnvironmentBadge,
  ReplicaProgressBar,
  WorkloadHealthBadge,
} from '@/features/console/components/k8s-primitives'
import { ProdConfirmDialog } from '@/features/console/components/prod-confirm-dialog'
import {
  ScaleWorkloadDialog,
  SetImageWorkloadDialog,
} from '@/features/console/components/workload-action-dialogs'
import { useK8sConsoleContext } from '@/features/console/k8s-console-layout'
import { useK8sDockStore } from '@/features/console/k8s-dock-store'
import {
  k8sApi,
  k8sKeys,
  type K8sEventItem,
  type K8sPod,
  type K8sRevisionItem,
} from '@/service/k8s-api'

function backViewForKind(kind: string): string {
  if (kind === 'StatefulSet') return 'statefulsets'
  if (kind === 'DaemonSet') return 'daemonsets'
  return 'deployments'
}

export default function K8sWorkloadDetailPage() {
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const { activeCluster, projectId } = useK8sConsoleContext()
  const params = useParams<{
    clusterId: string
    namespace: string
    kind: string
    name: string
  }>()

  const clusterId = Number(params.clusterId)
  const namespace = decodeURIComponent(params.namespace ?? '')
  const kind = decodeURIComponent(params.kind ?? 'Deployment')
  const name = decodeURIComponent(params.name ?? '')

  const canOperate = usePermission('k8s.operate', projectId)
  const canApply = usePermission('k8s.apply', projectId)
  const canDelete = usePermission('k8s.delete', projectId)
  const canExec = usePermission('k8s.exec', projectId)

  const openLogsTab = useK8sDockStore((state) => state.openLogsTab)
  const openExecTab = useK8sDockStore((state) => state.openExecTab)
  const openYamlTab = useK8sDockStore((state) => state.openYamlTab)

  const [scaleOpen, setScaleOpen] = useState(false)
  const [setImageOpen, setSetImageOpen] = useState(false)
  const [rollbackRevision, setRollbackRevision] = useState<number | null>(null)
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false)
  const autoOpenedDockKeyRef = useRef('')

  const requireProdConfirm =
    activeCluster.environment === 'prod' && activeCluster.require_prod_confirm

  const detailQuery = useQuery({
    queryKey: k8sKeys.workloadDetail(clusterId, namespace, kind, name, projectId),
    queryFn: () => k8sApi.getWorkloadDetail(clusterId, namespace, kind, name, projectId),
    enabled: Boolean(clusterId && namespace && name),
  })

  const diagnoseQuery = useQuery({
    queryKey: k8sKeys.diagnose(clusterId, namespace, kind, name),
    queryFn: () => k8sApi.diagnoseWorkload(clusterId, namespace, kind, name, projectId),
    enabled: Boolean(clusterId && namespace && name),
  })

  const pods = detailQuery.data?.pods ?? []
  const workloadKey = `${clusterId}:${namespace}:${kind}:${name}`

  useEffect(() => {
    if (pods.length === 0 || autoOpenedDockKeyRef.current === workloadKey) {
      return
    }
    autoOpenedDockKeyRef.current = workloadKey
    const targetPod = pods.find((item) => !item.healthy) ?? pods[0]
    openLogsTab({
      clusterId,
      namespace,
      podName: targetPod.name,
      containers: targetPod.containers.map((item) => item.name),
      initialPrevious: !targetPod.healthy && targetPod.restarts > 0,
    })
  }, [pods, workloadKey, clusterId, namespace, openLogsTab])

  const refreshDetail = () => {
    void queryClient.invalidateQueries({
      queryKey: k8sKeys.workloadDetail(clusterId, namespace, kind, name, projectId),
    })
    void queryClient.invalidateQueries({
      queryKey: k8sKeys.diagnose(clusterId, namespace, kind, name),
    })
  }

  const restartMutation = useMutation({
    mutationFn: () => k8sApi.restartWorkload(clusterId, namespace, kind, name, projectId),
    onSuccess: () => {
      toast.success(`已触发 ${kind}/${name} 滚动重启。`)
      refreshDetail()
    },
    onError: (error) => toast.error(errorMessage(error, '滚动重启失败。')),
  })

  const rollbackMutation = useMutation({
    mutationFn: (confirmName: string) =>
      k8sApi.rollbackWorkload(
        clusterId,
        namespace,
        kind,
        name,
        rollbackRevision ?? undefined,
        confirmName,
        projectId,
      ),
    onSuccess: (result) => {
      toast.success(`已回滚至 Revision #${result.rolled_back_to_revision}。`)
      setRollbackRevision(null)
      refreshDetail()
    },
    onError: (error) => toast.error(errorMessage(error, '回滚失败。')),
  })

  const deleteMutation = useMutation({
    mutationFn: (confirmName: string) =>
      k8sApi.deleteWorkload(clusterId, namespace, kind, name, confirmName, projectId),
    onSuccess: () => {
      toast.success(`已删除工作负载 ${kind}/${name}。`)
      navigate(
        `/k8s?clusterId=${clusterId}&namespace=${encodeURIComponent(namespace)}&view=${backViewForKind(kind)}`,
      )
    },
    onError: (error) => toast.error(errorMessage(error, '删除工作负载失败。')),
  })

  if (detailQuery.isLoading) {
    return (
      <div className="flex flex-1 items-center justify-center p-8">
        <Loading label="正在加载工作负载详情与排障数据..." />
      </div>
    )
  }

  const detail = detailQuery.data
  if (!detail) {
    return (
      <div className="flex flex-1 items-center justify-center p-8">
        <EmptyState
          icon="icon-[ri--error-warning-line]"
          title="未能加载工作负载详情"
          description={detailQuery.error ? errorMessage(detailQuery.error) : '请确认目标资源是否存在。'}
          action={<Button onClick={() => navigate('/k8s')}>返回控制台</Button>}
        />
      </div>
    )
  }

  const workload = detail.workload
  const diagnosis = diagnoseQuery.data

  const podColumns: Column<K8sPod>[] = [
    {
      key: 'name',
      title: 'Pod / IP',
      render: (pod) => (
        <div className="flex flex-col gap-0.5">
          <span className="text-text-primary system-xs-semibold">{pod.name}</span>
          <span className="tabular-nums text-text-tertiary system-2xs-regular">
            {pod.pod_ip || '-'}
          </span>
        </div>
      ),
    },
    {
      key: 'status',
      title: '状态',
      render: (pod) => (
        <Badge tone={pod.healthy ? 'green' : 'red'} size="small">
          <StatusDot tone={pod.healthy ? 'success' : 'error'} />
          <span className="ml-1">
            {pod.status} ({pod.ready})
          </span>
        </Badge>
      ),
    },
    {
      key: 'restarts',
      title: '重启',
      width: 64,
      render: (pod) => (
        <span className={cn('tabular-nums', pod.restarts > 0 && 'text-text-destructive system-xs-semibold')}>
          {pod.restarts}
        </span>
      ),
    },
    {
      key: 'resources',
      title: 'CPU / 内存 (Req / Lim)',
      render: (pod) => {
        const container = pod.containers[0]
        if (!container) return '-'
        const isOom = pod.last_termination?.reason === 'OOMKilled'
        return (
          <div className="tabular-nums system-2xs-regular">
            <div className="text-text-secondary">
              CPU {container.cpu_request || '-'} / {container.cpu_limit || '-'}
            </div>
            <div className={isOom ? 'text-text-destructive system-2xs-semibold' : 'text-text-tertiary'}>
              MEM {container.memory_request || '-'} / {container.memory_limit || '-'}
            </div>
          </div>
        )
      },
    },
    {
      key: 'termination',
      title: '退出原因 / 节点',
      render: (pod) =>
        pod.last_termination ? (
          <Badge tone="red" size="small">
            {pod.last_termination.reason} · Exit {pod.last_termination.exit_code}
          </Badge>
        ) : (
          <span className="text-text-secondary">{pod.node_name || '-'}</span>
        ),
    },
    {
      key: 'actions',
      title: 'Dock 排障',
      align: 'right',
      render: (pod) => {
        const containerNames = pod.containers.map((item) => item.name)
        return (
          <div className="flex items-center justify-end gap-1">
            <Button
              size="small"
              variant="secondary"
              onClick={() =>
                openLogsTab({
                  clusterId,
                  namespace,
                  podName: pod.name,
                  containers: containerNames,
                  initialPrevious: !pod.healthy && pod.restarts > 0,
                })
              }
            >
              <span className="icon-[ri--file-text-line] size-3.5" />
              Logs
            </Button>
            {canExec ? (
              <Button
                size="small"
                variant="secondary"
                onClick={() =>
                  openExecTab({
                    clusterId,
                    namespace,
                    podName: pod.name,
                    containers: containerNames,
                  })
                }
              >
                <span className="icon-[ri--terminal-box-line] size-3.5" />
                Shell
              </Button>
            ) : null}
          </div>
        )
      },
    },
  ]

  const revisionColumns: Column<K8sRevisionItem>[] = [
    {
      key: 'revision',
      title: 'Rev',
      width: 68,
      render: (item) => <span className="tabular-nums text-text-primary system-xs-semibold">#{item.revision}</span>,
    },
    {
      key: 'images',
      title: '容器镜像',
      render: (item) =>
        item.images[0] ? <CopyableChip value={item.images[0]} className="max-w-[240px]" /> : '-',
    },
    {
      key: 'created',
      title: '创建时间',
      width: 96,
      render: (item) => (
        <span className="tabular-nums text-text-tertiary">
          {item.created_at ? formatRelative(item.created_at) : '-'}
        </span>
      ),
    },
    {
      key: 'action',
      title: '操作',
      align: 'right',
      width: 112,
      render: (item) =>
        canOperate && String(item.revision) !== workload.revision ? (
          <Button size="small" variant="secondary" onClick={() => setRollbackRevision(item.revision)}>
            回滚到此版
          </Button>
        ) : (
          <Badge tone="blue" size="small">
            当前版本
          </Badge>
        ),
    },
  ]

  const eventColumns: Column<K8sEventItem>[] = [
    {
      key: 'type',
      title: '级别',
      width: 84,
      render: (event) => (
        <Badge tone={event.type === 'Warning' ? 'orange' : 'gray'} size="small">
          {event.type}
        </Badge>
      ),
    },
    {
      key: 'reason',
      title: '原因',
      width: 110,
      render: (event) => <span className="text-text-primary system-xs-semibold">{event.reason}</span>,
    },
    {
      key: 'message',
      title: '详情',
      render: (event) => <span className="text-text-secondary">{event.message}</span>,
    },
    {
      key: 'lastTimestamp',
      title: '时间',
      width: 96,
      render: (event) => (
        <span className="tabular-nums text-text-tertiary">
          {event.last_timestamp ? formatRelative(event.last_timestamp) : '-'}
        </span>
      ),
    },
  ]

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background-body">
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-divider-regular bg-components-panel-bg px-4 py-2.5">
        <div className="flex min-w-0 items-center gap-3">
          <Button
            size="small"
            variant="secondary"
            onClick={() =>
              navigate(
                `/k8s?clusterId=${clusterId}&namespace=${encodeURIComponent(namespace)}&view=${backViewForKind(kind)}`,
              )
            }
          >
            <span className="icon-[ri--arrow-left-line] size-3.5" />
            返回列表
          </Button>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h1 className="truncate text-text-primary title-lg-bold">{workload.name}</h1>
              <Badge tone="gray" size="small">
                {kind}
              </Badge>
              <WorkloadHealthBadge workload={workload} />
              <EnvironmentBadge environment={activeCluster.environment} />
            </div>
            <div className="mt-0.5 text-text-tertiary system-2xs-regular tabular-nums">
              {activeCluster.name} / {namespace}
              {workload.revision ? ` · Revision #${workload.revision}` : ''} · {workload.strategy}
              {workload.created_at ? ` · 创建于 ${formatRelative(workload.created_at)}` : ''}
            </div>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          {canOperate && kind !== 'DaemonSet' ? (
            <Button size="small" variant="secondary" onClick={() => setScaleOpen(true)}>
              <span className="icon-[ri--equalizer-line] size-3.5" />
              扩缩容 ({workload.desired_replicas})
            </Button>
          ) : null}
          {canOperate ? (
            <>
              <Button size="small" variant="secondary" onClick={() => setSetImageOpen(true)}>
                <span className="icon-[ri--image-edit-line] size-3.5" />
                更新镜像
              </Button>
              <Button
                size="small"
                variant="secondary"
                loading={restartMutation.isPending}
                onClick={() => restartMutation.mutate()}
              >
                <span className="icon-[ri--restart-line] size-3.5" />
                滚动重启
              </Button>
            </>
          ) : null}
          {canApply ? (
            <Button
              size="small"
              variant="secondary"
              onClick={() =>
                openYamlTab({
                  clusterId,
                  namespace,
                  resourceKind: kind,
                  resourceName: name,
                  initialYaml: detail.yaml,
                })
              }
            >
              <span className="icon-[ri--code-s-slash-line] size-3.5" />
              在 Dock 编辑 YAML
            </Button>
          ) : null}
          {canDelete ? (
            <Button size="small" variant="ghost" tone="destructive" onClick={() => setDeleteDialogOpen(true)}>
              删除
            </Button>
          ) : null}
        </div>
      </header>

      <div className="flex min-h-0 flex-1 flex-col gap-3.5 overflow-y-auto p-4">
        <Panel className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
          <div className="flex flex-wrap items-center gap-4">
            <div className="flex items-center gap-2">
              <span className="text-text-tertiary system-xs-regular">副本进度</span>
              <ReplicaProgressBar
                ready={workload.ready_replicas}
                desired={workload.desired_replicas}
                health={workload.health}
              />
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-text-tertiary system-xs-regular">容器镜像</span>
              {workload.containers.map((container) => (
                <CopyableChip
                  key={container.name}
                  value={container.image}
                  displayText={`${container.name}: ${container.image}`}
                  className="max-w-[300px]"
                />
              ))}
            </div>
            {Object.keys(workload.selector).length > 0 ? (
              <div className="flex flex-wrap items-center gap-1">
                <span className="text-text-tertiary system-xs-regular">Selector</span>
                {Object.entries(workload.selector).map(([key, value]) => (
                  <Badge key={key} tone="blue" size="small">
                    {key}={value}
                  </Badge>
                ))}
              </div>
            ) : null}
          </div>
          <Button size="small" variant="ghost" onClick={refreshDetail}>
            <span className="icon-[ri--refresh-line] size-3.5" />
            刷新状态
          </Button>
        </Panel>

        <div className="grid grid-cols-1 gap-3.5 xl:grid-cols-12">
          <Panel className="overflow-hidden xl:col-span-8">
            <div className="flex items-center justify-between border-b border-divider-regular px-4 py-2.5">
              <div className="flex items-center gap-2">
                <span className="text-text-primary system-sm-semibold">Pod 实例与资源配额</span>
                <Badge tone="gray" size="small" className="tabular-nums">
                  {pods.length}
                </Badge>
              </div>
              <span className="text-text-tertiary system-2xs-regular">
                点击 Logs / Shell 在底部多标签 Dock 并行排障
              </span>
            </div>
            <DataTable
              columns={podColumns}
              rows={pods}
              rowKey={(pod) => pod.name}
              emptyText="当前工作负载暂无运行中 Pod"
              className="rounded-none border-0 shadow-none"
            />
          </Panel>

          <Panel
            className={cn(
              'flex flex-col justify-between gap-3 border-t-2 p-4 xl:col-span-4',
              workload.health === 'degraded'
                ? 'border-t-state-destructive-solid'
                : 'border-t-state-accent-solid',
            )}
          >
            <div className="flex flex-col gap-2.5">
              <div className="flex items-center justify-between">
                <div className="flex items-center gap-1.5 text-text-primary system-sm-semibold">
                  <span className="icon-[ri--sparkling-2-line] size-4 text-text-accent" />
                  <span>智能故障诊断</span>
                </div>
                <Badge tone="blue" size="small">
                  Logs + Events
                </Badge>
              </div>

              {diagnoseQuery.isLoading ? (
                <Loading label="正在聚合 Pod 状态、Events 与错误日志..." />
              ) : diagnosis ? (
                <div className="flex flex-col gap-2 system-xs-regular">
                  {diagnosis.findings.map((finding, index) => (
                    <div
                      key={index}
                      className={cn(
                        'rounded-lg p-2.5 leading-5',
                        workload.health === 'degraded'
                          ? 'bg-state-destructive-hover text-text-destructive'
                          : 'bg-background-section text-text-primary',
                      )}
                    >
                      {finding}
                    </div>
                  ))}
                  {diagnosis.suggestions.map((suggestion, index) => (
                    <div key={index} className="leading-5 text-text-secondary">
                      · {suggestion}
                    </div>
                  ))}
                </div>
              ) : null}
            </div>

            <div className="flex flex-wrap gap-2 border-t border-divider-subtle pt-3">
              {diagnosis?.rollback_candidate && canOperate ? (
                <Button
                  size="small"
                  variant="primary"
                  onClick={() => setRollbackRevision(diagnosis.rollback_candidate!.revision)}
                >
                  一键回滚至 Rev #{diagnosis.rollback_candidate.revision}
                </Button>
              ) : null}
              <Button size="small" variant="secondary" onClick={() => void diagnoseQuery.refetch()}>
                重新诊断
              </Button>
            </div>
          </Panel>
        </div>

        <div className="grid grid-cols-1 gap-3.5 xl:grid-cols-2">
          <Panel className="overflow-hidden">
            <div className="flex items-center justify-between border-b border-divider-regular px-4 py-2.5">
              <span className="text-text-primary system-sm-semibold">Rollout 发布历史</span>
              <Badge tone="gray" size="small" className="tabular-nums">
                {detail.revisions.length} Revisions
              </Badge>
            </div>
            <DataTable
              columns={revisionColumns}
              rows={detail.revisions}
              rowKey={(item) => item.revision}
              emptyText="暂无历史发布记录"
              className="rounded-none border-0 shadow-none"
            />
          </Panel>

          <Panel className="overflow-hidden">
            <div className="flex items-center justify-between border-b border-divider-regular px-4 py-2.5">
              <span className="text-text-primary system-sm-semibold">关联 Events 事件</span>
              <Badge
                tone={detail.events.some((item) => item.type === 'Warning') ? 'orange' : 'gray'}
                size="small"
                className="tabular-nums"
              >
                {detail.events.length} 条
              </Badge>
            </div>
            <DataTable
              columns={eventColumns}
              rows={detail.events}
              rowKey={(event) => `${event.name}-${event.last_timestamp}`}
              emptyText="暂无关联事件"
              className="rounded-none border-0 shadow-none"
            />
          </Panel>
        </div>
      </div>

      <ScaleWorkloadDialog
        open={scaleOpen}
        onOpenChange={setScaleOpen}
        clusterId={clusterId}
        namespace={namespace}
        workload={workload}
        requireProdConfirm={requireProdConfirm}
        projectId={projectId}
        onScaled={refreshDetail}
      />

      <SetImageWorkloadDialog
        open={setImageOpen}
        onOpenChange={setSetImageOpen}
        clusterId={clusterId}
        namespace={namespace}
        workload={workload}
        projectId={projectId}
        onUpdated={refreshDetail}
      />

      <ProdConfirmDialog
        open={rollbackRevision !== null}
        onOpenChange={(open) => {
          if (!open) setRollbackRevision(null)
        }}
        title={`回滚至 Revision #${rollbackRevision ?? ''}`}
        description={`将把 ${kind}/${name} 的 Pod 模板回滚至历史版本 #${rollbackRevision ?? ''}。`}
        resourceName={name}
        requireExactMatch={requireProdConfirm}
        loading={rollbackMutation.isPending}
        onConfirm={(confirmName) => rollbackMutation.mutate(confirmName)}
      />

      <ProdConfirmDialog
        open={deleteDialogOpen}
        onOpenChange={setDeleteDialogOpen}
        title={`删除 ${kind}/${name}`}
        description="删除操作不可撤销，请确认目标资源。"
        resourceName={name}
        requireExactMatch={requireProdConfirm}
        loading={deleteMutation.isPending}
        onConfirm={(confirmName) => deleteMutation.mutate(confirmName)}
      />
    </div>
  )
}
