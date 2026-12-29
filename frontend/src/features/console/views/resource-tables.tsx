import { useMemo, useState } from 'react'
import { useNavigate } from 'react-router'
import {
  Avatar,
  Badge,
  Button,
  DataTable,
  DropdownMenu,
  IconButton,
  SegmentedControl,
  StatusDot,
  Switch,
  cn,
  confirm,
  formatRelative,
  type Column,
  type MenuEntry,
} from '@tasknexus/plugin-sdk'
import {
  CopyableChip,
  ReplicaProgressBar,
  WorkloadHealthBadge,
} from '@/features/console/components/k8s-primitives'
import { useK8sDockStore } from '@/features/console/k8s-dock-store'
import type {
  K8sAuditLogItem,
  K8sConfigMapItem,
  K8sCronJobItem,
  K8sEventItem,
  K8sIngressItem,
  K8sJobItem,
  K8sNodeItem,
  K8sPod,
  K8sSecretItem,
  K8sServiceItem,
  K8sWorkload,
} from '@/service/k8s-api'

export function WorkloadsTableView({
  clusterId,
  namespace,
  workloads,
  loading,
  selectedName,
  searchText,
  canOperate,
  canDelete,
  onSelect,
  onScale,
  onSetImage,
  onRestart,
  onDelete,
}: {
  clusterId: number
  namespace: string
  workloads: K8sWorkload[]
  loading: boolean
  selectedName?: string
  searchText: string
  canOperate: boolean
  canDelete: boolean
  onSelect: (workload: K8sWorkload) => void
  onScale: (workload: K8sWorkload) => void
  onSetImage: (workload: K8sWorkload) => void
  onRestart: (workload: K8sWorkload) => void
  onDelete: (workload: K8sWorkload) => void
}) {
  const navigate = useNavigate()
  const openYamlTab = useK8sDockStore((state) => state.openYamlTab)
  const [healthFilter, setHealthFilter] = useState<'all' | 'healthy' | 'progressing' | 'degraded'>('all')

  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return workloads.filter((item) => {
      if (healthFilter !== 'all' && item.health !== healthFilter) {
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
  }, [workloads, healthFilter, searchText])

  const columns: Column<K8sWorkload>[] = [
    {
      key: 'name',
      title: '工作负载名称',
      render: (workload) => (
        <div className="flex flex-col gap-0.5">
          <span
            className={cn(
              'system-sm-semibold',
              selectedName === workload.name ? 'text-text-accent' : 'text-text-primary',
            )}
          >
            {workload.name}
          </span>
          <span className="text-text-tertiary system-2xs-regular tabular-nums">
            {workload.revision ? `Rev #${workload.revision} · ` : ''}
            {workload.strategy}
          </span>
        </div>
      ),
    },
    {
      key: 'health',
      title: '状态',
      render: (workload) => <WorkloadHealthBadge workload={workload} />,
    },
    {
      key: 'replicas',
      title: 'Pods 就绪',
      render: (workload) => (
        <ReplicaProgressBar
          ready={workload.ready_replicas}
          desired={workload.desired_replicas}
          health={workload.health}
        />
      ),
    },
    {
      key: 'image',
      title: '容器镜像',
      render: (workload) =>
        workload.images[0] ? (
          <CopyableChip value={workload.images[0]} className="max-w-[260px]" />
        ) : (
          '-'
        ),
    },
    {
      key: 'created',
      title: '创建时间',
      render: (workload) => (
        <span className="whitespace-nowrap tabular-nums text-text-tertiary">
          {workload.created_at ? formatRelative(workload.created_at) : '-'}
        </span>
      ),
    },
    {
      key: 'actions',
      title: '操作',
      align: 'right',
      render: (workload) => {
        const menuItems: MenuEntry[] = [
          {
            label: '打开全屏排障与 AI 诊断',
            icon: 'icon-[ri--sparkling-2-line]',
            onSelect: () =>
              navigate(
                `/k8s/clusters/${clusterId}/namespaces/${encodeURIComponent(
                  namespace,
                )}/workloads/${encodeURIComponent(workload.kind)}/${encodeURIComponent(workload.name)}`,
              ),
          },
          {
            label: '在 Dock 查看 / 编辑 YAML',
            icon: 'icon-[ri--code-s-slash-line]',
            onSelect: () =>
              openYamlTab({
                clusterId,
                namespace,
                resourceKind: workload.kind,
                resourceName: workload.name,
              }),
          },
        ]
        if (canOperate) {
          menuItems.push({ type: 'separator' })
          if (workload.kind !== 'DaemonSet') {
            menuItems.push({
              label: '调整副本数 (Scale)',
              icon: 'icon-[ri--equalizer-line]',
              onSelect: () => onScale(workload),
            })
          }
          menuItems.push(
            {
              label: '更新容器镜像',
              icon: 'icon-[ri--image-edit-line]',
              onSelect: () => onSetImage(workload),
            },
            {
              label: '滚动重启 (Restart)',
              icon: 'icon-[ri--restart-line]',
              onSelect: () => onRestart(workload),
            },
          )
        }
        if (canDelete) {
          menuItems.push(
            { type: 'separator' },
            {
              label: '删除工作负载',
              icon: 'icon-[ri--delete-bin-line]',
              destructive: true,
              onSelect: () => onDelete(workload),
            },
          )
        }

        return (
          <div className="flex items-center justify-end gap-1" onClick={(event) => event.stopPropagation()}>
            <Button
              size="small"
              variant={workload.health === 'degraded' ? 'primary' : 'secondary'}
              tone={workload.health === 'degraded' ? 'destructive' : undefined}
              onClick={() =>
                navigate(
                  `/k8s/clusters/${clusterId}/namespaces/${encodeURIComponent(
                    namespace,
                  )}/workloads/${encodeURIComponent(workload.kind)}/${encodeURIComponent(workload.name)}`,
                )
              }
            >
              {workload.health === 'degraded' ? '排障' : '详情'}
            </Button>
            <DropdownMenu
              trigger={<IconButton icon="icon-[ri--more-2-fill]" label="更多操作" />}
              items={menuItems}
            />
          </div>
        )
      },
    },
  ]

  return (
    <div className="flex flex-col gap-3 p-4">
      <div className="flex items-center justify-between gap-2">
        <SegmentedControl
          size="small"
          value={healthFilter}
          onChange={(value) => setHealthFilter(value as 'all' | 'healthy' | 'progressing' | 'degraded')}
          options={[
            { value: 'all', label: `全部 (${workloads.length})` },
            {
              value: 'healthy',
              label: `健康 (${workloads.filter((item) => item.health === 'healthy').length})`,
            },
            {
              value: 'progressing',
              label: `发布中 (${workloads.filter((item) => item.health === 'progressing').length})`,
            },
            {
              value: 'degraded',
              label: `异常 (${workloads.filter((item) => item.health === 'degraded').length})`,
            },
          ]}
        />
        <span className="text-text-tertiary system-xs-regular">点击任意行在右侧滑出 Lens 对象详情抽屉</span>
      </div>

      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(item) => `${item.kind}-${item.name}`}
        loading={loading}
        emptyText="当前命名空间暂无匹配的工作负载"
        onRowClick={onSelect}
        rowClassName={(item) =>
          selectedName === item.name
            ? 'bg-state-accent-active hover:bg-state-accent-active'
            : item.health === 'degraded'
              ? 'bg-state-destructive-hover/40'
              : undefined
        }
      />
    </div>
  )
}

