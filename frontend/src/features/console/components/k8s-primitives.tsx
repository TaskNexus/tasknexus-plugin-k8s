import type { ReactNode } from 'react'
import { Badge, StatusDot, cn, copyToClipboard, toast, type BadgeTone } from '@tasknexus/plugin-sdk'
import type { K8sCluster, K8sEnvironment, K8sWorkload } from '@/service/k8s-api'

export const ENV_BADGE_TONE: Record<Exclude<K8sEnvironment, ''>, BadgeTone> = {
  prod: 'red',
  staging: 'orange',
  test: 'blue',
  dev: 'gray',
}

const CLUSTER_GRADIENTS: Record<K8sEnvironment, string> = {
  prod: 'from-[#dc2626] to-[#ef4444]',
  staging: 'from-[#d97706] to-[#f59e0b]',
  test: 'from-[#0284c7] to-[#38bdf8]',
  dev: 'from-[#4f46e5] to-[#6366f1]',
  '': 'from-[#475569] to-[#64748b]',
}

export function clusterMonogram(cluster: Pick<K8sCluster, 'name' | 'slug'>): string {
  const source = cluster.slug.replace(/[^a-zA-Z0-9]/g, '') || cluster.name.trim()
  return source.slice(0, 2).toUpperCase() || 'K8'
}

export function EnvironmentBadge({
  environment,
  className,
}: {
  environment: K8sEnvironment
  className?: string
}) {
  if (!environment) {
    return null
  }
  return (
    <Badge tone={ENV_BADGE_TONE[environment]} size="small" uppercase className={className}>
      {environment}
    </Badge>
  )
}

export function ClusterMonogramAvatar({
  cluster,
  size = 'md',
  active = false,
}: {
  cluster: K8sCluster
  size?: 'xs' | 'sm' | 'md'
  active?: boolean
}) {
  const gradient = CLUSTER_GRADIENTS[cluster.environment]
  const statusClass = !cluster.enabled
    ? 'bg-status-disabled'
    : cluster.last_version
      ? 'bg-status-success'
      : cluster.last_checked_at
        ? 'bg-status-error'
        : 'bg-status-warning'

  return (
    <span
      className={cn(
        'relative inline-flex shrink-0 items-center justify-center bg-gradient-to-br font-bold tracking-tight text-white select-none transition-all',
        gradient,
        size === 'xs'
          ? 'size-6 rounded-[6.5px] system-2xs-semibold'
          : size === 'sm'
            ? 'size-7 rounded-[8px] system-2xs-semibold'
            : 'size-9 rounded-[10px] system-xs-semibold',
        !cluster.enabled && 'opacity-60 grayscale',
        active && 'ring-2 ring-state-accent-solid ring-offset-2 ring-offset-background-body',
      )}
    >
      {clusterMonogram(cluster)}
      <span
        aria-hidden
        className={cn(
          'absolute -bottom-0.5 -right-0.5 rounded-full border-components-panel-bg',
          size === 'xs' ? 'size-2 border-[1.5px]' : 'size-2.5 border-2',
          statusClass,
        )}
      />
    </span>
  )
}

