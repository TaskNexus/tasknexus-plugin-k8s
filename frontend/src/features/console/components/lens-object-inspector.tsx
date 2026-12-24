import { useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useNavigate } from 'react-router'
import {
  Badge,
  Button,
  CodeEditor,
  IconButton,
  Input,
  Loading,
  StatusDot,
  Textarea,
  Tooltip,
  cn,
  confirm,
  copyToClipboard,
  errorMessage,
  formatRelative,
  toast,
} from '@tasknexus/plugin-sdk'
import {
  CopyableChip,
  KeyValueSheet,
  WorkloadHealthBadge,
} from '@/features/console/components/k8s-primitives'
import { useK8sDockStore } from '@/features/console/k8s-dock-store'
import {
  k8sApi,
  k8sKeys,
  type K8sAuditLogItem,
  type K8sConfigMapItem,
  type K8sCronJobItem,
  type K8sIngressItem,
  type K8sJobItem,
  type K8sNodeItem,
  type K8sPod,
  type K8sSecretItem,
  type K8sServiceItem,
  type K8sWorkload,
} from '@/service/k8s-api'

export type InspectedResource =
  | { type: 'workload'; item: K8sWorkload }
  | { type: 'pod'; item: K8sPod }
  | { type: 'configmap'; item: K8sConfigMapItem }
  | { type: 'secret'; item: K8sSecretItem }
  | { type: 'service'; item: K8sServiceItem }
  | { type: 'ingress'; item: K8sIngressItem }
  | { type: 'job'; item: K8sJobItem }
  | { type: 'cronjob'; item: K8sCronJobItem }
  | { type: 'node'; item: K8sNodeItem }
  | { type: 'audit'; item: K8sAuditLogItem }

function isStructuredConfigKey(key: string, value: string): boolean {
  const lower = key.toLowerCase()
  return (
    lower.endsWith('.yaml') ||
    lower.endsWith('.yml') ||
    lower.endsWith('.json') ||
    lower.endsWith('.toml') ||
    lower.endsWith('.conf') ||
    value.includes('\n')
  )
}