export function PodsTableView({
  clusterId,
  namespace,
  pods,
  loading,
  selectedName,
  searchText,
  canExec,
  canDelete,
  onSelect,
  onDeletePod,
}: {
  clusterId: number
  namespace: string
  pods: K8sPod[]
  loading: boolean
  selectedName?: string
  searchText: string
  canExec: boolean
  canDelete: boolean
  onSelect: (pod: K8sPod) => void
  onDeletePod: (podName: string) => void
}) {
  const openLogsTab = useK8sDockStore((state) => state.openLogsTab)
  const openExecTab = useK8sDockStore((state) => state.openExecTab)
  const [statusFilter, setStatusFilter] = useState<'all' | 'healthy' | 'abnormal'>('all')

  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return pods.filter((pod) => {
      if (statusFilter === 'healthy' && !pod.healthy) return false
      if (statusFilter === 'abnormal' && pod.healthy) return false
      if (!keyword) return true
      return (
        pod.name.toLowerCase().includes(keyword) ||
        pod.node_name.toLowerCase().includes(keyword) ||
        pod.status.toLowerCase().includes(keyword)
      )
    })
  }, [pods, statusFilter, searchText])

  const columns: Column<K8sPod>[] = [
    {
      key: 'name',
      title: 'Pod 名称',
      render: (pod) => (
        <div className="flex flex-col gap-0.5">
          <span
            className={cn(
              'system-sm-semibold',
              selectedName === pod.name ? 'text-text-accent' : 'text-text-primary',
            )}
          >
            {pod.name}
          </span>
          {pod.pod_ip ? (
            <span className="tabular-nums text-text-tertiary system-2xs-regular">{pod.pod_ip}</span>
          ) : null}
        </div>
      ),
    },
    {
      key: 'ready',
      title: '容器就绪',
      render: (pod) => (
        <span className="inline-flex items-center gap-1.5 tabular-nums">
          <StatusDot tone={pod.healthy ? 'success' : pod.phase === 'Succeeded' ? 'disabled' : 'error'} />
          <span>{pod.ready}</span>
        </span>
      ),
    },
    {
      key: 'restarts',
      title: '重启',
      render: (pod) => (
        <span className={cn('tabular-nums', pod.restarts > 0 && 'text-text-destructive system-xs-semibold')}>
          {pod.restarts}
        </span>
      ),
    },
    {
      key: 'resources',
      title: 'CPU / 内存配额',
      render: (pod) => {
        const container = pod.containers[0]
        if (!container) return '-'
        return (
          <span className="tabular-nums text-text-secondary system-xs-regular">
            {container.cpu_request || '-'}/{container.cpu_limit || '-'} · {container.memory_request || '-'}/
            {container.memory_limit || '-'}
          </span>
        )
      },
    },
    {
      key: 'node',
      title: '节点',
      render: (pod) => <span className="text-text-secondary">{pod.node_name || '-'}</span>,
    },
    {
      key: 'status',
      title: '状态',
      render: (pod) => (
        <Badge tone={pod.healthy ? 'green' : pod.phase === 'Succeeded' ? 'gray' : 'red'} size="small">
          {pod.status}
        </Badge>
      ),
    },
    {
      key: 'actions',
      title: '快捷 Dock',
      align: 'right',
      render: (pod) => {
        const containerNames = pod.containers.map((container) => container.name)
        return (
          <div className="flex items-center justify-end gap-1" onClick={(event) => event.stopPropagation()}>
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
            {canDelete ? (
              <IconButton
                icon="icon-[ri--delete-bin-line]"
                label="删除 / 重建 Pod"
                onClick={() => onDeletePod(pod.name)}
              />
            ) : null}
          </div>
        )
      },
    },
  ]

  return (
    <div className="flex flex-col gap-3 p-4">
      <div className="flex items-center justify-between gap-2">
        <SegmentedControl
          size="small"
          value={statusFilter}
          onChange={(value) => setStatusFilter(value as 'all' | 'healthy' | 'abnormal')}
          options={[
            { value: 'all', label: `全部 (${pods.length})` },
            { value: 'healthy', label: `正常 (${pods.filter((item) => item.healthy).length})` },
            { value: 'abnormal', label: `异常 (${pods.filter((item) => !item.healthy).length})` },
          ]}
        />
        <span className="text-text-tertiary system-xs-regular">Logs / Shell 将在底部多标签 Dock 打开</span>
      </div>
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(pod) => pod.name}
        loading={loading}
        emptyText="当前命名空间暂无匹配的 Pod"
        onRowClick={onSelect}
        rowClassName={(pod) =>
          selectedName === pod.name
            ? 'bg-state-accent-active hover:bg-state-accent-active'
            : !pod.healthy && pod.phase !== 'Succeeded'
              ? 'bg-state-destructive-hover/40'
              : undefined
        }
      />
    </div>
  )
}

