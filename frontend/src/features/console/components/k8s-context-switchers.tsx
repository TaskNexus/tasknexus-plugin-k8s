import { useMemo, useState } from 'react'
import {
  Badge,
  Popover,
  SearchInput,
  StatusDot,
  cn,
  type StatusDotTone,
} from '@tasknexus/plugin-sdk'
import { ClusterMonogramAvatar, EnvironmentBadge } from '@/features/console/components/k8s-primitives'
import type { K8sCluster } from '@/service/k8s-api'

function clusterStatusTone(cluster: K8sCluster): StatusDotTone {
  if (!cluster.enabled) {
    return 'disabled'
  }
  if (cluster.last_version) {
    return 'success'
  }
  if (cluster.last_checked_at) {
    return 'error'
  }
  return 'warning'
}

function clusterMetaSummary(cluster: K8sCluster): string {
  const parts = [cluster.last_version || cluster.slug]
  if (cluster.last_node_count > 0) {
    parts.push(`${cluster.last_node_count} Nodes`)
  }
  if (cluster.last_latency_ms !== null) {
    parts.push(`${cluster.last_latency_ms}ms`)
  }
  return parts.join(' · ')
}

export function K8sClusterSwitcher({
  clusters,
  activeCluster,
  collapsed,
  canManage,
  onSelectCluster,
  onOpenSettings,
}: {
  clusters: K8sCluster[]
  activeCluster: K8sCluster
  collapsed: boolean
  canManage: boolean
  onSelectCluster: (clusterId: number) => void
  onOpenSettings: () => void
}) {
  const [keyword, setKeyword] = useState('')

  const filteredClusters = useMemo(() => {
    const query = keyword.trim().toLowerCase()
    if (!query) {
      return clusters
    }
    return clusters.filter(
      (cluster) =>
        cluster.name.toLowerCase().includes(query) ||
        cluster.slug.toLowerCase().includes(query) ||
        cluster.environment.toLowerCase().includes(query),
    )
  }, [clusters, keyword])

  const activeSummary = clusterMetaSummary(activeCluster)

  const trigger = collapsed ? (
    <button
      type="button"
      title={`${activeCluster.name} · ${activeSummary}`}
      aria-label={`切换集群：${activeCluster.name}`}
      className="flex size-9 items-center justify-center rounded-[10px] outline-none transition-colors hover:bg-state-base-hover focus-visible:ring-2 focus-visible:ring-state-accent-solid data-[popup-open]:bg-state-base-hover"
    >
      <ClusterMonogramAvatar cluster={activeCluster} size="sm" />
    </button>
  ) : (
    <button
      type="button"
      aria-label={`切换集群：${activeCluster.name}`}
      className="flex w-full flex-col gap-1 rounded-[10px] border-[0.5px] border-divider-regular bg-background-section px-2 py-1.5 text-left outline-none transition-colors hover:bg-state-base-hover focus-visible:ring-2 focus-visible:ring-state-accent-solid data-[popup-open]:border-state-accent-solid data-[popup-open]:bg-state-accent-hover"
    >
      <div className="flex min-w-0 items-center gap-1.5">
        <ClusterMonogramAvatar cluster={activeCluster} size="xs" />
        <span className="min-w-0 flex-1 truncate text-text-primary system-sm-semibold">
          {activeCluster.name}
        </span>
        <EnvironmentBadge environment={activeCluster.environment} />
        <span className="icon-[ri--expand-up-down-line] size-3.5 shrink-0 text-text-tertiary" />
      </div>
      <div className="flex min-w-0 items-center gap-1.5 pl-0.5 text-text-tertiary system-2xs-regular tabular-nums">
        <StatusDot tone={clusterStatusTone(activeCluster)} size="sm" />
        <span className="truncate">{activeSummary}</span>
      </div>
    </button>
  )

  return (
    <Popover
      align="start"
      side={collapsed ? 'right' : 'bottom'}
      sideOffset={collapsed ? 10 : 6}
      className="w-[304px] overflow-hidden p-0"
      onOpenChange={(open) => {
        if (!open) {
          setKeyword('')
        }
      }}
      trigger={trigger}
    >
      {(close) => (
        <div className="flex flex-col">
          <div className="border-b border-divider-subtle p-2">
            <SearchInput
              size="small"
              value={keyword}
              onChange={setKeyword}
              placeholder="搜索集群名称、标识或环境..."
            />
          </div>
          <div className="flex max-h-72 flex-col gap-0.5 overflow-y-auto p-1.5">
            {filteredClusters.length === 0 ? (
              <div className="px-3 py-4 text-center text-text-tertiary system-xs-regular">
                未找到匹配的集群
              </div>
            ) : (
              filteredClusters.map((cluster) => {
                const selected = cluster.id === activeCluster.id
                return (
                  <button
                    key={cluster.id}
                    type="button"
                    onClick={() => {
                      onSelectCluster(cluster.id)
                      close()
                    }}
                    className={cn(
                      'flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left transition-colors',
                      selected ? 'bg-state-accent-active' : 'hover:bg-state-base-hover',
                    )}
                  >
                    <ClusterMonogramAvatar cluster={cluster} size="xs" />
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span className="truncate text-text-primary system-xs-semibold">
                          {cluster.name}
                        </span>
                        <EnvironmentBadge environment={cluster.environment} />
                        {!cluster.enabled ? (
                          <Badge tone="gray" size="small">
                            已停用
                          </Badge>
                        ) : null}
                      </div>
                      <div className="mt-0.5 truncate text-text-tertiary system-2xs-regular tabular-nums">
                        {clusterMetaSummary(cluster)}
                      </div>
                    </div>
                    {selected ? (
                      <span className="icon-[ri--check-line] size-4 shrink-0 text-text-accent" />
                    ) : null}
                  </button>
                )
              })
            )}
          </div>
          {canManage ? (
            <div className="border-t border-divider-subtle bg-components-panel-bg-alt/60 p-1.5">
              <button
                type="button"
                onClick={() => {
                  close()
                  onOpenSettings()
                }}
                className="flex h-7 w-full items-center gap-1.5 rounded-lg px-2 text-text-accent transition-colors system-xs-medium hover:bg-state-accent-hover"
              >
                <span className="icon-[ri--add-line] size-4 shrink-0" />
                <span>接入与管理集群</span>
              </button>
            </div>
          ) : null}
        </div>
      )}
    </Popover>
  )
}

