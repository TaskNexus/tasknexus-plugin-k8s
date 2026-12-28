import { useState } from 'react'
import { useNavigate } from 'react-router'
import { IconButton, Tooltip, buildPluginConfigPath, cn } from '@tasknexus/plugin-sdk'
import {
  K8sClusterSwitcher,
  K8sNamespaceSwitcher,
} from '@/features/console/components/k8s-context-switchers'
import type { K8sCluster } from '@/service/k8s-api'

export type K8sResourceView =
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

export type K8sResourceCounts = {
  pods?: number
  abnormalPods?: number
  deployments?: number
  statefulsets?: number
  daemonsets?: number
  nodes?: number
  warningEvents?: number
  auditCount?: number
}

type ResourceGroupKey = 'workloads' | 'config' | 'network' | 'observability'

type ResourceItemSpec = {
  key: K8sResourceView
  label: string
  icon: string
  activeIcon: string
  count?: number
  countTone?: 'default' | 'error' | 'warning'
  tooltipDetail?: string
}

const ACTIVE_ROW_CLASS =
  'relative bg-state-accent-active text-text-accent shadow-[inset_0_0_0_0.75px_var(--color-divider-accent)] before:absolute before:bottom-1.5 before:left-0 before:top-1.5 before:w-[3px] before:rounded-r-full before:bg-state-accent-solid'