export function JobsTableView({
  jobs,
  loading,
  selectedName,
  searchText,
  onSelect,
}: {
  jobs: K8sJobItem[]
  loading: boolean
  selectedName?: string
  searchText: string
  onSelect: (job: K8sJobItem) => void
}) {
  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return keyword ? jobs.filter((item) => item.name.toLowerCase().includes(keyword)) : jobs
  }, [jobs, searchText])

  const columns: Column<K8sJobItem>[] = [
    {
      key: 'name',
      title: 'Job 名称',
      render: (job) => <span className="text-text-primary system-sm-semibold">{job.name}</span>,
    },
    {
      key: 'status',
      title: '状态',
      render: (job) => (
        <Badge
          tone={job.status === 'Complete' ? 'green' : job.status === 'Failed' ? 'red' : 'blue'}
          size="small"
        >
          {job.status}
        </Badge>
      ),
    },
    {
      key: 'progress',
      title: '完成进度',
      render: (job) => (
        <span className="tabular-nums">
          {job.succeeded} / {job.completions}
        </span>
      ),
    },
    {
      key: 'image',
      title: '容器镜像',
      render: (job) => (job.images[0] ? <CopyableChip value={job.images[0]} className="max-w-[260px]" /> : '-'),
    },
    {
      key: 'created',
      title: '创建时间',
      render: (job) => (
        <span className="tabular-nums text-text-tertiary">
          {job.created_at ? formatRelative(job.created_at) : '-'}
        </span>
      ),
    },
  ]

  return (
    <div className="p-4">
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(job) => job.name}
        loading={loading}
        emptyText="当前命名空间暂无 Job"
        onRowClick={onSelect}
        rowClassName={(job) => (selectedName === job.name ? 'bg-state-accent-active' : undefined)}
      />
    </div>
  )
}