export function WorkloadHealthBadge({ workload }: { workload: K8sWorkload }) {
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
        <span className="ml-1 tabular-nums">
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

export function ReplicaProgressBar({
  ready,
  desired,
  health,
  compact = false,
}: {
  ready: number
  desired: number
  health?: K8sWorkload['health']
  compact?: boolean
}) {
  const ratio = desired > 0 ? Math.max(0, Math.min(100, Math.round((ready / desired) * 100))) : 0
  const fillClass =
    health === 'degraded'
      ? 'bg-state-destructive-solid'
      : health === 'progressing'
        ? 'bg-state-accent-solid'
        : health === 'scaled_zero' || desired === 0
          ? 'bg-divider-deep'
          : 'bg-state-success-solid'

  return (
    <div className="inline-flex items-center gap-2">
      <div
        className={cn(
          'h-1.5 overflow-hidden rounded-full bg-divider-regular',
          compact ? 'w-12' : 'w-16',
        )}
      >
        <div className={cn('h-full rounded-full transition-all', fillClass)} style={{ width: `${ratio}%` }} />
      </div>
      <span
        className={cn(
          'tabular-nums system-xs-medium',
          health === 'degraded'
            ? 'text-text-destructive'
            : health === 'progressing'
              ? 'text-text-accent'
              : 'text-text-primary',
        )}
      >
        {ready}/{desired}
      </span>
    </div>
  )
}

export function CircularReadyGauge({
  percent,
  size = 54,
  strokeWidth = 5,
  tone = 'success',
}: {
  percent: number
  size?: number
  strokeWidth?: number
  tone?: 'success' | 'accent' | 'warning' | 'error'
}) {
  const clamped = Math.max(0, Math.min(100, Number.isFinite(percent) ? percent : 0))
  const radius = (size - strokeWidth) / 2
  const circumference = 2 * Math.PI * radius
  const dashOffset = circumference * (1 - clamped / 100)
  const strokeVar =
    tone === 'error'
      ? 'var(--color-state-destructive-solid)'
      : tone === 'warning'
        ? 'var(--color-state-warning-solid)'
        : tone === 'accent'
          ? 'var(--color-state-accent-solid)'
          : 'var(--color-state-success-solid)'

  return (
    <div className="relative inline-flex shrink-0 items-center justify-center" style={{ width: size, height: size }}>
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`}>
        <circle
          cx={size / 2}
          cy={size / 2}
          r={radius}
          fill="none"
          stroke="var(--color-divider-regular)"
          strokeWidth={strokeWidth}
        />
        <circle
          cx={size / 2}
          cy={size / 2}
          r={radius}
          fill="none"
          stroke={strokeVar}
          strokeWidth={strokeWidth}
          strokeLinecap="round"
          strokeDasharray={circumference}
          strokeDashoffset={dashOffset}
          transform={`rotate(-90 ${size / 2} ${size / 2})`}
        />
      </svg>
      <span className="absolute tabular-nums text-text-primary system-xs-semibold">{clamped}%</span>
    </div>
  )
}

export function KeyValueSheet({
  rows,
}: {
  rows: Array<{ label: string; value: ReactNode }>
}) {
  return (
    <div className="grid grid-cols-[108px_1fr] gap-x-3 gap-y-2 system-xs-regular">
      {rows.map((row) => (
        <div key={row.label} className="contents">
          <div className="text-text-tertiary">{row.label}</div>
          <div className="min-w-0 break-words text-text-primary">{row.value}</div>
        </div>
      ))}
    </div>
  )
}

export function CopyableChip({
  value,
  displayText,
  className,
}: {
  value: string
  displayText?: string
  className?: string
}) {
  const handleCopy = async (event: React.MouseEvent) => {
    event.stopPropagation()
    await copyToClipboard(value)
    toast.success(`已复制 ${value}`)
  }

  return (
    <button
      type="button"
      title={value}
      onClick={(event) => void handleCopy(event)}
      className={cn(
        'inline-flex max-w-full items-center gap-1 rounded-md bg-badge-gray-bg px-1.5 py-0.5 text-text-secondary transition-colors system-xs-regular hover:bg-state-base-hover hover:text-text-primary',
        className,
      )}
    >
      <span className="truncate">{displayText ?? value}</span>
      <span className="icon-[ri--file-copy-line] size-3 shrink-0 opacity-60" />
    </button>
  )
}

export function parseCpuToCores(raw: string): number {
  const trimmed = raw.trim()
  if (!trimmed) {
    return 0
  }
  if (trimmed.endsWith('m')) {
    return Number(trimmed.slice(0, -1)) / 1000
  }
  return Number(trimmed) || 0
}

export function parseMemoryToGiB(raw: string): number {
  const trimmed = raw.trim()
  if (!trimmed) {
    return 0
  }
  const match = /^([0-9.]+)\s*(Ki|Mi|Gi|Ti|K|M|G|T)?$/i.exec(trimmed)
  if (!match) {
    return 0
  }
  const numeric = Number(match[1])
  const unit = match[2] ?? ''
  if (unit === 'Ki') return numeric / (1024 * 1024)
  if (unit === 'Mi') return numeric / 1024
  if (unit === 'Gi') return numeric
  if (unit === 'Ti') return numeric * 1024
  if (unit === 'K') return numeric / 1e6
  if (unit === 'M') return numeric / 1e3
  if (unit === 'G') return numeric
  if (unit === 'T') return numeric * 1000
  return numeric / (1024 * 1024 * 1024)
}
