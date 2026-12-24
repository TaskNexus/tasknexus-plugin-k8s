import { useNavigate } from 'react-router'
import { IconButton, Tooltip, buildPluginConfigPath, cn } from '@tasknexus/plugin-sdk'
import { ClusterMonogramAvatar } from '@/features/console/components/k8s-primitives'
import type { K8sCluster } from '@/service/k8s-api'

export function LensClusterHotbar({
  clusters,
  selectedClusterId,
  canManage,
  onSelectCluster,
}: {
  clusters: K8sCluster[]
  selectedClusterId: number | null
  canManage: boolean
  onSelectCluster: (clusterId: number) => void
}) {
  const navigate = useNavigate()

  return (
    <aside
      aria-label="集群切换栏"
      className="hidden w-[54px] shrink-0 flex-col items-center gap-2.5 border-r border-divider-regular bg-background-section-burn py-2.5 pc:flex"
    >
      <div className="flex flex-1 flex-col items-center gap-2.5 overflow-y-auto px-1 scrollbar-none">
        {clusters.map((cluster) => {
          const active = cluster.id === selectedClusterId
          const tooltipContent = (
            <div className="flex flex-col gap-0.5">
              <span className="system-xs-semibold">{cluster.name}</span>
              <span className="opacity-80 system-2xs-regular tabular-nums">
                {cluster.environment ? `${cluster.environment.toUpperCase()} · ` : ''}
                {cluster.last_version || cluster.slug}
                {cluster.last_latency_ms !== null ? ` · ${cluster.last_latency_ms}ms` : ''}
              </span>
            </div>
          )
          return (
            <Tooltip key={cluster.id} content={tooltipContent} side="right">
              <button
                type="button"
                aria-label={cluster.name}
                aria-pressed={active}
                onClick={() => onSelectCluster(cluster.id)}
                className={cn(
                  'rounded-xl p-0.5 transition-transform hover:scale-[1.03] focus-ring',
                  active && 'scale-[1.02]',
                )}
              >
                <ClusterMonogramAvatar cluster={cluster} active={active} />
              </button>
            </Tooltip>
          )
        })}

        {canManage ? (
          <>
            <div className="my-0.5 h-px w-6 bg-divider-regular" />
            <Tooltip content="接入与管理集群" side="right">
              <button
                type="button"
                aria-label="接入与管理集群"
                onClick={() => navigate(buildPluginConfigPath('k8s'))}
                className="flex size-9 items-center justify-center rounded-[10px] border border-dashed border-divider-deep text-text-tertiary transition-colors hover:border-state-accent-solid hover:bg-state-accent-hover hover:text-text-accent"
              >
                <span className="icon-[ri--add-line] size-4" />
              </button>
            </Tooltip>
          </>
        ) : null}
      </div>

      {canManage ? (
        <Tooltip content="Kubernetes 插件设置" side="right">
          <IconButton
            icon="icon-[ri--settings-3-line]"
            label="Kubernetes 插件设置"
            onClick={() => navigate(buildPluginConfigPath('k8s'))}
          />
        </Tooltip>
      ) : null}
    </aside>
  )
}