export function CronJobsTableView({
  cronJobs,
  loading,
  selectedName,
  searchText,
  canOperate,
  triggerPending,
  onSelect,
  onTrigger,
}: {
  cronJobs: K8sCronJobItem[]
  loading: boolean
  selectedName?: string
  searchText: string
  canOperate: boolean
  triggerPending: boolean
  onSelect: (cronJob: K8sCronJobItem) => void
  onTrigger: (cronJobName: string) => void
}) {
  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return keyword ? cronJobs.filter((item) => item.name.toLowerCase().includes(keyword)) : cronJobs
  }, [cronJobs, searchText])

  const columns: Column<K8sCronJobItem>[] = [
    {
      key: 'name',
      title: 'CronJob 名称',
      render: (item) => <span className="text-text-primary system-sm-semibold">{item.name}</span>,
    },
    {
      key: 'schedule',
      title: 'Cron 计划',
      render: (item) => <span className="tabular-nums text-text-secondary">{item.schedule}</span>,
    },
    {
      key: 'suspend',
      title: '状态',
      render: (item) => (
        <Badge tone={item.suspend ? 'gray' : 'green'} size="small">
          {item.suspend ? '已暂停' : '启用中'}
        </Badge>
      ),
    },
    {
      key: 'lastSchedule',
      title: '上次调度',
      render: (item) => (
        <span className="tabular-nums text-text-tertiary">
          {item.last_schedule_time ? formatRelative(item.last_schedule_time) : '-'}
        </span>
      ),
    },
    {
      key: 'actions',
      title: '操作',
      align: 'right',
      render: (item) =>
        canOperate ? (
          <div onClick={(event) => event.stopPropagation()}>
            <Button
              size="small"
              variant="secondary"
              loading={triggerPending}
              onClick={() => onTrigger(item.name)}
            >
              手动触发
            </Button>
          </div>
        ) : null,
    },
  ]

  return (
    <div className="p-4">
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(item) => item.name}
        loading={loading}
        emptyText="当前命名空间暂无 CronJob"
        onRowClick={onSelect}
        rowClassName={(item) => (selectedName === item.name ? 'bg-state-accent-active' : undefined)}
      />
    </div>
  )
}

