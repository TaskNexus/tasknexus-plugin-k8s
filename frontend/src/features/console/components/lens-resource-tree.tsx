import { useState } from 'react'
import { Badge, IconButton, StatusDot, Tooltip, cn } from '@tasknexus/plugin-sdk'
import { EnvironmentBadge } from '@/features/console/components/k8s-primitives'
import type { K8sCluster } from '@/service/k8s-api'

export type LensResourceView =
  | 'overview'
  | 'nodes'
  | 'pods'
  | 'deployments'
  | 'statefulsets'
  | 'daemonsets'
  | 'jobs'
  | 'cronjobs'
  | 'configmaps'
  | 'secrets'
  | 'services'
  | 'ingresses'
  | 'events'
  | 'audit'

export type LensResourceCounts = {
  pods?: number
  abnormalPods?: number
  deployments?: number
  statefulsets?: number
  daemonsets?: number
  nodes?: number
  warningEvents?: number
  auditCount?: number
}

type TreeGroupKey = 'workloads' | 'config' | 'network'

type TreeItemSpec = {
  key: LensResourceView
  label: string
  icon: string
  count?: number
  countTone?: 'default' | 'error' | 'warning'
}

export function LensResourceTree({
  cluster,
  activeView,
  counts,
  collapsed,
  onToggleCollapse,
  onSelectView,
}: {
  cluster: K8sCluster
  activeView: LensResourceView
  counts: LensResourceCounts
  collapsed: boolean
  onToggleCollapse: () => void
  onSelectView: (view: LensResourceView) => void
}) {
  const [openGroups, setOpenGroups] = useState<Record<TreeGroupKey, boolean>>({
    workloads: true,
    config: true,
    network: true,
  })

  const toggleGroup = (group: TreeGroupKey) => {
    setOpenGroups((current) => ({ ...current, [group]: !current[group] }))
  }

  const workloadItems: TreeItemSpec[] = [
    {
      key: 'pods',
      label: 'Pods',
      icon: 'icon-[ri--apps-2-line]',
      count: counts.pods,
      countTone: (counts.abnormalPods ?? 0) > 0 ? 'error' : 'default',
    },
    {
      key: 'deployments',
      label: 'Deployments',
      icon: 'icon-[ri--stack-line]',
      count: counts.deployments,
    },
    {
      key: 'statefulsets',
      label: 'StatefulSets',
      icon: 'icon-[ri--database-2-line]',
      count: counts.statefulsets,
    },
    {
      key: 'daemonsets',
      label: 'DaemonSets',
      icon: 'icon-[ri--server-line]',
      count: counts.daemonsets,
    },
    { key: 'jobs', label: 'Jobs', icon: 'icon-[ri--play-circle-line]' },
    { key: 'cronjobs', label: 'CronJobs', icon: 'icon-[ri--time-line]' },
  ]

  const configItems: TreeItemSpec[] = [
    { key: 'configmaps', label: 'ConfigMaps', icon: 'icon-[ri--file-list-3-line]' },
    { key: 'secrets', label: 'Secrets', icon: 'icon-[ri--key-2-line]' },
  ]

  const networkItems: TreeItemSpec[] = [
    { key: 'services', label: 'Services', icon: 'icon-[ri--global-line]' },
    { key: 'ingresses', label: 'Ingresses', icon: 'icon-[ri--route-line]' },
  ]

  const renderCount = (count?: number, tone: 'default' | 'error' | 'warning' = 'default') => {
    if (count === undefined) {
      return null
    }
    return (
      <span
        className={cn(
          'ml-auto rounded px-1.5 py-0.5 tabular-nums system-2xs-semibold',
          tone === 'error'
            ? 'bg-badge-red-bg text-badge-red-text'
            : tone === 'warning'
              ? 'bg-badge-orange-bg text-badge-orange-text'
              : 'text-text-tertiary',
        )}
      >
        {count}
      </span>
    )
  }

  const renderLeafButton = (item: TreeItemSpec, indented = false) => {
    const active = activeView === item.key
    const button = (
      <button
        key={item.key}
        type="button"
        onClick={() => onSelectView(item.key)}
        className={cn(
          'flex items-center gap-2 rounded-lg text-left transition-colors',
          collapsed
            ? 'mx-auto size-8 justify-center'
            : indented
              ? 'h-7 w-full pl-7 pr-2 system-xs-medium'
              : 'h-8 w-full px-2 system-sm-medium',
          active
            ? 'glass-active system-xs-semibold'
            : 'text-components-menu-item-text hover:bg-components-menu-item-bg-hover hover:text-components-menu-item-text-hover',
        )}
      >
        {!indented || collapsed ? <span className={cn(item.icon, 'size-4 shrink-0')} /> : null}
        {!collapsed ? <span className="min-w-0 grow truncate">{item.label}</span> : null}
        {!collapsed ? renderCount(item.count, item.countTone) : null}
      </button>
    )

    if (!collapsed) {
      return button
    }
    return (
      <Tooltip key={item.key} content={item.label} side="right">
        {button}
      </Tooltip>
    )
  }

  const renderGroup = (
    groupKey: TreeGroupKey,
    label: string,
    icon: string,
    items: TreeItemSpec[],
  ) => {
    if (collapsed) {
      return (
        <div key={groupKey} className="flex flex-col gap-0.5 pt-1">
          {items.map((item) => renderLeafButton(item, true))}
        </div>
      )
    }
    const expanded = openGroups[groupKey]
    return (
      <div key={groupKey} className="mt-1 flex flex-col gap-0.5">
        <button
          type="button"
          onClick={() => toggleGroup(groupKey)}
          className="flex h-7 w-full items-center gap-2 rounded-lg px-2 text-text-primary transition-colors system-xs-semibold hover:bg-components-menu-item-bg-hover"
        >
          <span className={cn(icon, 'size-4 shrink-0 text-text-tertiary')} />
          <span className="min-w-0 grow truncate text-left">{label}</span>
          <span
            className={cn(
              'icon-[ri--arrow-down-s-line] size-3.5 shrink-0 text-text-tertiary transition-transform',
              !expanded && '-rotate-90',
            )}
          />
        </button>
        {expanded ? <div className="flex flex-col gap-0.5">{items.map((item) => renderLeafButton(item, true))}</div> : null}
      </div>
    )
  }

  const requireProdConfirm = cluster.environment === 'prod' && cluster.require_prod_confirm

  return (
    <aside
      aria-label="Kubernetes 资源导航"
      className={cn(
        'hidden shrink-0 flex-col border-r border-divider-regular bg-background-section transition-[width] duration-150 pc:flex',
        collapsed ? 'w-[52px]' : 'w-[216px]',
      )}
    >
      <div
        className={cn(
          'flex shrink-0 items-center border-b border-divider-regular',
          collapsed ? 'justify-center px-2 py-2.5' : 'justify-between gap-2 px-3 py-2.5',
        )}
      >
        {!collapsed ? (
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-text-primary system-sm-semibold">{cluster.name}</span>
              <EnvironmentBadge environment={cluster.environment} />
            </div>
            <div className="mt-0.5 flex items-center gap-1.5 text-text-tertiary system-2xs-regular tabular-nums">
              <StatusDot tone={cluster.enabled && cluster.last_version ? 'success' : 'disabled'} />
              <span className="truncate">
                {cluster.last_version || cluster.slug}
                {cluster.last_node_count > 0 ? ` · ${cluster.last_node_count} Nodes` : ''}
                {cluster.last_latency_ms !== null ? ` · ${cluster.last_latency_ms}ms` : ''}
              </span>
            </div>
          </div>
        ) : null}
        <IconButton
          icon={collapsed ? 'icon-[ri--sidebar-unfold-line]' : 'icon-[ri--sidebar-fold-line]'}
          label={collapsed ? '展开资源树' : '折叠资源树'}
          onClick={onToggleCollapse}
        />
      </div>

      <nav className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto px-2 py-2">
        {renderLeafButton({
          key: 'overview',
          label: '集群总览',
          icon: 'icon-[ri--pulse-line]',
        })}
        {renderLeafButton({
          key: 'nodes',
          label: 'Nodes 节点',
          icon: 'icon-[ri--cpu-line]',
          count: counts.nodes,
        })}

        {renderGroup('workloads', 'Workloads 工作负载', 'icon-[ri--stack-line]', workloadItems)}
        {renderGroup('config', 'Config 配置与密钥', 'icon-[ri--key-2-line]', configItems)}
        {renderGroup('network', 'Network 服务与网络', 'icon-[ri--global-line]', networkItems)}

        <div className="my-1.5 h-px bg-divider-subtle" />

        {renderLeafButton({
          key: 'events',
          label: 'Events 事件',
          icon: 'icon-[ri--alarm-warning-line]',
          count: counts.warningEvents,
          countTone: (counts.warningEvents ?? 0) > 0 ? 'warning' : 'default',
        })}
        {renderLeafButton({
          key: 'audit',
          label: 'Audit 运维审计',
          icon: 'icon-[ri--history-line]',
          count: counts.auditCount,
        })}
      </nav>

      {!collapsed ? (
        <div className="flex shrink-0 items-center justify-between border-t border-divider-regular px-3 py-2 text-text-tertiary system-2xs-regular">
          <span className="inline-flex items-center gap-1.5">
            <span className="icon-[ri--shield-check-line] size-3.5" />
            <span>生产二次确认</span>
          </span>
          <Badge tone={requireProdConfirm ? 'green' : 'gray'} size="small">
            {requireProdConfirm ? 'ON' : 'OFF'}
          </Badge>
        </div>
      ) : null}
    </aside>
  )
}

