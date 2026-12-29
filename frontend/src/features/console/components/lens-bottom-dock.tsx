import { useEffect, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  Avatar,
  Badge,
  Button,
  CodeEditor,
  IconButton,
  Loading,
  cn,
  errorMessage,
  formatRelative,
  toast,
} from '@tasknexus/plugin-sdk'
import { PodExecTerminal } from '@/features/console/components/pod-exec-terminal'
import { PodLogViewer } from '@/features/console/components/pod-log-viewer'
import { useK8sDockStore, type DockTab } from '@/features/console/k8s-dock-store'
import { k8sApi, k8sKeys, type K8sApplyItemResult, type K8sAuditLogItem } from '@/service/k8s-api'

const DEFAULT_APPLY_TEMPLATE = `apiVersion: v1
kind: ConfigMap
metadata:
  name: example-config
data:
  APP_ENV: staging
`

function YamlDockTabContent({
  tab,
  projectId,
  canApply,
}: {
  tab: Extract<DockTab, { kind: 'yaml' }>
  projectId?: number | string | null
  canApply: boolean
}) {
  const queryClient = useQueryClient()
  const [yamlContent, setYamlContent] = useState(tab.initialYaml ?? DEFAULT_APPLY_TEMPLATE)
  const [initialized, setInitialized] = useState(Boolean(tab.initialYaml || !tab.resourceName))
  const [loadingDryRun, setLoadingDryRun] = useState(false)
  const [loadingApply, setLoadingApply] = useState(false)
  const [previewResults, setPreviewResults] = useState<K8sApplyItemResult[]>([])

  const resourceYamlQuery = useQuery({
    queryKey: k8sKeys.resourceYaml(
      tab.clusterId,
      tab.namespace,
      tab.resourceKind ?? '',
      tab.resourceName ?? '',
      projectId,
    ),
    queryFn: () =>
      k8sApi.getResourceYaml(
        tab.clusterId,
        tab.namespace,
        tab.resourceKind!,
        tab.resourceName!,
        projectId,
      ),
    enabled: Boolean(tab.resourceKind && tab.resourceName && !tab.initialYaml),
  })

  useEffect(() => {
    if (!initialized && resourceYamlQuery.data?.yaml) {
      setYamlContent(resourceYamlQuery.data.yaml)
      setInitialized(true)
    }
  }, [initialized, resourceYamlQuery.data])

  const handleDryRun = async () => {
    setLoadingDryRun(true)
    try {
      const response = await k8sApi.applyYaml(tab.clusterId, tab.namespace, yamlContent, true, projectId)
      setPreviewResults(response.results)
      toast.success(`Server-Side Dry-Run 校验通过，共 ${response.results.length} 个资源对象。`)
    } catch (error) {
      toast.error(errorMessage(error, 'Dry-Run 校验失败。'))
    } finally {
      setLoadingDryRun(false)
    }
  }

  const handleApply = async () => {
    setLoadingApply(true)
    try {
      const response = await k8sApi.applyYaml(tab.clusterId, tab.namespace, yamlContent, false, projectId)
      toast.success(`已成功应用 ${response.results.length} 个资源对象。`)
      setPreviewResults(response.results)
      void queryClient.invalidateQueries({ queryKey: k8sKeys.all })
    } catch (error) {
      toast.error(errorMessage(error, '应用 YAML 清单失败。'))
    } finally {
      setLoadingApply(false)
    }
  }

  if (resourceYamlQuery.isLoading && !initialized) {
    return (
      <div className="flex h-full items-center justify-center">
        <Loading label="正在拉取资源 YAML 定义..." />
      </div>
    )
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-divider-subtle bg-background-section px-3 py-1.5">
        <div className="flex items-center gap-2 text-text-secondary system-xs-regular">
          <Badge tone="blue" size="small">
            ns: {tab.namespace}
          </Badge>
          <span>
            {tab.resourceKind && tab.resourceName
              ? `${tab.resourceKind} / ${tab.resourceName}`
              : '新建或更新多文档 Kubernetes YAML 清单'}
          </span>
        </div>
        <div className="flex items-center gap-1.5">
          <Button size="small" variant="secondary" loading={loadingDryRun} onClick={() => void handleDryRun()}>
            Dry-Run 预检 Diff
          </Button>
          {canApply ? (
            <Button size="small" variant="primary" loading={loadingApply} onClick={() => void handleApply()}>
              确认应用 YAML
            </Button>
          ) : null}
        </div>
      </div>

      <div className="grid min-h-0 flex-1 grid-cols-1 divide-y divide-divider-regular lg:grid-cols-2 lg:divide-x lg:divide-y-0">
        <div className="flex min-h-0 flex-col overflow-auto bg-components-panel-bg">
          <CodeEditor
            value={yamlContent}
            onChange={setYamlContent}
            language="yaml"
            readOnly={!canApply}
            minHeight={240}
          />
        </div>
        <div className="flex min-h-0 flex-col overflow-auto bg-background-default-subtle p-3">
          <div className="mb-2 flex items-center justify-between">
            <span className="text-text-tertiary system-xs-semibold">Server-Side Dry-Run 变更预览</span>
            {previewResults.length > 0 ? (
              <Badge tone="green" size="small" className="tabular-nums">
                {previewResults.length} 个资源
              </Badge>
            ) : null}
          </div>
          {previewResults.length === 0 ? (
            <div className="flex flex-1 items-center justify-center rounded-lg border border-dashed border-divider-regular p-6 text-center text-text-tertiary system-xs-regular">
              点击右上角「Dry-Run 预检 Diff」校验 YAML 语法并对比集群现网差异。
            </div>
          ) : (
            <div className="flex flex-col gap-2.5">
              {previewResults.map((item) => (
                <div
                  key={`${item.kind}-${item.namespace}-${item.name}`}
                  className="overflow-hidden rounded-lg border border-divider-regular bg-components-panel-bg"
                >
                  <div className="flex items-center justify-between border-b border-divider-subtle bg-background-section px-2.5 py-1.5 system-xs-medium">
                    <span className="text-text-primary">
                      {item.kind} / {item.name}（{item.namespace}）
                    </span>
                    <Badge tone={item.operation === 'create' ? 'green' : 'blue'} size="small">
                      {item.operation === 'create' ? '新建' : '更新'}
                    </Badge>
                  </div>
                  <pre className="max-h-60 overflow-auto p-2.5 code-xs-regular">
                    {item.diff ? (
                      item.diff.split('\n').map((line, index) => (
                        <div
                          key={index}
                          className={cn(
                            'px-1',
                            line.startsWith('+') && !line.startsWith('+++')
                              ? 'bg-state-success-hover text-text-success'
                              : line.startsWith('-') && !line.startsWith('---')
                                ? 'bg-state-destructive-hover text-text-destructive'
                                : 'text-text-secondary',
                          )}
                        >
                          {line}
                        </div>
                      ))
                    ) : (
                      <span className="text-text-tertiary">无内容变更</span>
                    )}
                  </pre>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  )
}

function AuditDiffDockContent({ auditLog }: { auditLog: K8sAuditLogItem }) {
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-divider-subtle bg-background-section px-3 py-1.5 system-xs-regular">
        <div className="flex flex-wrap items-center gap-2">
          <Badge tone={auditLog.succeeded ? 'green' : 'red'} size="small">
            {auditLog.succeeded ? '执行成功' : '执行失败'}
          </Badge>
          <span className="text-text-primary system-xs-semibold">{auditLog.action}</span>
          <span className="text-text-secondary">
            {auditLog.namespace ? `${auditLog.namespace} / ` : ''}
            {auditLog.resource_kind} {auditLog.resource_name}
          </span>
        </div>
        <div className="flex items-center gap-2 text-text-tertiary tabular-nums">
          <span className="inline-flex items-center gap-1.5">
            <span>操作人：</span>
            {auditLog.operator ? (
              <Avatar
                name={auditLog.operator_name}
                src={auditLog.operator_avatar_url}
                size={16}
                className="rounded-full"
              />
            ) : null}
            <span>{auditLog.operator_name}</span>
          </span>
          <span>·</span>
          <span>来源：{auditLog.source}</span>
          <span>·</span>
          <span>{formatRelative(auditLog.created_at)}</span>
        </div>
      </div>

      {auditLog.error_message ? (
        <div className="shrink-0 border-b border-state-destructive-border bg-state-destructive-hover px-3 py-1.5 text-text-destructive system-xs-regular">
          失败详情：{auditLog.error_message}
        </div>
      ) : null}

      <div className="grid min-h-0 flex-1 grid-cols-1 gap-3 overflow-auto p-3 lg:grid-cols-2">
        <div className="flex min-h-0 flex-col overflow-hidden rounded-lg border border-divider-regular bg-components-panel-bg">
          <div className="shrink-0 border-b border-divider-subtle bg-state-destructive-hover px-3 py-1.5 text-text-destructive system-xs-semibold">
            Before Snapshot（变更前）
          </div>
          <pre className="min-h-0 flex-1 overflow-auto p-3 text-text-secondary code-xs-regular">
            {auditLog.before_snapshot || '无变更前快照'}
          </pre>
        </div>
        <div className="flex min-h-0 flex-col overflow-hidden rounded-lg border border-divider-regular bg-components-panel-bg">
          <div className="shrink-0 border-b border-divider-subtle bg-state-success-hover px-3 py-1.5 text-text-success system-xs-semibold">
            After Snapshot（变更后）
          </div>
          <pre className="min-h-0 flex-1 overflow-auto p-3 text-text-secondary code-xs-regular">
            {auditLog.after_snapshot || '无变更后快照'}
          </pre>
        </div>
      </div>
    </div>
  )
}

function tabIcon(kind: DockTab['kind']): string {
  if (kind === 'exec') return 'icon-[ri--terminal-box-line]'
  if (kind === 'logs') return 'icon-[ri--file-text-line]'
  if (kind === 'audit-diff') return 'icon-[ri--git-commit-line]'
  return 'icon-[ri--code-s-slash-line]'
}

export function LensBottomDock({
  clusterId,
  namespace,
  projectId,
  canApply,
}: {
  clusterId: number | null
  namespace: string
  projectId?: number | string | null
  canApply: boolean
}) {
  const tabs = useK8sDockStore((state) => state.tabs)
  const activeTabId = useK8sDockStore((state) => state.activeTabId)
  const mode = useK8sDockStore((state) => state.mode)
  const height = useK8sDockStore((state) => state.height)
  const setActiveTab = useK8sDockStore((state) => state.setActiveTab)
  const closeTab = useK8sDockStore((state) => state.closeTab)
  const setMode = useK8sDockStore((state) => state.setMode)
  const setHeight = useK8sDockStore((state) => state.setHeight)
  const openYamlTab = useK8sDockStore((state) => state.openYamlTab)
  const draggingRef = useRef(false)

  useEffect(() => {
    const handleMouseMove = (event: MouseEvent) => {
      if (!draggingRef.current) {
        return
      }
      const nextHeight = window.innerHeight - event.clientY
      setHeight(nextHeight)
    }
    const handleMouseUp = () => {
      draggingRef.current = false
    }
    window.addEventListener('mousemove', handleMouseMove)
    window.addEventListener('mouseup', handleMouseUp)
    return () => {
      window.removeEventListener('mousemove', handleMouseMove)
      window.removeEventListener('mouseup', handleMouseUp)
    }
  }, [setHeight])

  const isExpanded = mode !== 'collapsed' && tabs.length > 0

  return (
    <section
      aria-label="Lens 底部排障工作台"
      style={
        mode === 'maximized' && tabs.length > 0
          ? { height: '72vh' }
          : isExpanded
            ? { height }
            : undefined
      }
      className={cn(
        'mx-4 mb-2 flex shrink-0 flex-col overflow-hidden rounded-xl border-[0.5px] border-components-panel-border bg-components-panel-bg shadow-xs',
        !isExpanded && 'h-9',
      )}
    >
      {isExpanded ? (
        <div
          role="separator"
          aria-orientation="horizontal"
          onMouseDown={() => {
            draggingRef.current = true
          }}
          className="h-1 shrink-0 cursor-row-resize bg-transparent transition-colors hover:bg-state-accent-solid/60"
        />
      ) : null}

      <div className="flex h-9 shrink-0 items-center justify-between gap-2 border-b border-divider-subtle bg-background-section-burn px-2">
        <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto scrollbar-none">
          {tabs.length === 0 ? (
            <span className="px-2 text-text-tertiary system-xs-regular">
              Dock 工作台 · 点击任意 Pod 的日志 / 终端或应用 YAML 将在此多标签打开
            </span>
          ) : (
            tabs.map((tab) => {
              const active = tab.id === activeTabId && isExpanded
              return (
                <div
                  key={tab.id}
                  onClick={() => setActiveTab(tab.id)}
                  className={cn(
                    'group flex h-7 max-w-[240px] shrink-0 cursor-pointer items-center gap-1.5 rounded-md px-2 transition-colors system-xs-medium',
                    active
                      ? 'bg-components-panel-bg text-text-primary shadow-xs'
                      : 'text-text-tertiary hover:bg-state-base-hover hover:text-text-secondary',
                  )}
                >
                  <span className={cn(tabIcon(tab.kind), 'size-3.5 shrink-0', active && 'text-text-accent')} />
                  <span className="truncate">{tab.title}</span>
                  <button
                    type="button"
                    aria-label={`关闭 ${tab.title}`}
                    onClick={(event) => {
                      event.stopPropagation()
                      closeTab(tab.id)
                    }}
                    className="ml-0.5 flex size-4 items-center justify-center rounded text-text-tertiary hover:bg-state-base-hover-alt hover:text-text-primary"
                  >
                    <span className="icon-[ri--close-line] size-3" />
                  </button>
                </div>
              )
            })
          )}

          {canApply && clusterId && namespace ? (
            <button
              type="button"
              title="新建 Apply YAML 标签页"
              onClick={() => openYamlTab({ clusterId, namespace })}
              className="flex size-6 shrink-0 items-center justify-center rounded-md text-text-tertiary hover:bg-state-base-hover hover:text-text-primary"
            >
              <span className="icon-[ri--add-line] size-4" />
            </button>
          ) : null}
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          {tabs.length > 0 ? (
            <>
              <IconButton
                icon={isExpanded ? 'icon-[ri--subtract-line]' : 'icon-[ri--arrow-up-s-line]'}
                label={isExpanded ? '折叠 Dock' : '展开 Dock'}
                onClick={() => setMode(isExpanded ? 'collapsed' : 'open')}
              />
              <IconButton
                icon={mode === 'maximized' ? 'icon-[ri--fullscreen-exit-line]' : 'icon-[ri--fullscreen-line]'}
                label={mode === 'maximized' ? '还原 Dock 高度' : '最大化 Dock'}
                onClick={() => setMode(mode === 'maximized' ? 'open' : 'maximized')}
              />
            </>
          ) : null}
        </div>
      </div>

      {tabs.length > 0 ? (
        <div className={cn('min-h-0 flex-1 overflow-hidden', !isExpanded && 'hidden')}>
          {tabs.map((tab) => {
            const visible = tab.id === activeTabId && isExpanded
            return (
              <div key={tab.id} className={cn('h-full min-h-0', !visible && 'hidden')}>
                {tab.kind === 'logs' ? (
                  <PodLogViewer
                    clusterId={tab.clusterId}
                    namespace={tab.namespace}
                    podName={tab.podName}
                    containers={tab.containers}
                    projectId={projectId}
                    initialPrevious={tab.initialPrevious}
                    fillHeight
                  />
                ) : null}
                {tab.kind === 'exec' ? (
                  <PodExecTerminal
                    clusterId={tab.clusterId}
                    namespace={tab.namespace}
                    podName={tab.podName}
                    containers={tab.containers}
                    projectId={projectId}
                    fillHeight
                  />
                ) : null}
                {tab.kind === 'yaml' ? (
                  <YamlDockTabContent tab={tab} projectId={projectId} canApply={canApply} />
                ) : null}
                {tab.kind === 'audit-diff' ? <AuditDiffDockContent auditLog={tab.auditLog} /> : null}
              </div>
            )
          })}
        </div>
      ) : null}
    </section>
  )
}