export function ServicesTableView({
  services,
  loading,
  selectedName,
  searchText,
  onSelect,
}: {
  services: K8sServiceItem[]
  loading: boolean
  selectedName?: string
  searchText: string
  onSelect: (service: K8sServiceItem) => void
}) {
  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return keyword
      ? services.filter(
          (item) =>
            item.name.toLowerCase().includes(keyword) || item.cluster_ip.toLowerCase().includes(keyword),
        )
      : services
  }, [services, searchText])

  const columns: Column<K8sServiceItem>[] = [
    {
      key: 'name',
      title: 'Service 名称',
      render: (service) => <span className="text-text-primary system-sm-semibold">{service.name}</span>,
    },
    {
      key: 'type',
      title: '类型',
      render: (service) => <Badge tone="gray" size="small">{service.type}</Badge>,
    },
    {
      key: 'clusterIp',
      title: 'Cluster IP',
      render: (service) =>
        service.cluster_ip ? <CopyableChip value={service.cluster_ip} /> : '-',
    },
    {
      key: 'ports',
      title: '端口映射',
      render: (service) => (
        <div className="flex flex-wrap gap-1">
          {service.ports.length > 0
            ? service.ports.map((port) => (
                <Badge key={port} tone="blue" size="small" className="tabular-nums">
                  {port}
                </Badge>
              ))
            : '-'}
        </div>
      ),
    },
  ]

  return (
    <div className="p-4">
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(service) => service.name}
        loading={loading}
        emptyText="当前命名空间暂无 Service"
        onRowClick={onSelect}
        rowClassName={(service) => (selectedName === service.name ? 'bg-state-accent-active' : undefined)}
      />
    </div>
  )
}

export function IngressesTableView({
  ingresses,
  loading,
  selectedName,
  searchText,
  onSelect,
}: {
  ingresses: K8sIngressItem[]
  loading: boolean
  selectedName?: string
  searchText: string
  onSelect: (ingress: K8sIngressItem) => void
}) {
  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return keyword
      ? ingresses.filter(
          (item) =>
            item.name.toLowerCase().includes(keyword) ||
            item.hosts.some((host) => host.toLowerCase().includes(keyword)),
        )
      : ingresses
  }, [ingresses, searchText])

  const columns: Column<K8sIngressItem>[] = [
    {
      key: 'name',
      title: 'Ingress 名称',
      render: (ingress) => <span className="text-text-primary system-sm-semibold">{ingress.name}</span>,
    },
    {
      key: 'class',
      title: 'IngressClass',
      render: (ingress) => ingress.ingress_class || '-',
    },
    {
      key: 'hosts',
      title: '域名路由',
      render: (ingress) => (
        <div className="flex flex-wrap gap-1">
          {ingress.hosts.map((host) => (
            <CopyableChip key={host} value={host} />
          ))}
        </div>
      ),
    },
    {
      key: 'tls',
      title: 'TLS',
      render: (ingress) => (
        <Badge tone={ingress.tls ? 'green' : 'gray'} size="small">
          {ingress.tls ? 'HTTPS' : 'HTTP'}
        </Badge>
      ),
    },
  ]

  return (
    <div className="p-4">
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(ingress) => ingress.name}
        loading={loading}
        emptyText="当前命名空间暂无 Ingress"
        onRowClick={onSelect}
        rowClassName={(ingress) => (selectedName === ingress.name ? 'bg-state-accent-active' : undefined)}
      />
    </div>
  )
}