function ConfigMapInspectorBody({
  clusterId,
  namespace,
  projectId,
  configMap,
  canApply,
}: {
  clusterId: number
  namespace: string
  projectId?: number | string | null
  configMap: K8sConfigMapItem
  canApply: boolean
}) {
  const queryClient = useQueryClient()
  const [entries, setEntries] = useState<Array<{ key: string; value: string }>>([])
  const [dirty, setDirty] = useState(false)
  const [addingKey, setAddingKey] = useState(false)
  const [newKeyName, setNewKeyName] = useState('')

  useEffect(() => {
    const next = Object.entries(configMap.data).map(([key, value]) => ({ key, value }))
    setEntries(next)
    setDirty(false)
    setAddingKey(false)
    setNewKeyName('')
  }, [configMap])

  const saveMutation = useMutation({
    mutationFn: () => {
      const payload: Record<string, string> = {}
      for (const entry of entries) {
        if (entry.key.trim()) {
          payload[entry.key.trim()] = entry.value
        }
      }
      return k8sApi.updateConfigMap(clusterId, namespace, configMap.name, payload, projectId)
    },
    onSuccess: () => {
      toast.success(`已保存 ConfigMap ${configMap.name} 的键值变更。`)
      setDirty(false)
      void queryClient.invalidateQueries({ queryKey: k8sKeys.all })
    },
    onError: (error) => toast.error(errorMessage(error, '保存 ConfigMap 失败。')),
  })

  const handleAddKey = () => {
    const trimmed = newKeyName.trim()
    if (!trimmed) {
      return
    }
    if (entries.some((entry) => entry.key === trimmed)) {
      toast.error(`配置键 ${trimmed} 已存在。`)
      return
    }
    setEntries((current) => [...current, { key: trimmed, value: '' }])
    setDirty(true)
    setAddingKey(false)
    setNewKeyName('')
  }

  return (
    <div className="flex flex-col gap-4">
      <KeyValueSheet
        rows={[
          { label: '名称', value: <span className="system-xs-semibold">{configMap.name}</span> },
          {
            label: '命名空间',
            value: (
              <Badge tone="blue" size="small">
                {configMap.namespace}
              </Badge>
            ),
          },
          {
            label: '配置键数量',
            value: <span className="tabular-nums">{entries.length} 个</span>,
          },
          {
            label: '创建时间',
            value: (
              <span className="tabular-nums text-text-secondary">
                {configMap.created_at ? formatRelative(configMap.created_at) : '-'}
              </span>
            ),
          },
        ]}
      />

      <div className="flex items-center justify-between border-b border-divider-subtle pb-1.5">
        <div className="flex items-center gap-2">
          <span className="text-text-tertiary system-xs-semibold-uppercase">Data 键值编辑</span>
          {dirty ? (
            <Badge tone="orange" size="small">
              已修改未保存
            </Badge>
          ) : null}
        </div>
        {canApply ? (
          <div className="flex items-center gap-1.5">
            <Button size="small" variant="secondary" onClick={() => setAddingKey(true)}>
              <span className="icon-[ri--add-line] size-3.5" />
              新增键
            </Button>
            <Button
              size="small"
              variant="primary"
              disabled={!dirty}
              loading={saveMutation.isPending}
              onClick={() => saveMutation.mutate()}
            >
              保存变更
            </Button>
          </div>
        ) : null}
      </div>

      {addingKey ? (
        <div className="flex items-center gap-2 rounded-lg border border-divider-regular bg-background-section p-2">
          <Input
            size="small"
            value={newKeyName}
            onChange={(event) => setNewKeyName(event.target.value)}
            placeholder="输入配置键名，例如 app.yaml 或 LOG_LEVEL"
          />
          <Button size="small" variant="primary" onClick={handleAddKey}>
            添加
          </Button>
          <Button size="small" variant="ghost" onClick={() => setAddingKey(false)}>
            取消
          </Button>
        </div>
      ) : null}

      <div className="flex flex-col gap-3">
        {entries.length === 0 ? (
          <div className="rounded-lg border border-dashed border-divider-regular py-8 text-center text-text-tertiary system-xs-regular">
            此 ConfigMap 暂无数据键
          </div>
        ) : (
          entries.map((entry, index) => {
            const structured = isStructuredConfigKey(entry.key, entry.value)
            return (
              <div
                key={entry.key}
                className="flex flex-col gap-1.5 rounded-lg border border-divider-regular bg-background-default-subtle p-2.5"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="truncate text-text-primary system-xs-semibold">{entry.key}</span>
                  <div className="flex items-center gap-1">
                    <IconButton
                      icon="icon-[ri--file-copy-line]"
                      label="复制键值"
                      onClick={async () => {
                        await copyToClipboard(entry.value)
                        toast.success(`已复制 ${entry.key}`)
                      }}
                    />
                    {canApply ? (
                      <IconButton
                        icon="icon-[ri--delete-bin-line]"
                        label="删除键"
                        onClick={() => {
                          setEntries((current) => current.filter((_, currentIndex) => currentIndex !== index))
                          setDirty(true)
                        }}
                      />
                    ) : null}
                  </div>
                </div>
                {structured ? (
                  <CodeEditor
                    value={entry.value}
                    readOnly={!canApply}
                    language={entry.key.endsWith('.json') ? 'json' : 'yaml'}
                    minHeight={100}
                    maxHeight={220}
                    onChange={(nextValue) => {
                      setEntries((current) =>
                        current.map((item, currentIndex) =>
                          currentIndex === index ? { ...item, value: nextValue } : item,
                        ),
                      )
                      setDirty(true)
                    }}
                  />
                ) : (
                  <Textarea
                    rows={2}
                    disabled={!canApply}
                    value={entry.value}
                    onChange={(event) => {
                      const nextValue = event.target.value
                      setEntries((current) =>
                        current.map((item, currentIndex) =>
                          currentIndex === index ? { ...item, value: nextValue } : item,
                        ),
                      )
                      setDirty(true)
                    }}
                  />
                )}
              </div>
            )
          })
        )}
      </div>
    </div>
  )
}