export function MobileLensResourceNav({
  activeView,
  onSelectView,
}: {
  activeView: LensResourceView
  onSelectView: (view: LensResourceView) => void
}) {
  const items: Array<{ key: LensResourceView; label: string }> = [
    { key: 'overview', label: '总览' },
    { key: 'deployments', label: 'Deployments' },
    { key: 'pods', label: 'Pods' },
    { key: 'statefulsets', label: 'StatefulSets' },
    { key: 'daemonsets', label: 'DaemonSets' },
    { key: 'jobs', label: 'Jobs' },
    { key: 'cronjobs', label: 'CronJobs' },
    { key: 'configmaps', label: 'ConfigMaps' },
    { key: 'secrets', label: 'Secrets' },
    { key: 'services', label: 'Services' },
    { key: 'ingresses', label: 'Ingresses' },
    { key: 'nodes', label: 'Nodes' },
    { key: 'events', label: 'Events' },
    { key: 'audit', label: '审计' },
  ]

  return (
    <div className="flex gap-1 overflow-x-auto border-b border-divider-regular bg-background-section px-3 py-1.5 scrollbar-none pc:hidden">
      {items.map((item) => (
        <button
          key={item.key}
          type="button"
          onClick={() => onSelectView(item.key)}
          className={cn(
            'shrink-0 rounded-lg px-2.5 py-1 transition-colors system-xs-medium',
            activeView === item.key
              ? 'glass-active system-xs-semibold'
              : 'text-text-tertiary hover:bg-state-base-hover',
          )}
        >
          {item.label}
        </button>
      ))}
    </div>
  )
}