export function ConfigMapsTableView({
  configMaps,
  loading,
  selectedName,
  searchText,
  onSelect,
}: {
  configMaps: K8sConfigMapItem[]
  loading: boolean
  selectedName?: string
  searchText: string
  onSelect: (configMap: K8sConfigMapItem) => void
}) {
  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return keyword
      ? configMaps.filter(
          (item) =>
            item.name.toLowerCase().includes(keyword) ||
            item.keys.some((key) => key.toLowerCase().includes(keyword)),
        )
      : configMaps
  }, [configMaps, searchText])

  const columns: Column<K8sConfigMapItem>[] = [
    {
      key: 'name',
      title: 'ConfigMap 名称',
      render: (item) => (
        <span
          className={cn(
            'system-sm-semibold',
            selectedName === item.name ? 'text-text-accent' : 'text-text-primary',
          )}
        >
          {item.name}
        </span>
      ),
    },
    {
      key: 'keys',
      title: '配置键列表',
      render: (item) => (
        <div className="flex flex-wrap gap-1">
          {item.keys.slice(0, 6).map((key) => (
            <Badge key={key} tone="gray" size="small">
              {key}
            </Badge>
          ))}
          {item.keys.length > 6 ? (
            <Badge tone="blue" size="small">
              +{item.keys.length - 6}
            </Badge>
          ) : null}
        </div>
      ),
    },
    {
      key: 'created',
      title: '创建时间',
      render: (item) => (
        <span className="tabular-nums text-text-tertiary">
          {item.created_at ? formatRelative(item.created_at) : '-'}
        </span>
      ),
    },
  ]

  return (
    <div className="flex flex-col gap-2 p-4">
      <div className="text-text-tertiary system-xs-regular">点击任意 ConfigMap 在右侧抽屉在线编辑键值</div>
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(item) => item.name}
        loading={loading}
        emptyText="当前命名空间暂无 ConfigMap"
        onRowClick={onSelect}
        rowClassName={(item) => (selectedName === item.name ? 'bg-state-accent-active' : undefined)}
      />
    </div>
  )
}

export function SecretsTableView({
  secrets,
  loading,
  selectedName,
  searchText,
  canApply,
  revealSecrets,
  onToggleReveal,
  onSelect,
}: {
  secrets: K8sSecretItem[]
  loading: boolean
  selectedName?: string
  searchText: string
  canApply: boolean
  revealSecrets: boolean
  onToggleReveal: (checked: boolean) => void
  onSelect: (secret: K8sSecretItem) => void
}) {
  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return keyword
      ? secrets.filter(
          (item) =>
            item.name.toLowerCase().includes(keyword) ||
            item.keys.some((key) => key.toLowerCase().includes(keyword)),
        )
      : secrets
  }, [secrets, searchText])

  const columns: Column<K8sSecretItem>[] = [
    {
      key: 'name',
      title: 'Secret 名称',
      render: (secret) => <span className="text-text-primary system-sm-semibold">{secret.name}</span>,
    },
    {
      key: 'type',
      title: '类型',
      render: (secret) => <Badge tone="gray" size="small">{secret.type}</Badge>,
    },
    {
      key: 'keys',
      title: '键名',
      render: (secret) => (
        <div className="flex flex-wrap gap-1">
          {secret.keys.slice(0, 6).map((key) => (
            <Badge key={key} tone={revealSecrets ? 'orange' : 'gray'} size="small">
              {key}
            </Badge>
          ))}
        </div>
      ),
    },
  ]

  return (
    <div className="flex flex-col gap-3 p-4">
      <div className="flex items-center justify-between gap-2">
        <span className="text-text-tertiary system-xs-regular">
          默认脱敏展示，点击行可在右侧抽屉逐键查看与复制
        </span>
        {canApply ? (
          <Switch
            size="sm"
            checked={revealSecrets}
            onChange={onToggleReveal}
            label="明文查看（记录审计）"
          />
        ) : null}
      </div>
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(secret) => secret.name}
        loading={loading}
        emptyText="当前命名空间暂无 Secret"
        onRowClick={onSelect}
        rowClassName={(secret) => (selectedName === secret.name ? 'bg-state-accent-active' : undefined)}
      />
    </div>
  )
}