export function K8sNamespaceSwitcher({
  namespaces,
  selectedNamespace,
  clusterScoped = false,
  collapsed,
  onSelectNamespace,
}: {
  namespaces: string[]
  selectedNamespace: string
  clusterScoped?: boolean
  collapsed: boolean
  onSelectNamespace: (namespace: string) => void
}) {
  const [keyword, setKeyword] = useState('')

  const availableNamespaces = useMemo(() => {
    if (namespaces.includes(selectedNamespace)) {
      return namespaces
    }
    return [selectedNamespace, ...namespaces]
  }, [namespaces, selectedNamespace])

  const filteredNamespaces = useMemo(() => {
    const query = keyword.trim().toLowerCase()
    if (!query) {
      return availableNamespaces
    }
    return availableNamespaces.filter((namespace) => namespace.toLowerCase().includes(query))
  }, [availableNamespaces, keyword])

  const trigger = collapsed ? (
    <button
      type="button"
      title={`命名空间：${selectedNamespace}`}
      aria-label={`切换命名空间：${selectedNamespace}`}
      className="flex h-[30px] w-10 items-center justify-center rounded-lg border-[0.5px] border-divider-subtle bg-components-input-bg-normal text-text-secondary outline-none transition-colors hover:border-divider-regular hover:bg-state-base-hover hover:text-text-primary focus-visible:ring-2 focus-visible:ring-state-accent-solid data-[popup-open]:border-state-accent-solid data-[popup-open]:text-text-accent"
    >
      <span className="icon-[ri--folders-line] size-[15px]" />
    </button>
  ) : (
    <button
      type="button"
      aria-label={`切换命名空间：${selectedNamespace}`}
      className={cn(
        'flex h-7 w-full items-center gap-1.5 rounded-lg border-[0.5px] border-divider-subtle bg-components-input-bg-normal px-2 text-left outline-none transition-colors hover:border-divider-regular hover:bg-components-input-bg-hover focus-visible:ring-2 focus-visible:ring-state-accent-solid data-[popup-open]:border-state-accent-solid',
        clusterScoped && 'opacity-75',
      )}
    >
      <span className="icon-[ri--folders-line] size-3.5 shrink-0 text-text-tertiary" />
      <span className="shrink-0 rounded border-[0.5px] border-divider-regular bg-components-panel-bg px-1 py-px text-text-tertiary system-2xs-semibold-uppercase">
        NS
      </span>
      <span className="min-w-0 flex-1 truncate text-text-primary system-xs-medium">
        {selectedNamespace}
      </span>
      <span className="icon-[ri--expand-up-down-line] size-3 shrink-0 text-text-tertiary" />
    </button>
  )

  return (
    <Popover
      align="start"
      side={collapsed ? 'right' : 'bottom'}
      sideOffset={collapsed ? 10 : 6}
      className="w-[248px] overflow-hidden p-0"
      onOpenChange={(open) => {
        if (!open) {
          setKeyword('')
        }
      }}
      trigger={trigger}
    >
      {(close) => (
        <div className="flex flex-col">
          <div className="border-b border-divider-subtle p-2">
            <SearchInput
              size="small"
              value={keyword}
              onChange={setKeyword}
              placeholder={`筛选命名空间 (${availableNamespaces.length})...`}
            />
          </div>
          <div className="flex max-h-64 flex-col gap-0.5 overflow-y-auto p-1.5">
            {filteredNamespaces.length === 0 ? (
              <div className="px-3 py-4 text-center text-text-tertiary system-xs-regular">
                未找到匹配的命名空间
              </div>
            ) : (
              filteredNamespaces.map((namespace) => {
                const selected = namespace === selectedNamespace
                return (
                  <button
                    key={namespace}
                    type="button"
                    onClick={() => {
                      onSelectNamespace(namespace)
                      close()
                    }}
                    className={cn(
                      'flex h-7 w-full items-center gap-2 rounded-lg px-2 text-left transition-colors system-xs-medium',
                      selected
                        ? 'bg-state-accent-active text-text-accent system-xs-semibold'
                        : 'text-text-secondary hover:bg-state-base-hover hover:text-text-primary',
                    )}
                  >
                    <span className="icon-[ri--folders-line] size-3.5 shrink-0 text-text-tertiary" />
                    <span className="min-w-0 flex-1 truncate">{namespace}</span>
                    {selected ? (
                      <span className="icon-[ri--check-line] size-3.5 shrink-0 text-text-accent" />
                    ) : null}
                  </button>
                )
              })
            )}
          </div>
        </div>
      )}
    </Popover>
  )
}