export function K8sSidebar({
  clusters,
  activeCluster,
  namespaces,
  selectedNamespace,
  activeView,
  counts,
  collapsed,
  canManage,
  onToggleCollapse,
  onSelectCluster,
  onSelectNamespace,
  onSelectView,
}: {
  clusters: K8sCluster[]
  activeCluster: K8sCluster
  namespaces: string[]
  selectedNamespace: string
  activeView: K8sResourceView
  counts: K8sResourceCounts
  collapsed: boolean
  canManage: boolean
  onToggleCollapse: () => void
  onSelectCluster: (clusterId: number) => void
  onSelectNamespace: (namespace: string) => void
  onSelectView: (view: K8sResourceView) => void
}) {
  const navigate = useNavigate()
  const [openGroups, setOpenGroups] = useState<Record<ResourceGroupKey, boolean>>({
    workloads: true,
    config: true,
    network: true,
    observability: true,
  })

  const toggleGroup = (group: ResourceGroupKey) => {
    setOpenGroups((current) => ({ ...current, [group]: !current[group] }))
  }

  const openSettings = () => {
    navigate(buildPluginConfigPath('k8s'))
  }

  const abnormalPods = counts.abnormalPods ?? 0
  const warningEvents = counts.warningEvents ?? 0

  const coreItems: ResourceItemSpec[] = [
    {
      key: 'overview',
      label: '集群总览',
      icon: 'icon-[ri--pulse-line]',
      activeIcon: 'icon-[ri--pulse-line]',
    },
    {
      key: 'nodes',
      label: 'Nodes',
      icon: 'icon-[ri--cpu-line]',
      activeIcon: 'icon-[ri--cpu-fill]',
      count: counts.nodes,
    },
  ]

  const workloadItems: ResourceItemSpec[] = [
    {
      key: 'pods',
      label: 'Pods',
      icon: 'icon-[ri--box-3-line]',
      activeIcon: 'icon-[ri--box-3-fill]',
      count: counts.pods,
      countTone: abnormalPods > 0 ? 'error' : 'default',
      tooltipDetail: abnormalPods > 0 ? `${counts.pods ?? 0} · ${abnormalPods} 异常` : undefined,
    },
    {
      key: 'deployments',
      label: 'Deployments',
      icon: 'icon-[ri--stack-line]',
      activeIcon: 'icon-[ri--stack-fill]',
      count: counts.deployments,
    },
    {
      key: 'statefulsets',
      label: 'StatefulSets',
      icon: 'icon-[ri--database-2-line]',
      activeIcon: 'icon-[ri--database-2-fill]',
      count: counts.statefulsets,
    },
    {
      key: 'daemonsets',
      label: 'DaemonSets',
      icon: 'icon-[ri--server-line]',
      activeIcon: 'icon-[ri--server-fill]',
      count: counts.daemonsets,
    },
    {
      key: 'jobs',
      label: 'Jobs',
      icon: 'icon-[ri--play-circle-line]',
      activeIcon: 'icon-[ri--play-circle-fill]',
    },
    {
      key: 'cronjobs',
      label: 'CronJobs',
      icon: 'icon-[ri--time-line]',
      activeIcon: 'icon-[ri--time-fill]',
    },
  ]

  const configItems: ResourceItemSpec[] = [
    {
      key: 'configmaps',
      label: 'ConfigMaps',
      icon: 'icon-[ri--file-list-3-line]',
      activeIcon: 'icon-[ri--file-list-3-fill]',
    },
    {
      key: 'secrets',
      label: 'Secrets',
      icon: 'icon-[ri--key-2-line]',
      activeIcon: 'icon-[ri--key-2-fill]',
    },
  ]

  const networkItems: ResourceItemSpec[] = [
    {
      key: 'services',
      label: 'Services',
      icon: 'icon-[ri--global-line]',
      activeIcon: 'icon-[ri--global-fill]',
    },
    {
      key: 'ingresses',
      label: 'Ingresses',
      icon: 'icon-[ri--route-line]',
      activeIcon: 'icon-[ri--route-fill]',
    },
  ]

  const observabilityItems: ResourceItemSpec[] = [
    {
      key: 'events',
      label: 'Events',
      icon: 'icon-[ri--alarm-warning-line]',
      activeIcon: 'icon-[ri--alarm-warning-fill]',
      count: counts.warningEvents,
      countTone: warningEvents > 0 ? 'warning' : 'default',
      tooltipDetail: warningEvents > 0 ? `${warningEvents} Warning` : undefined,
    },
    {
      key: 'audit',
      label: '运维审计',
      icon: 'icon-[ri--history-line]',
      activeIcon: 'icon-[ri--history-line]',
      count: counts.auditCount,
    },
  ]

  const renderCount = (count?: number, tone: 'default' | 'error' | 'warning' = 'default') => {
    if (count === undefined) {
      return null
    }
    if (tone === 'error') {
      return (
        <span className="ml-auto inline-flex items-center gap-1 rounded-full bg-badge-red-bg px-1.5 py-0.5 text-badge-red-text tabular-nums system-2xs-semibold">
          <span aria-hidden className="size-1.5 rounded-full bg-state-destructive-solid" />
          <span>{count}</span>
        </span>
      )
    }
    return (
      <span
        className={cn(
          'ml-auto rounded-full px-1.5 py-0.5 tabular-nums system-2xs-semibold',
          tone === 'warning'
            ? 'bg-badge-orange-bg text-badge-orange-text'
            : 'text-text-tertiary',
        )}
      >
        {count}
      </span>
    )
  }

  const renderItem = (item: ResourceItemSpec) => {
    const active = activeView === item.key
    const iconClass = active ? item.activeIcon : item.icon
    const showAlertDot = collapsed && (item.countTone === 'error' || item.countTone === 'warning')
    const tooltipContent = item.tooltipDetail
      ? `${item.label} · ${item.tooltipDetail}`
      : item.count !== undefined
        ? `${item.label} · ${item.count}`
        : item.label

    const button = (
      <button
        key={item.key}
        type="button"
        aria-current={active ? 'page' : undefined}
        aria-label={collapsed ? item.label : undefined}
        onClick={() => onSelectView(item.key)}
        className={cn(
          'flex items-center gap-2 text-left outline-none transition-colors focus-visible:ring-2 focus-visible:ring-state-accent-solid',
          collapsed
            ? 'relative h-[30px] w-10 justify-center rounded-lg'
            : 'h-7 w-full rounded-[7.5px] px-2 system-xs-medium',
          active
            ? cn(ACTIVE_ROW_CLASS, !collapsed && 'system-xs-semibold')
            : 'text-components-menu-item-text hover:bg-state-base-hover hover:text-components-menu-item-text-hover',
        )}
      >
        <span className={cn(iconClass, collapsed ? 'size-[18px]' : 'size-[15px]', 'shrink-0')} />
        {!collapsed ? <span className="min-w-0 flex-1 truncate">{item.label}</span> : null}
        {!collapsed ? renderCount(item.count, item.countTone) : null}
        {showAlertDot ? (
          <span
            aria-hidden
            data-testid={`k8s-nav-alert-${item.key}`}
            className={cn(
              'absolute right-[7px] top-[4px] size-1.5 rounded-full border border-components-panel-bg',
              item.countTone === 'error' ? 'bg-state-destructive-solid' : 'bg-state-warning-solid',
            )}
          />
        ) : null}
      </button>
    )

    if (!collapsed) {
      return button
    }
    return (
      <Tooltip key={item.key} content={tooltipContent} side="right">
        {button}
      </Tooltip>
    )
  }

  const renderGroup = (groupKey: ResourceGroupKey, label: string, items: ResourceItemSpec[]) => {
    if (collapsed) {
      return (
        <div key={groupKey} className="flex flex-col items-center gap-0.5">
          <div className="my-0.5 h-px w-6 bg-divider-regular" />
          {items.map((item) => renderItem(item))}
        </div>
      )
    }
    const expanded = openGroups[groupKey]
    const hasActiveItem = items.some((item) => item.key === activeView)
    return (
      <div key={groupKey} className="flex flex-col gap-0.5">
        <button
          type="button"
          aria-expanded={expanded}
          onClick={() => toggleGroup(groupKey)}
          className="group/section flex items-center justify-between gap-2 rounded-md px-2 py-0.5 text-text-tertiary outline-none transition-colors system-2xs-semibold hover:text-text-secondary focus-visible:ring-2 focus-visible:ring-state-accent-solid"
        >
          <span className="flex min-w-0 items-center gap-1.5">
            <span className="truncate">{label}</span>
            {!expanded && hasActiveItem ? (
              <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-state-accent-solid" />
            ) : null}
          </span>
          <span
            className={cn(
              'icon-[ri--arrow-down-s-line] size-3.5 shrink-0 text-text-quaternary transition-transform duration-150 group-hover/section:text-text-tertiary',
              !expanded && '-rotate-90',
            )}
          />
        </button>
        {expanded ? (
          <div className="flex flex-col gap-0.5">{items.map((item) => renderItem(item))}</div>
        ) : null}
      </div>
    )
  }

  const requireProdConfirm =
    activeCluster.environment === 'prod' && activeCluster.require_prod_confirm
  const showFooter = collapsed ? canManage : requireProdConfirm || canManage

  return (
    <aside
      aria-label="Kubernetes 资源导航"
      className={cn(
        'hidden h-full shrink-0 p-2 pr-0 transition-[width] duration-200 pc:block',
        collapsed ? 'w-[72px]' : 'w-[248px]',
      )}
    >
      <div className="flex h-full w-full flex-col overflow-hidden rounded-2xl border-[0.5px] border-components-panel-border bg-components-panel-bg shadow-xs">
        {collapsed ? (
          <div className="flex shrink-0 flex-col items-center gap-1.5 px-2 pb-1.5 pt-2.5">
            <Tooltip content="展开集群导航" side="right">
              <IconButton
                size="lg"
                icon="icon-[ri--sidebar-unfold-line]"
                label="展开集群导航"
                onClick={onToggleCollapse}
              />
            </Tooltip>
            <K8sClusterSwitcher
              clusters={clusters}
              activeCluster={activeCluster}
              collapsed
              canManage={canManage}
              onSelectCluster={onSelectCluster}
              onOpenSettings={openSettings}
            />
            <K8sNamespaceSwitcher
              namespaces={namespaces}
              selectedNamespace={selectedNamespace}
              clusterScoped={activeView === 'nodes'}
              collapsed
              onSelectNamespace={onSelectNamespace}
            />
            <div className="mt-0.5 h-px w-6 bg-divider-regular" />
          </div>
        ) : (
          <>
            <div className="flex shrink-0 items-center justify-between gap-2 pb-1 pl-3 pr-2.5 pt-2.5">
              <div className="flex min-w-0 items-center gap-1.5">
                <span className="flex size-5 shrink-0 items-center justify-center rounded-md bg-badge-accent-bg text-text-accent">
                  <span className="icon-[ri--ship-2-fill] size-3.5" />
                </span>
                <span className="truncate text-text-primary system-sm-semibold">Kubernetes</span>
                <span className="shrink-0 rounded-full bg-badge-gray-bg px-1.5 py-0.5 text-text-tertiary tabular-nums system-2xs-medium">
                  {clusters.length} 集群
                </span>
              </div>
              <IconButton
                icon="icon-[ri--sidebar-fold-line]"
                label="折叠集群导航"
                onClick={onToggleCollapse}
              />
            </div>

            <div className="flex shrink-0 flex-col gap-1.5 border-b border-divider-subtle px-2.5 pb-2 pt-0.5">
              <K8sClusterSwitcher
                clusters={clusters}
                activeCluster={activeCluster}
                collapsed={false}
                canManage={canManage}
                onSelectCluster={onSelectCluster}
                onOpenSettings={openSettings}
              />
              <K8sNamespaceSwitcher
                namespaces={namespaces}
                selectedNamespace={selectedNamespace}
                clusterScoped={activeView === 'nodes'}
                collapsed={false}
                onSelectNamespace={onSelectNamespace}
              />
            </div>
          </>
        )}

        <nav
          className={cn(
            'flex min-h-0 flex-1 flex-col overflow-y-auto scrollbar-none',
            collapsed ? 'items-center gap-0.5 px-2 py-1' : 'gap-1.5 px-2 py-1.5',
          )}
        >
          <div className={cn('flex flex-col gap-0.5', collapsed && 'items-center')}>
            {coreItems.map((item) => renderItem(item))}
          </div>

          {renderGroup('workloads', '工作负载', workloadItems)}
          {renderGroup('config', '配置与密钥', configItems)}
          {renderGroup('network', '服务与网络', networkItems)}
          {renderGroup('observability', '观测与审计', observabilityItems)}
        </nav>

        {showFooter ? (
          <div
            className={cn(
              'shrink-0 border-t border-divider-subtle bg-components-panel-bg-alt/60',
              collapsed ? 'flex justify-center px-2 py-2' : 'flex flex-col gap-1.5 px-2 py-1.5',
            )}
          >
            {!collapsed && requireProdConfirm ? (
              <div className="flex items-center justify-between rounded-[7px] bg-badge-red-bg px-2 py-1 text-badge-red-text system-2xs-semibold">
                <span className="inline-flex items-center gap-1.5">
                  <span className="icon-[ri--shield-check-fill] size-3.5 shrink-0" />
                  <span>生产二次确认保护</span>
                </span>
                <span>ON</span>
              </div>
            ) : null}

            {canManage ? (
              collapsed ? (
                <Tooltip content="集群与授权管理" side="right">
                  <IconButton
                    size="lg"
                    icon="icon-[ri--settings-3-line]"
                    label="集群与授权管理"
                    onClick={openSettings}
                  />
                </Tooltip>
              ) : (
                <button
                  type="button"
                  onClick={openSettings}
                  className="flex h-7 w-full items-center gap-2 rounded-[7.5px] px-2 text-text-secondary transition-colors system-xs-medium hover:bg-state-base-hover hover:text-text-primary"
                >
                  <span className="icon-[ri--settings-3-line] size-[15px] shrink-0 text-text-tertiary" />
                  <span className="min-w-0 flex-1 truncate text-left">集群与授权管理</span>
                  <span className="icon-[ri--arrow-right-s-line] size-3.5 shrink-0 text-text-quaternary" />
                </button>
              )
            ) : null}
          </div>
        ) : null}
      </div>
    </aside>
  )
}