export function NodesTableView({
  nodes,
  loading,
  selectedName,
  searchText,
  canManage,
  onSelect,
  onToggleCordon,
}: {
  nodes: K8sNodeItem[]
  loading: boolean
  selectedName?: string
  searchText: string
  canManage: boolean
  onSelect: (node: K8sNodeItem) => void
  onToggleCordon: (node: K8sNodeItem) => void
}) {
  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return keyword
      ? nodes.filter(
          (node) =>
            node.name.toLowerCase().includes(keyword) || node.internal_ip.toLowerCase().includes(keyword),
        )
      : nodes
  }, [nodes, searchText])

  const handleCordon = async (node: K8sNodeItem) => {
    const confirmed = await confirm({
      title: node.unschedulable ? `恢复节点调度 · ${node.name}` : `禁止节点调度 · ${node.name}`,
      description: node.unschedulable
        ? '恢复后新 Pod 将允许调度到此节点。'
        : '禁止调度后新 Pod 将不再调度到此节点。',
      confirmText: node.unschedulable ? '恢复调度' : '禁止调度',
      cancelText: '取消',
      destructive: !node.unschedulable,
    })
    if (confirmed) {
      onToggleCordon(node)
    }
  }

  const columns: Column<K8sNodeItem>[] = [
    {
      key: 'name',
      title: '节点名称',
      render: (node) => <span className="text-text-primary system-sm-semibold">{node.name}</span>,
    },
    {
      key: 'status',
      title: '状态',
      render: (node) => (
        <div className="flex flex-wrap items-center gap-1">
          <Badge tone={node.ready ? 'green' : 'red'} size="small">
            <StatusDot tone={node.ready ? 'success' : 'error'} />
            <span className="ml-1">{node.ready ? 'Ready' : 'NotReady'}</span>
          </Badge>
          {node.unschedulable ? (
            <Badge tone="orange" size="small">
              SchedulingDisabled
            </Badge>
          ) : null}
        </div>
      ),
    },
    {
      key: 'roles',
      title: '角色',
      render: (node) => node.roles.join(', ') || '-',
    },
    {
      key: 'ip',
      title: '内网 IP',
      render: (node) => (node.internal_ip ? <CopyableChip value={node.internal_ip} /> : '-'),
    },
    {
      key: 'version',
      title: 'Kubelet',
      render: (node) => <span className="tabular-nums">{node.kubelet_version}</span>,
    },
    {
      key: 'capacity',
      title: 'CPU / 内存总量',
      render: (node) => (
        <span className="tabular-nums">
          {node.cpu_capacity} Core / {node.memory_capacity}
        </span>
      ),
    },
    {
      key: 'actions',
      title: '调度操作',
      align: 'right',
      render: (node) =>
        canManage ? (
          <div onClick={(event) => event.stopPropagation()}>
            <Button size="small" variant="secondary" onClick={() => void handleCordon(node)}>
              {node.unschedulable ? '恢复调度' : '禁止调度'}
            </Button>
          </div>
        ) : null,
    },
  ]

  return (
    <div className="p-4">
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(node) => node.name}
        loading={loading}
        emptyText="未查询到集群节点"
        onRowClick={onSelect}
        rowClassName={(node) => (selectedName === node.name ? 'bg-state-accent-active' : undefined)}
      />
    </div>
  )
}

export function EventsTableView({
  events,
  loading,
  searchText,
}: {
  events: K8sEventItem[]
  loading: boolean
  searchText: string
}) {
  const [typeFilter, setTypeFilter] = useState<'all' | 'Warning' | 'Normal'>('all')

  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    return events.filter((event) => {
      if (typeFilter !== 'all' && event.type !== typeFilter) return false
      if (!keyword) return true
      return (
        event.reason.toLowerCase().includes(keyword) ||
        event.involved_name.toLowerCase().includes(keyword) ||
        event.message.toLowerCase().includes(keyword)
      )
    })
  }, [events, typeFilter, searchText])

  const columns: Column<K8sEventItem>[] = [
    {
      key: 'type',
      title: '级别',
      width: 90,
      render: (event) => (
        <Badge tone={event.type === 'Warning' ? 'orange' : 'gray'} size="small">
          {event.type}
        </Badge>
      ),
    },
    {
      key: 'reason',
      title: '原因',
      render: (event) => <span className="text-text-primary system-xs-semibold">{event.reason}</span>,
    },
    {
      key: 'object',
      title: '关联对象',
      render: (event) => (
        <span className="text-text-accent system-xs-medium">
          {event.involved_kind}/{event.involved_name}
        </span>
      ),
    },
    {
      key: 'message',
      title: '消息详情',
      render: (event) => <span className="text-text-secondary">{event.message}</span>,
    },
    {
      key: 'count',
      title: '次数',
      width: 64,
      render: (event) => <span className="tabular-nums">{event.count}</span>,
    },
    {
      key: 'lastTimestamp',
      title: '最近发生',
      width: 110,
      render: (event) => (
        <span className="tabular-nums text-text-tertiary">
          {event.last_timestamp ? formatRelative(event.last_timestamp) : '-'}
        </span>
      ),
    },
  ]

  return (
    <div className="flex flex-col gap-3 p-4">
      <SegmentedControl
        size="small"
        value={typeFilter}
        onChange={(value) => setTypeFilter(value as 'all' | 'Warning' | 'Normal')}
        options={[
          { value: 'all', label: `全部 (${events.length})` },
          { value: 'Warning', label: `Warning (${events.filter((item) => item.type === 'Warning').length})` },
          { value: 'Normal', label: `Normal (${events.filter((item) => item.type === 'Normal').length})` },
        ]}
      />
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(event) => `${event.name}-${event.last_timestamp}`}
        loading={loading}
        emptyText="暂无匹配的事件记录"
      />
    </div>
  )
}