function WorkloadInspectorBody({
  clusterId,
  namespace,
  projectId,
  workload,
  canExec,
  onOpenFullDetail,
}: {
  clusterId: number
  namespace: string
  projectId?: number | string | null
  workload: K8sWorkload
  canExec: boolean
  onOpenFullDetail: () => void
}) {
  const openLogsTab = useK8sDockStore((state) => state.openLogsTab)
  const openExecTab = useK8sDockStore((state) => state.openExecTab)

  const detailQuery = useQuery({
    queryKey: k8sKeys.workloadDetail(clusterId, namespace, workload.kind, workload.name, projectId),
    queryFn: () => k8sApi.getWorkloadDetail(clusterId, namespace, workload.kind, workload.name, projectId),
  })

  const detail = detailQuery.data
  const pods = detail?.pods ?? []
  const events = detail?.events ?? []
  const abnormalPod = pods.find((item) => !item.healthy)

  return (
    <div className="flex flex-col gap-4">
      {workload.health === 'degraded' || abnormalPod ? (
        <div className="flex items-center justify-between gap-2 rounded-lg border border-state-destructive-border bg-state-destructive-hover px-3 py-2">
          <div className="min-w-0 text-text-destructive system-xs-medium">
            {abnormalPod?.last_termination
              ? `${abnormalPod.last_termination.reason} (Exit ${abnormalPod.last_termination.exit_code})`
              : '检测到异常副本或 Pod，建议深度排障'}
          </div>
          <Button size="small" variant="primary" onClick={onOpenFullDetail}>
            <span className="icon-[ri--sparkling-2-line] size-3.5" />
            全屏深度诊断
          </Button>
        </div>
      ) : null}

      <KeyValueSheet
        rows={[
          { label: '名称', value: <span className="system-xs-semibold">{workload.name}</span> },
          {
            label: '状态',
            value: <WorkloadHealthBadge workload={workload} />,
          },
          {
            label: '命名空间',
            value: (
              <Badge tone="blue" size="small">
                {workload.namespace}
              </Badge>
            ),
          },
          {
            label: '版本与策略',
            value: (
              <span className="tabular-nums text-text-secondary">
                {workload.revision ? `Rev #${workload.revision} · ` : ''}
                {workload.strategy}
              </span>
            ),
          },
          {
            label: '副本状态',
            value: (
              <span className="tabular-nums">
                {workload.desired_replicas} 期望 · {workload.updated_replicas} 已更新 ·{' '}
                <strong className={workload.health === 'degraded' ? 'text-text-destructive' : ''}>
                  {workload.ready_replicas} 就绪
                </strong>
              </span>
            ),
          },
          {
            label: '容器镜像',
            value: (
              <div className="flex flex-col gap-1">
                {workload.containers.map((container) => (
                  <CopyableChip
                    key={container.name}
                    value={container.image}
                    displayText={`${container.name}: ${container.image}`}
                  />
                ))}
              </div>
            ),
          },
          {
            label: 'Selector',
            value: (
              <div className="flex flex-wrap gap-1">
                {Object.entries(workload.selector).map(([key, value]) => (
                  <Badge key={key} tone="accent" size="small">
                    {key}={value}
                  </Badge>
                ))}
              </div>
            ),
          },
          {
            label: '创建时间',
            value: (
              <span className="tabular-nums text-text-secondary">
                {workload.created_at ? formatRelative(workload.created_at) : '-'}
              </span>
            ),
          },
        ]}
      />

      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between border-b border-divider-subtle pb-1.5">
          <span className="text-text-tertiary system-xs-semibold-uppercase">
            Pods ({pods.length})
          </span>
          <span className="text-text-tertiary system-2xs-regular">点击在底部 Dock 打开</span>
        </div>

        {detailQuery.isLoading ? (
          <Loading label="加载关联 Pod..." />
        ) : pods.length === 0 ? (
          <div className="py-4 text-center text-text-tertiary system-xs-regular">暂无运行中 Pod</div>
        ) : (
          <div className="flex flex-col gap-1.5">
            {pods.map((pod) => {
              const containerNames = pod.containers.map((container) => container.name)
              const primaryContainer = pod.containers[0]
              return (
                <div
                  key={pod.name}
                  className={cn(
                    'flex items-center justify-between gap-2 rounded-lg border border-divider-regular bg-background-default-subtle px-2.5 py-2',
                    pod.healthy
                      ? 'border-l-2 border-l-state-success-solid'
                      : 'border-l-2 border-l-state-destructive-solid',
                  )}
                >
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-text-primary system-xs-semibold">{pod.name}</div>
                    <div className="mt-0.5 flex flex-wrap items-center gap-1.5 text-text-tertiary system-2xs-regular tabular-nums">
                      <span className={pod.healthy ? 'text-text-success' : 'text-text-destructive'}>
                        {pod.status} ({pod.ready})
                      </span>
                      {pod.restarts > 0 ? (
                        <span className="text-text-destructive">· 重启 {pod.restarts}</span>
                      ) : null}
                      {primaryContainer?.memory_limit ? (
                        <span>
                          · {primaryContainer.cpu_request || '-'} / {primaryContainer.memory_limit}
                        </span>
                      ) : null}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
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
                      日志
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
                        终端
                      </Button>
                    ) : null}
                  </div>
                </div>
              )
            })}
          </div>
        )}
      </div>

      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between border-b border-divider-subtle pb-1.5">
          <span className="text-text-tertiary system-xs-semibold-uppercase">
            近期 Events ({events.length})
          </span>
        </div>
        {events.length === 0 ? (
          <div className="py-3 text-center text-text-tertiary system-xs-regular">暂无近期事件</div>
        ) : (
          <div className="flex flex-col gap-1.5">
            {events.slice(0, 5).map((event) => (
              <div
                key={event.name}
                className={cn(
                  'rounded-lg px-2.5 py-2 system-xs-regular',
                  event.type === 'Warning'
                    ? 'bg-state-warning-hover text-text-warning'
                    : 'bg-background-section text-text-secondary',
                )}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="system-xs-semibold">{event.reason}</span>
                  <span className="tabular-nums opacity-80 system-2xs-regular">
                    {event.last_timestamp ? formatRelative(event.last_timestamp) : '-'}
                  </span>
                </div>
                <div className="mt-0.5 leading-4">{event.message}</div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  )
}

export function LensObjectInspector({
  resource,
  clusterId,
  namespace,
  projectId,
  canOperate,
  canApply,
  canDelete,
  canExec,
  canManage,
  onClose,
  onScaleWorkload,
  onSetImageWorkload,
  onRestartWorkload,
  onDeleteWorkload,
  onDeletePod,
  onTriggerCronJob,
  onToggleNodeCordon,
}: {
  resource: InspectedResource | null
  clusterId: number
  namespace: string
  projectId?: number | string | null
  canOperate: boolean
  canApply: boolean
  canDelete: boolean
  canExec: boolean
  canManage: boolean
  onClose: () => void
  onScaleWorkload: (workload: K8sWorkload) => void
  onSetImageWorkload: (workload: K8sWorkload) => void
  onRestartWorkload: (workload: K8sWorkload) => void
  onDeleteWorkload: (workload: K8sWorkload) => void
  onDeletePod: (podName: string) => void
  onTriggerCronJob: (cronJobName: string) => void
  onToggleNodeCordon: (node: K8sNodeItem) => void
}) {
  const navigate = useNavigate()
  const openLogsTab = useK8sDockStore((state) => state.openLogsTab)
  const openExecTab = useK8sDockStore((state) => state.openExecTab)
  const openYamlTab = useK8sDockStore((state) => state.openYamlTab)
  const openAuditDiffTab = useK8sDockStore((state) => state.openAuditDiffTab)

  if (!resource) {
    return null
  }

  let title = ''
  let yamlSpec: { kind: string; name: string } | null = null

  if (resource.type === 'workload') {
    title = `${resource.item.kind}: ${resource.item.name}`
    yamlSpec = { kind: resource.item.kind, name: resource.item.name }
  } else if (resource.type === 'pod') {
    title = `Pod: ${resource.item.name}`
    yamlSpec = { kind: 'Pod', name: resource.item.name }
  } else if (resource.type === 'configmap') {
    title = `ConfigMap: ${resource.item.name}`
    yamlSpec = { kind: 'ConfigMap', name: resource.item.name }
  } else if (resource.type === 'secret') {
    title = `Secret: ${resource.item.name}`
  } else if (resource.type === 'service') {
    title = `Service: ${resource.item.name}`
    yamlSpec = { kind: 'Service', name: resource.item.name }
  } else if (resource.type === 'ingress') {
    title = `Ingress: ${resource.item.name}`
    yamlSpec = { kind: 'Ingress', name: resource.item.name }
  } else if (resource.type === 'job') {
    title = `Job: ${resource.item.name}`
    yamlSpec = { kind: 'Job', name: resource.item.name }
  } else if (resource.type === 'cronjob') {
    title = `CronJob: ${resource.item.name}`
    yamlSpec = { kind: 'CronJob', name: resource.item.name }
  } else if (resource.type === 'node') {
    title = `Node: ${resource.item.name}`
  } else if (resource.type === 'audit') {
    title = `Audit #${resource.item.id} · ${resource.item.action}`
  }

  const handleCordonConfirm = async (node: K8sNodeItem) => {
    const confirmed = await confirm({
      title: node.unschedulable ? `恢复节点调度 · ${node.name}` : `禁止节点调度 · ${node.name}`,
      description: node.unschedulable
        ? '恢复后新创建的 Pod 将允许调度至该节点。'
        : '禁止调度后新创建的 Pod 将不再分配至该节点（已有 Pod 保持运行）。',
      confirmText: node.unschedulable ? '确认恢复' : '确认禁止',
      cancelText: '取消',
      destructive: !node.unschedulable,
    })
    if (confirmed) {
      onToggleNodeCordon(node)
    }
  }

  return (
    <aside
      aria-label="资源对象详情抽屉"
      className="flex h-full w-full shrink-0 flex-col border-l border-divider-deep bg-components-panel-bg shadow-xl pc:w-[492px]"
    >
      <div className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-divider-regular bg-background-section px-3.5">
        <span className="min-w-0 truncate text-text-primary system-sm-semibold" title={title}>
          {title}
        </span>

        <div className="flex shrink-0 items-center gap-0.5">
          {resource.type === 'workload' ? (
            <>
              <Tooltip content="全屏排障与 AI 诊断">
                <IconButton
                  icon="icon-[ri--sparkling-2-line]"
                  label="全屏排障与 AI 诊断"
                  onClick={() =>
                    navigate(
                      `/k8s/clusters/${clusterId}/namespaces/${encodeURIComponent(
                        namespace,
                      )}/workloads/${encodeURIComponent(resource.item.kind)}/${encodeURIComponent(
                        resource.item.name,
                      )}`,
                    )
                  }
                />
              </Tooltip>
              {canOperate && resource.item.kind !== 'DaemonSet' ? (
                <Tooltip content="扩缩容">
                  <IconButton
                    icon="icon-[ri--equalizer-line]"
                    label="扩缩容"
                    onClick={() => onScaleWorkload(resource.item)}
                  />
                </Tooltip>
              ) : null}
              {canOperate ? (
                <>
                  <Tooltip content="更新镜像">
                    <IconButton
                      icon="icon-[ri--image-edit-line]"
                      label="更新镜像"
                      onClick={() => onSetImageWorkload(resource.item)}
                    />
                  </Tooltip>
                  <Tooltip content="滚动重启">
                    <IconButton
                      icon="icon-[ri--restart-line]"
                      label="滚动重启"
                      onClick={() => onRestartWorkload(resource.item)}
                    />
                  </Tooltip>
                </>
              ) : null}
            </>
          ) : null}

          {resource.type === 'pod' ? (
            <>
              <Tooltip content="在底部 Dock 查看实时日志">
                <IconButton
                  icon="icon-[ri--file-text-line]"
                  label="查看日志"
                  onClick={() =>
                    openLogsTab({
                      clusterId,
                      namespace,
                      podName: resource.item.name,
                      containers: resource.item.containers.map((item) => item.name),
                      initialPrevious: !resource.item.healthy && resource.item.restarts > 0,
                    })
                  }
                />
              </Tooltip>
              {canExec ? (
                <Tooltip content="在底部 Dock 打开 Web Exec 终端">
                  <IconButton
                    icon="icon-[ri--terminal-box-line]"
                    label="打开终端"
                    onClick={() =>
                      openExecTab({
                        clusterId,
                        namespace,
                        podName: resource.item.name,
                        containers: resource.item.containers.map((item) => item.name),
                      })
                    }
                  />
                </Tooltip>
              ) : null}
            </>
          ) : null}

          {yamlSpec ? (
            <Tooltip content="在底部 Dock 查看 / 编辑 YAML">
              <IconButton
                icon="icon-[ri--code-s-slash-line]"
                label="查看 YAML"
                onClick={() =>
                  openYamlTab({
                    clusterId,
                    namespace,
                    resourceKind: yamlSpec.kind,
                    resourceName: yamlSpec.name,
                  })
                }
              />
            </Tooltip>
          ) : null}

          {resource.type === 'workload' && canDelete ? (
            <Tooltip content="删除工作负载">
              <IconButton
                icon="icon-[ri--delete-bin-line]"
                label="删除工作负载"
                onClick={() => onDeleteWorkload(resource.item)}
              />
            </Tooltip>
          ) : null}

          {resource.type === 'pod' && canDelete ? (
            <Tooltip content="删除 / 重建 Pod">
              <IconButton
                icon="icon-[ri--delete-bin-line]"
                label="删除 Pod"
                onClick={() => onDeletePod(resource.item.name)}
              />
            </Tooltip>
          ) : null}

          <IconButton icon="icon-[ri--close-line]" label="关闭抽屉" onClick={onClose} />
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-4">
        {resource.type === 'workload' ? (
          <WorkloadInspectorBody
            clusterId={clusterId}
            namespace={namespace}
            projectId={projectId}
            workload={resource.item}
            canExec={canExec}
            onOpenFullDetail={() =>
              navigate(
                `/k8s/clusters/${clusterId}/namespaces/${encodeURIComponent(
                  namespace,
                )}/workloads/${encodeURIComponent(resource.item.kind)}/${encodeURIComponent(
                  resource.item.name,
                )}`,
              )
            }
          />
        ) : null}

        {resource.type === 'pod' ? (
          <div className="flex flex-col gap-4">
            <KeyValueSheet
              rows={[
                { label: 'Pod 名称', value: <CopyableChip value={resource.item.name} /> },
                {
                  label: '状态',
                  value: (
                    <Badge
                      tone={
                        resource.item.healthy
                          ? 'green'
                          : resource.item.phase === 'Succeeded'
                            ? 'gray'
                            : 'red'
                      }
                      size="small"
                    >
                      <StatusDot tone={resource.item.healthy ? 'success' : 'error'} />
                      <span className="ml-1">
                        {resource.item.status} ({resource.item.ready})
                      </span>
                    </Badge>
                  ),
                },
                { label: '所属节点', value: resource.item.node_name || '-' },
                {
                  label: 'Pod IP',
                  value: resource.item.pod_ip ? <CopyableChip value={resource.item.pod_ip} /> : '-',
                },
                {
                  label: '重启次数',
                  value: (
                    <span
                      className={cn(
                        'tabular-nums',
                        resource.item.restarts > 0 && 'text-text-destructive system-xs-semibold',
                      )}
                    >
                      {resource.item.restarts}
                    </span>
                  ),
                },
                {
                  label: '上次退出',
                  value: resource.item.last_termination ? (
                    <Badge tone="red" size="small">
                      {resource.item.last_termination.reason} (Exit {resource.item.last_termination.exit_code})
                    </Badge>
                  ) : (
                    '-'
                  ),
                },
                {
                  label: '创建时间',
                  value: (
                    <span className="tabular-nums text-text-secondary">
                      {resource.item.created_at ? formatRelative(resource.item.created_at) : '-'}
                    </span>
                  ),
                },
              ]}
            />

            <div className="flex flex-col gap-2">
              <div className="border-b border-divider-subtle pb-1.5 text-text-tertiary system-xs-semibold-uppercase">
                容器列表 ({resource.item.containers.length})
              </div>
              {resource.item.containers.map((container) => (
                <div
                  key={container.name}
                  className="flex flex-col gap-1.5 rounded-lg border border-divider-regular bg-background-default-subtle p-3"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-text-primary system-xs-semibold">{container.name}</span>
                    <Badge tone={container.ready ? 'green' : 'red'} size="small">
                      {container.reason || container.state}
                    </Badge>
                  </div>
                  <CopyableChip value={container.image} />
                  <div className="flex flex-wrap gap-3 text-text-tertiary system-2xs-regular tabular-nums">
                    <span>
                      CPU: {container.cpu_request || '-'} / {container.cpu_limit || '-'}
                    </span>
                    <span>
                      MEM: {container.memory_request || '-'} / {container.memory_limit || '-'}
                    </span>
                    <span>重启: {container.restart_count}</span>
                  </div>
                </div>
              ))}
            </div>

            {Object.keys(resource.item.labels).length > 0 ? (
              <div className="flex flex-col gap-2">
                <div className="border-b border-divider-subtle pb-1.5 text-text-tertiary system-xs-semibold-uppercase">
                  Labels
                </div>
                <div className="flex flex-wrap gap-1">
                  {Object.entries(resource.item.labels).map(([key, value]) => (
                    <Badge key={key} tone="gray" size="small">
                      {key}={value}
                    </Badge>
                  ))}
                </div>
              </div>
            ) : null}
          </div>
        ) : null}

        {resource.type === 'configmap' ? (
          <ConfigMapInspectorBody
            clusterId={clusterId}
            namespace={namespace}
            projectId={projectId}
            configMap={resource.item}
            canApply={canApply}
          />
        ) : null}

        {resource.type === 'secret' ? (
          <div className="flex flex-col gap-4">
            <KeyValueSheet
              rows={[
                { label: 'Secret 名称', value: <span className="system-xs-semibold">{resource.item.name}</span> },
                { label: '类型', value: <Badge tone="gray" size="small">{resource.item.type}</Badge> },
                { label: '键数量', value: <span className="tabular-nums">{resource.item.keys.length}</span> },
              ]}
            />
            <div className="flex flex-col gap-2">
              <div className="border-b border-divider-subtle pb-1.5 text-text-tertiary system-xs-semibold-uppercase">
                Secret Keys
              </div>
              {resource.item.keys.map((key) => {
                const value = resource.item.data[key]
                return (
                  <div
                    key={key}
                    className="flex flex-col gap-1 rounded-lg border border-divider-regular bg-background-default-subtle p-2.5"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-text-primary system-xs-semibold">{key}</span>
                      {value !== undefined ? (
                        <IconButton
                          icon="icon-[ri--file-copy-line]"
                          label="复制明文值"
                          onClick={async () => {
                            await copyToClipboard(value)
                            toast.success(`已复制 ${key}`)
                          }}
                        />
                      ) : null}
                    </div>
                    <div className="break-all text-text-secondary system-xs-regular">
                      {value !== undefined ? value : '••••••••（请在列表顶栏开启「明文查看」以记录审计并解密）'}
                    </div>
                  </div>
                )
              })}
            </div>
          </div>
        ) : null}

        {resource.type === 'service' ? (
          <KeyValueSheet
            rows={[
              { label: '名称', value: <span className="system-xs-semibold">{resource.item.name}</span> },
              { label: '类型', value: <Badge tone="gray" size="small">{resource.item.type}</Badge> },
              {
                label: 'Cluster IP',
                value: resource.item.cluster_ip ? <CopyableChip value={resource.item.cluster_ip} /> : '-',
              },
              {
                label: '端口映射',
                value: (
                  <div className="flex flex-wrap gap-1">
                    {resource.item.ports.map((port) => (
                      <Badge key={port} tone="blue" size="small" className="tabular-nums">
                        {port}
                      </Badge>
                    ))}
                  </div>
                ),
              },
              {
                label: 'Selector',
                value: (
                  <div className="flex flex-wrap gap-1">
                    {Object.entries(resource.item.selector).map(([key, value]) => (
                      <Badge key={key} tone="gray" size="small">
                        {key}={value}
                      </Badge>
                    ))}
                  </div>
                ),
              },
            ]}
          />
        ) : null}

        {resource.type === 'ingress' ? (
          <KeyValueSheet
            rows={[
              { label: '名称', value: <span className="system-xs-semibold">{resource.item.name}</span> },
              { label: 'IngressClass', value: resource.item.ingress_class || '-' },
              {
                label: 'TLS 加密',
                value: (
                  <Badge tone={resource.item.tls ? 'green' : 'gray'} size="small">
                    {resource.item.tls ? 'HTTPS' : 'HTTP'}
                  </Badge>
                ),
              },
              {
                label: '路由域名',
                value: (
                  <div className="flex flex-col gap-1">
                    {resource.item.hosts.map((host) => (
                      <CopyableChip key={host} value={host} />
                    ))}
                  </div>
                ),
              },
            ]}
          />
        ) : null}

        {resource.type === 'job' ? (
          <KeyValueSheet
            rows={[
              { label: 'Job 名称', value: <span className="system-xs-semibold">{resource.item.name}</span> },
              {
                label: '状态',
                value: (
                  <Badge
                    tone={
                      resource.item.status === 'Complete'
                        ? 'green'
                        : resource.item.status === 'Failed'
                          ? 'red'
                          : 'blue'
                    }
                    size="small"
                  >
                    {resource.item.status}
                  </Badge>
                ),
              },
              {
                label: '完成进度',
                value: (
                  <span className="tabular-nums">
                    {resource.item.succeeded} / {resource.item.completions}（运行 {resource.item.active} · 失败{' '}
                    {resource.item.failed}）
                  </span>
                ),
              },
              {
                label: '镜像',
                value: resource.item.images[0] ? <CopyableChip value={resource.item.images[0]} /> : '-',
              },
              {
                label: '开始时间',
                value: resource.item.start_time ? formatRelative(resource.item.start_time) : '-',
              },
              {
                label: '完成时间',
                value: resource.item.completion_time ? formatRelative(resource.item.completion_time) : '-',
              },
            ]}
          />
        ) : null}

        {resource.type === 'cronjob' ? (
          <div className="flex flex-col gap-4">
            <KeyValueSheet
              rows={[
                { label: 'CronJob 名称', value: <span className="system-xs-semibold">{resource.item.name}</span> },
                { label: 'Cron 计划', value: <span className="tabular-nums">{resource.item.schedule}</span> },
                {
                  label: '状态',
                  value: (
                    <Badge tone={resource.item.suspend ? 'gray' : 'green'} size="small">
                      {resource.item.suspend ? '已暂停' : '启用中'}
                    </Badge>
                  ),
                },
                { label: '活跃 Job 数', value: <span className="tabular-nums">{resource.item.active_count}</span> },
                {
                  label: '上次调度',
                  value: resource.item.last_schedule_time ? formatRelative(resource.item.last_schedule_time) : '-',
                },
                {
                  label: '镜像',
                  value: resource.item.images[0] ? <CopyableChip value={resource.item.images[0]} /> : '-',
                },
              ]}
            />
            {canOperate ? (
              <Button variant="primary" onClick={() => onTriggerCronJob(resource.item.name)}>
                <span className="icon-[ri--play-line] size-4" />
                立即手动触发一次 Job
              </Button>
            ) : null}
          </div>
        ) : null}

        {resource.type === 'node' ? (
          <div className="flex flex-col gap-4">
            <KeyValueSheet
              rows={[
                { label: '节点名称', value: <span className="system-xs-semibold">{resource.item.name}</span> },
                {
                  label: '状态',
                  value: (
                    <div className="flex flex-wrap gap-1">
                      <Badge tone={resource.item.ready ? 'green' : 'red'} size="small">
                        {resource.item.ready ? 'Ready' : 'NotReady'}
                      </Badge>
                      {resource.item.unschedulable ? (
                        <Badge tone="orange" size="small">
                          SchedulingDisabled
                        </Badge>
                      ) : null}
                    </div>
                  ),
                },
                { label: '角色', value: resource.item.roles.join(', ') || '-' },
                {
                  label: '内网 IP',
                  value: resource.item.internal_ip ? <CopyableChip value={resource.item.internal_ip} /> : '-',
                },
                { label: 'Kubelet 版本', value: resource.item.kubelet_version },
                { label: '操作系统', value: resource.item.os_image || '-' },
                {
                  label: 'CPU 总量 / 可分配',
                  value: (
                    <span className="tabular-nums">
                      {resource.item.cpu_capacity} / {resource.item.cpu_allocatable}
                    </span>
                  ),
                },
                {
                  label: '内存总量 / 可分配',
                  value: (
                    <span className="tabular-nums">
                      {resource.item.memory_capacity} / {resource.item.memory_allocatable}
                    </span>
                  ),
                },
              ]}
            />
            {canManage ? (
              <Button
                variant={resource.item.unschedulable ? 'primary' : 'secondary'}
                onClick={() => void handleCordonConfirm(resource.item)}
              >
                {resource.item.unschedulable ? '恢复节点调度 (Uncordon)' : '禁止节点调度 (Cordon)'}
              </Button>
            ) : null}
          </div>
        ) : null}

        {resource.type === 'audit' ? (
          <div className="flex flex-col gap-4">
            <KeyValueSheet
              rows={[
                {
                  label: '状态',
                  value: (
                    <Badge tone={resource.item.succeeded ? 'green' : 'red'} size="small">
                      {resource.item.succeeded ? '成功' : '失败'}
                    </Badge>
                  ),
                },
                { label: '操作动作', value: <span className="system-xs-semibold">{resource.item.action}</span> },
                { label: '操作人', value: resource.item.operator_name },
                { label: '来源', value: resource.item.source },
                {
                  label: '目标资源',
                  value: `${resource.item.namespace ? `${resource.item.namespace} / ` : ''}${resource.item.resource_kind} ${resource.item.resource_name}`,
                },
                { label: '变更摘要', value: resource.item.summary },
                {
                  label: '时间',
                  value: <span className="tabular-nums">{formatRelative(resource.item.created_at)}</span>,
                },
              ]}
            />
            {resource.item.before_snapshot || resource.item.after_snapshot ? (
              <Button variant="primary" onClick={() => openAuditDiffTab(clusterId, resource.item)}>
                <span className="icon-[ri--git-commit-line] size-4" />
                在底部 Dock 对比 Before / After 快照
              </Button>
            ) : null}
          </div>
        ) : null}
      </div>
    </aside>
  )
}
