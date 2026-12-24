import { useMemo, useState } from 'react'
import { useNavigate } from 'react-router'
import {
  Badge,
  Button,
  DataTable,
  Loading,
  Panel,
  SegmentedControl,
  StatusDot,
  formatRelative,
  type Column,
} from '@tasknexus/plugin-sdk'
import {
  CircularReadyGauge,
  parseCpuToCores,
  parseMemoryToGiB,
} from '@/features/console/components/k8s-primitives'
import type { LensResourceView } from '@/features/console/components/lens-resource-tree'
import { useK8sDockStore } from '@/features/console/k8s-dock-store'
import type { K8sEventItem, K8sNodeItem, K8sOverview, K8sPod } from '@/service/k8s-api'

export function OverviewView({
  clusterId,
  namespace,
  overview,
  nodes,
  events,
  loading,
  canExec,
  onNavigateView,
  onInspectPod,
}: {
  clusterId: number
  namespace: string
  overview?: K8sOverview
  nodes: K8sNodeItem[]
  events: K8sEventItem[]
  loading: boolean
  canExec: boolean
  onNavigateView: (view: LensResourceView) => void
  onInspectPod: (pod: K8sPod) => void
}) {
  const navigate = useNavigate()
  const openLogsTab = useK8sDockStore((state) => state.openLogsTab)
  const openExecTab = useK8sDockStore((state) => state.openExecTab)
  const [eventFilter, setEventFilter] = useState<'all' | 'Warning' | 'Normal'>('all')

  const nodeSummary = useMemo(() => {
    const readyCount = nodes.filter((node) => node.ready).length
    const totalCpu = nodes.reduce((sum, node) => sum + parseCpuToCores(node.cpu_capacity), 0)
    const totalMemoryGiB = nodes.reduce((sum, node) => sum + parseMemoryToGiB(node.memory_capacity), 0)
    return {
      total: nodes.length,
      ready: readyCount,
      cpu: Math.round(totalCpu),
      memoryGiB: Math.round(totalMemoryGiB),
    }
  }, [nodes])

  const filteredEvents = useMemo(() => {
    const list = events.length > 0 ? events : (overview?.recent_warnings ?? [])
    if (eventFilter === 'all') {
      return list
    }
    return list.filter((item) => item.type === eventFilter)
  }, [events, overview?.recent_warnings, eventFilter])

  if (loading && !overview) {
    return (
      <div className="p-8">
        <Loading label="正在拉取集群总览数据..." />
      </div>
    )
  }

  const podRatio =
    overview && overview.pod_total > 0 ? Math.round((overview.pod_ready / overview.pod_total) * 100) : 100
  const deployRatio =
    overview && overview.deployment_total > 0
      ? Math.round((overview.deployment_healthy / overview.deployment_total) * 100)
      : 100
  const abnormalPods = overview?.abnormal_pods ?? []

  const podColumns: Column<K8sPod>[] = [
    {
      key: 'name',
      title: 'Pod 名称',
      render: (pod) => (
        <span className="text-text-primary system-xs-semibold">{pod.name}</span>
      ),
    },
    {
      key: 'status',
      title: '状态与退出原因',
      render: (pod) => (
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge tone={pod.status.includes('Image') ? 'orange' : 'red'} size="small">
            <StatusDot tone="error" />
            <span className="ml-1">{pod.status}</span>
          </Badge>
          {pod.last_termination ? (
            <span className="text-text-destructive system-xs-regular">
              {pod.last_termination.reason} (Exit {pod.last_termination.exit_code})
            </span>
          ) : null}
        </div>
      ),
    },
    {
      key: 'restarts',
      title: '重启',
      render: (pod) => (
        <span className="tabular-nums text-text-destructive system-xs-semibold">{pod.restarts}</span>
      ),
    },
    {
      key: 'node',
      title: '节点 / IP',
      render: (pod) => (
        <span className="tabular-nums text-text-secondary system-xs-regular">
          {pod.node_name || '-'}
          {pod.pod_ip ? ` · ${pod.pod_ip}` : ''}
        </span>
      ),
    },
    {
      key: 'actions',
      title: '快捷 Dock',
      align: 'right',
      render: (pod) => {
        const containerNames = pod.containers.map((container) => container.name)
        return (
          <div className="flex items-center justify-end gap-1.5" onClick={(event) => event.stopPropagation()}>
            <Button
              size="small"
              variant="secondary"
              onClick={() =>
                openLogsTab({
                  clusterId,
                  namespace,
                  podName: pod.name,
                  containers: containerNames,
                  initialPrevious: pod.restarts > 0,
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

  const eventColumns: Column<K8sEventItem>[] = [
    {
      key: 'type',
      title: '级别',
      width: 92,
      render: (event) => (
        <Badge tone={event.type === 'Warning' ? 'orange' : 'gray'} size="small">
          {event.type}
        </Badge>
      ),
    },
    {
      key: 'message',
      title: '事件详情',
      render: (event) => <span className="text-text-primary system-xs-regular">{event.message}</span>,
    },
    {
      key: 'object',
      title: '关联对象',
      render: (event) => (
        <span className="whitespace-nowrap text-text-accent system-xs-medium">
          {event.involved_kind}/{event.involved_name}
        </span>
      ),
    },
    {
      key: 'reason',
      title: '原因',
      render: (event) => <span className="whitespace-nowrap system-xs-medium">{event.reason}</span>,
    },
    {
      key: 'count',
      title: '次数',
      width: 64,
      render: (event) => <span className="tabular-nums">{event.count}</span>,
    },
    {
      key: 'lastSeen',
      title: '最近发生',
      width: 110,
      render: (event) => (
        <span className="whitespace-nowrap tabular-nums text-text-tertiary">
          {event.last_timestamp ? formatRelative(event.last_timestamp) : '-'}
        </span>
      ),
    },
  ]

  return (
    <div className="flex flex-col gap-3.5 p-4">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <Panel
          onClick={() => onNavigateView('pods')}
          className="flex cursor-pointer items-center justify-between gap-3 p-3.5 transition-colors hover:bg-background-default-hover"
        >
          <div>
            <div className="text-text-tertiary system-xs-medium">Pods Readiness</div>
            <div className="mt-1 flex items-baseline gap-1 tabular-nums">
              <span className="text-text-primary title-3xl-bold">{overview?.pod_ready ?? 0}</span>
              <span className="text-text-tertiary system-xs-regular">/ {overview?.pod_total ?? 0}</span>
            </div>
            <div
              className={
                abnormalPods.length > 0
                  ? 'mt-1 text-text-destructive system-2xs-medium'
                  : 'mt-1 text-text-success system-2xs-medium'
              }
            >
              {abnormalPods.length > 0 ? `${abnormalPods.length} 个异常 Pod 待排查` : '全部 Pod 运行正常'}
            </div>
          </div>
          <CircularReadyGauge
            percent={podRatio}
            tone={abnormalPods.length > 0 ? 'warning' : 'success'}
          />
        </Panel>

        <Panel
          onClick={() => onNavigateView('deployments')}
          className="flex cursor-pointer items-center justify-between gap-3 p-3.5 transition-colors hover:bg-background-default-hover"
        >
          <div>
            <div className="text-text-tertiary system-xs-medium">Deployments</div>
            <div className="mt-1 flex items-baseline gap-1 tabular-nums">
              <span className="text-text-primary title-3xl-bold">{overview?.deployment_healthy ?? 0}</span>
              <span className="text-text-tertiary system-xs-regular">/ {overview?.deployment_total ?? 0}</span>
            </div>
            <div className="mt-1 text-text-tertiary system-2xs-regular tabular-nums">
              STS {overview?.statefulset_total ?? 0} · DS {overview?.daemonset_total ?? 0}
            </div>
          </div>
          <CircularReadyGauge
            percent={deployRatio}
            tone={deployRatio < 100 ? 'accent' : 'success'}
          />
        </Panel>

        <Panel
          onClick={() => onNavigateView('nodes')}
          className="flex cursor-pointer flex-col justify-between gap-2 p-3.5 transition-colors hover:bg-background-default-hover"
        >
          <div className="flex items-center justify-between">
            <span className="text-text-tertiary system-xs-medium">Nodes Capacity</span>
            <Badge tone={nodeSummary.ready === nodeSummary.total && nodeSummary.total > 0 ? 'green' : 'orange'} size="small">
              {nodeSummary.ready}/{nodeSummary.total} Ready
            </Badge>
          </div>
          <div className="tabular-nums">
            <span className="text-text-primary title-2xl-bold">{nodeSummary.cpu} Core</span>
            <span className="ml-1.5 text-text-tertiary system-xs-regular">/ {nodeSummary.memoryGiB} GiB</span>
          </div>
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-divider-regular">
            <div
              className="h-full rounded-full bg-state-success-solid"
              style={{
                width: `${nodeSummary.total > 0 ? Math.round((nodeSummary.ready / nodeSummary.total) * 100) : 0}%`,
              }}
            />
          </div>
        </Panel>

        <Panel
          onClick={() => onNavigateView('audit')}
          className="flex cursor-pointer flex-col justify-between gap-2 p-3.5 transition-colors hover:bg-background-default-hover"
        >
          <div className="flex items-center justify-between">
            <span className="text-text-tertiary system-xs-medium">Namespace Audit</span>
            <Badge tone="blue" size="small" className="tabular-nums">
              {overview?.warning_event_count ?? 0} Warning
            </Badge>
          </div>
          <div className="flex items-baseline gap-1.5 tabular-nums">
            <span className="text-text-primary title-2xl-bold">{overview?.recent_change_count ?? 0}</span>
            <span className="text-text-tertiary system-xs-regular">条运维审计记录</span>
          </div>
          <div className="text-text-accent system-2xs-medium">点击查看完整变更与快照 Diff →</div>
        </Panel>
      </div>

      {abnormalPods.length > 0 ? (
        <Panel className="overflow-hidden">
          <div className="flex items-center justify-between border-b border-divider-regular px-4 py-2.5">
            <div className="flex items-center gap-2">
              <StatusDot tone="error" pulse />
              <span className="text-text-primary system-sm-semibold">异常 Pods 与故障雷达</span>
              <Badge tone="red" size="small" className="tabular-nums">
                {abnormalPods.length}
              </Badge>
            </div>
            <Button size="small" variant="ghost" onClick={() => onNavigateView('pods')}>
              查看全部 Pods →
            </Button>
          </div>
          <DataTable
            columns={podColumns}
            rows={abnormalPods}
            rowKey={(pod) => pod.name}
            onRowClick={onInspectPod}
            className="rounded-none border-0 shadow-none"
          />
        </Panel>
      ) : null}

      <Panel className="overflow-hidden">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-divider-regular px-4 py-2.5">
          <div className="flex items-center gap-2">
            <span className="icon-[ri--alarm-warning-line] size-4 text-text-tertiary" />
            <span className="text-text-primary system-sm-semibold">Cluster Warnings &amp; Events</span>
          </div>
          <div className="flex items-center gap-2">
            <SegmentedControl
              size="small"
              value={eventFilter}
              onChange={(value) => setEventFilter(value as 'all' | 'Warning' | 'Normal')}
              options={[
                { value: 'all', label: `全部 (${events.length})` },
                {
                  value: 'Warning',
                  label: `Warning (${events.filter((item) => item.type === 'Warning').length})`,
                },
                {
                  value: 'Normal',
                  label: `Normal (${events.filter((item) => item.type === 'Normal').length})`,
                },
              ]}
            />
            <Button
              size="small"
              variant="ghost"
              onClick={() => navigate(`/k8s?clusterId=${clusterId}&namespace=${encodeURIComponent(namespace)}&view=events`)}
            >
              全部事件
            </Button>
          </div>
        </div>
        <DataTable
          columns={eventColumns}
          rows={filteredEvents.slice(0, 12)}
          rowKey={(event) => `${event.name}-${event.last_timestamp}`}
          emptyText="当前命名空间暂无近期事件"
          className="rounded-none border-0 shadow-none"
        />
      </Panel>
    </div>
  )
}