export function MobileK8sResourceNav({
  activeView,
  onSelectView,
}: {
  activeView: K8sResourceView
  onSelectView: (view: K8sResourceView) => void
}) {
  const items: Array<{ key: K8sResourceView; label: string }> = [
    { key: 'overview', label: '集群总览' },
    { key: 'nodes', label: 'Nodes' },
    { key: 'pods', label: 'Pods' },
    { key: 'deployments', label: 'Deployments' },
    { key: 'statefulsets', label: 'StatefulSets' },
    { key: 'daemonsets', label: 'DaemonSets' },
    { key: 'jobs', label: 'Jobs' },
    { key: 'cronjobs', label: 'CronJobs' },
    { key: 'configmaps', label: 'ConfigMaps' },
    { key: 'secrets', label: 'Secrets' },
    { key: 'services', label: 'Services' },
    { key: 'ingresses', label: 'Ingresses' },
    { key: 'events', label: 'Events' },
    { key: 'audit', label: '运维审计' },
  ]

  return (
    <div className="flex gap-1 overflow-x-auto border-b border-divider-regular bg-components-panel-bg px-3 py-1.5 scrollbar-none pc:hidden">
      {items.map((item) => (
        <button
          key={item.key}
          type="button"
          onClick={() => onSelectView(item.key)}
          className={cn(
            'shrink-0 rounded-lg px-2.5 py-1 transition-colors system-xs-medium',
            activeView === item.key
              ? 'bg-state-accent-active text-text-accent system-xs-semibold'
              : 'text-text-tertiary hover:bg-state-base-hover',
          )}
        >
          {item.label}
        </button>
      ))}
    </div>
  )
}