export function AuditTableView({
  clusterId,
  auditLogs,
  loading,
  selectedId,
  searchText,
  onSelect,
}: {
  clusterId: number
  auditLogs: K8sAuditLogItem[]
  loading: boolean
  selectedId?: number
  searchText: string
  onSelect: (audit: K8sAuditLogItem) => void
}) {
  const openAuditDiffTab = useK8sDockStore((state) => state.openAuditDiffTab)

  const filtered = useMemo(() => {
    const keyword = searchText.trim().toLowerCase()
    if (!keyword) return auditLogs
    return auditLogs.filter(
      (log) =>
        log.action.toLowerCase().includes(keyword) ||
        log.operator_name.toLowerCase().includes(keyword) ||
        log.resource_name.toLowerCase().includes(keyword) ||
        log.summary.toLowerCase().includes(keyword),
    )
  }, [auditLogs, searchText])

  const columns: Column<K8sAuditLogItem>[] = [
    {
      key: 'time',
      title: '时间',
      width: 110,
      render: (log) => (
        <span className="tabular-nums text-text-tertiary">{formatRelative(log.created_at)}</span>
      ),
    },
    {
      key: 'status',
      title: '结果',
      width: 74,
      render: (log) => (
        <Badge tone={log.succeeded ? 'green' : 'red'} size="small">
          {log.succeeded ? '成功' : '失败'}
        </Badge>
      ),
    },
    {
      key: 'operator',
      title: '操作人',
      render: (log) => (
        <span className="inline-flex items-center gap-1.5 text-text-primary">
          {log.operator ? (
            <Avatar
              name={log.operator_name}
              src={log.operator_avatar_url}
              size={16}
              className="rounded-full"
            />
          ) : null}
          <span>{log.operator_name}</span>
        </span>
      ),
    },
    {
      key: 'source',
      title: '来源',
      render: (log) => (
        <Badge tone={log.source === 'workflow' ? 'accent' : log.source === 'mcp' ? 'violet' : 'gray'} size="small">
          {log.source}
          {log.task_id ? ` #${log.task_id}` : ''}
        </Badge>
      ),
    },
    {
      key: 'action',
      title: '动作',
      render: (log) => <span className="text-text-primary system-xs-semibold">{log.action}</span>,
    },
    {
      key: 'resource',
      title: '目标资源',
      render: (log) => (
        <span className="text-text-secondary">
          {log.namespace ? `${log.namespace} / ` : ''}
          {log.resource_kind} {log.resource_name}
        </span>
      ),
    },
    {
      key: 'summary',
      title: '变更摘要',
      render: (log) => <span className="text-text-secondary">{log.summary}</span>,
    },
    {
      key: 'diff',
      title: '快照',
      align: 'right',
      render: (log) =>
        log.before_snapshot || log.after_snapshot ? (
          <div onClick={(event) => event.stopPropagation()}>
            <Button size="small" variant="ghost" onClick={() => openAuditDiffTab(clusterId, log)}>
              查看 Diff
            </Button>
          </div>
        ) : null,
    },
  ]

  return (
    <div className="p-4">
      <DataTable
        columns={columns}
        rows={filtered}
        rowKey={(log) => log.id}
        loading={loading}
        emptyText="暂无运维审计记录"
        onRowClick={onSelect}
        rowClassName={(log) => (selectedId === log.id ? 'bg-state-accent-active' : undefined)}
      />
    </div>
  )
}
