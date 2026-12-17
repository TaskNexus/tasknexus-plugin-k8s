import { useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useNavigate, useParams } from 'react-router'
import {
  Badge,
  Button,
  Card,
  CodeEditor,
  EmptyState,
  Loading,
  PageBody,
  PageHeader,
  StatusDot,
  Tabs,
  errorMessage,
  formatRelative,
  toast,
  useCurrentProjectId,
  usePermission,
} from '@tasknexus/plugin-sdk'
import { ApplyYamlDialog } from '@/features/console/components/apply-yaml-dialog'
import { PodExecTerminal } from '@/features/console/components/pod-exec-terminal'
import { PodLogViewer } from '@/features/console/components/pod-log-viewer'
import { ProdConfirmDialog } from '@/features/console/components/prod-confirm-dialog'
import { k8sApi, k8sKeys } from '@/service/k8s-api'

type DetailTab = 'logs' | 'exec' | 'events' | 'revisions' | 'yaml'

export default function K8sWorkloadDetailPage() {
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const currentProjectId = useCurrentProjectId()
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

  const canOperate = usePermission('k8s.operate', currentProjectId)
  const canApply = usePermission('k8s.apply', currentProjectId)
  const canDelete = usePermission('k8s.delete', currentProjectId)
  const canExec = usePermission('k8s.exec', currentProjectId)

  const [activeTab, setActiveTab] = useState<DetailTab>('logs')
  const [selectedPodName, setSelectedPodName] = useState('')
  const [yamlDialogOpen, setYamlDialogOpen] = useState(false)
  const [rollbackRevision, setRollbackRevision] = useState<number | null>(null)
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false)

  const clustersQuery = useQuery({
    queryKey: k8sKeys.clusters(currentProjectId),
    queryFn: () => k8sApi.listClusters(currentProjectId),
  })
  const activeCluster = (clustersQuery.data ?? []).find((item) => item.id === clusterId)
  const requireProdConfirm = Boolean(activeCluster?.environment === 'prod' && activeCluster?.require_prod_confirm)

  const detailQuery = useQuery({
    queryKey: k8sKeys.workloadDetail(clusterId, namespace, kind, name, currentProjectId),
    queryFn: () => k8sApi.getWorkloadDetail(clusterId, namespace, kind, name, currentProjectId),
    enabled: Boolean(clusterId && namespace && name),
  })

  const diagnoseQuery = useQuery({
    queryKey: k8sKeys.diagnose(clusterId, namespace, kind, name),
    queryFn: () => k8sApi.diagnoseWorkload(clusterId, namespace, kind, name, currentProjectId),
    enabled: Boolean(clusterId && namespace && name),
  })

  const pods = detailQuery.data?.pods ?? []
  useEffect(() => {
    if (pods.length === 0) {
      return
    }
    if (!selectedPodName || !pods.some((item) => item.name === selectedPodName)) {
      const abnormal = pods.find((item) => !item.healthy)
      setSelectedPodName((abnormal ?? pods[0]).name)
    }
  }, [pods, selectedPodName])

  const selectedPod = pods.find((item) => item.name === selectedPodName) ?? pods[0]
  const podContainers = selectedPod ? selectedPod.containers.map((item) => item.name) : []

  const refreshDetail = () => {
    void queryClient.invalidateQueries({
      queryKey: k8sKeys.workloadDetail(clusterId, namespace, kind, name, currentProjectId),
    })
    void queryClient.invalidateQueries({
      queryKey: k8sKeys.diagnose(clusterId, namespace, kind, name),
    })
  }

  const restartMutation = useMutation({
    mutationFn: () => k8sApi.restartWorkload(clusterId, namespace, kind, name, currentProjectId),
    onSuccess: () => {
      toast.success(`已触发 ${kind}/${name} 滚动重启。`)
      refreshDetail()
    },
    onError: (error) => toast.error(errorMessage(error, '滚动重启失败。')),
  })

  const rollbackMutation = useMutation({
    mutationFn: (confirmName: string) =>
      k8sApi.rollbackWorkload(clusterId, namespace, kind, name, rollbackRevision ?? undefined, confirmName, currentProjectId),
    onSuccess: (result) => {
      toast.success(`已回滚至 Revision #${result.rolled_back_to_revision}。`)
      setRollbackRevision(null)
      refreshDetail()
    },
    onError: (error) => toast.error(errorMessage(error, '回滚失败。')),
  })

  const deleteMutation = useMutation({
    mutationFn: (confirmName: string) =>
      k8sApi.deleteWorkload(clusterId, namespace, kind, name, confirmName, currentProjectId),
    onSuccess: () => {
      toast.success(`已删除工作负载 ${kind}/${name}。`)
      navigate(`/k8s?clusterId=${clusterId}&namespace=${encodeURIComponent(namespace)}`)
    },
    onError: (error) => toast.error(errorMessage(error, '删除工作负载失败。')),
  })

  if (detailQuery.isLoading) {
    return (
      <PageBody>
        <Loading label="正在加载工作负载详情与排障数据..." />
      </PageBody>
    )
  }

  const detail = detailQuery.data
  if (!detail) {
    return (
      <PageBody>
        <EmptyState
          icon="icon-[ri--error-warning-line]"
          title="未能加载工作负载详情"
          description={detailQuery.error ? errorMessage(detailQuery.error) : '请确认目标资源是否存在。'}
          action={<Button onClick={() => navigate('/k8s')}>返回控制台</Button>}
        />
      </PageBody>
    )
  }

  const workload = detail.workload
  const diagnosis = diagnoseQuery.data

  return (
    <div className="flex min-h-full flex-col">
      <PageHeader
        title={`${workload.name}`}
        description={`Kubernetes / ${activeCluster?.name ?? clusterId} / ${namespace} / ${kind}${
          workload.revision ? ` · Rev #${workload.revision}` : ''
        }`}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <Button
              size="small"
              variant="secondary"
              onClick={() => navigate(`/k8s?clusterId=${clusterId}&namespace=${encodeURIComponent(namespace)}`)}
            >
              返回列表
            </Button>
            {canOperate ? (
              <Button size="small" variant="secondary" loading={restartMutation.isPending} onClick={() => restartMutation.mutate()}>
                滚动重启
              </Button>
            ) : null}
            {canApply ? (
              <Button size="small" variant="secondary" onClick={() => setYamlDialogOpen(true)}>
                编辑 YAML
              </Button>
            ) : null}
            {canDelete ? (
              <Button size="small" variant="ghost" tone="destructive" onClick={() => setDeleteDialogOpen(true)}>
                删除
              </Button>
            ) : null}
          </div>
        }
      />

      <PageBody>
        <div className="flex flex-col gap-4">
          <div className="grid grid-cols-1 gap-4 xl:grid-cols-12">
            <Card className="overflow-hidden xl:col-span-8">
              <div className="flex items-center justify-between border-b border-divider-regular px-4 py-3">
                <div className="flex items-center gap-2">
                  <span className="text-sm font-medium text-text-primary">Pod 实例列表 ({pods.length})</span>
                  <Badge tone={workload.health === 'healthy' ? 'green' : 'red'} size="small">
                    {workload.ready_replicas}/{workload.desired_replicas} Ready
                  </Badge>
                </div>
                <Button size="small" variant="ghost" onClick={refreshDetail}>
                  刷新状态
                </Button>
              </div>
              <div className="overflow-x-auto">
                <table className="w-full border-collapse text-left text-xs">
                  <thead>
                    <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                      <th className="px-4 py-2.5 font-medium">Pod 名称</th>
                      <th className="px-4 py-2.5 font-medium">状态</th>
                      <th className="px-4 py-2.5 font-medium">重启</th>
                      <th className="px-4 py-2.5 font-medium">退出原因 / 节点</th>
                      <th className="px-4 py-2.5 text-right font-medium">快捷排障</th>
                    </tr>
                  </thead>
                  <tbody>
                    {pods.map((pod) => {
                      const isSelected = pod.name === selectedPod?.name
                      return (
                        <tr
                          key={pod.name}
                          onClick={() => setSelectedPodName(pod.name)}
                          className={`cursor-pointer border-b border-divider-subtle transition-colors ${
                            isSelected ? 'bg-state-accent-active' : 'hover:bg-background-default-hover'
                          }`}
                        >
                          <td className="px-4 py-3 font-medium text-text-primary">{pod.name}</td>
                          <td className="px-4 py-3">
                            <Badge tone={pod.healthy ? 'green' : 'red'} size="small">
                              <StatusDot tone={pod.healthy ? 'success' : 'error'} />
                              <span className="ml-1">
                                {pod.status} ({pod.ready})
                              </span>
                            </Badge>
                          </td>
                          <td className={`px-4 py-3 tabular-nums ${pod.restarts > 0 ? 'font-semibold text-text-destructive' : ''}`}>
                            {pod.restarts}
                          </td>
                          <td className="px-4 py-3 text-text-secondary">
                            {pod.last_termination
                              ? `${pod.last_termination.reason} (Exit ${pod.last_termination.exit_code})`
                              : pod.node_name || '-'}
                          </td>
                          <td className="px-4 py-3 text-right">
                            <div className="flex justify-end gap-1.5">
                              <Button
                                size="small"
                                variant="ghost"
                                onClick={(event) => {
                                  event.stopPropagation()
                                  setSelectedPodName(pod.name)
                                  setActiveTab('logs')
                                }}
                              >
                                日志
                              </Button>
                              {canExec ? (
                                <Button
                                  size="small"
                                  variant="ghost"
                                  onClick={(event) => {
                                    event.stopPropagation()
                                    setSelectedPodName(pod.name)
                                    setActiveTab('exec')
                                  }}
                                >
                                  终端
                                </Button>
                              ) : null}
                            </div>
                          </td>
                        </tr>
                      )
                    })}
                  </tbody>
                </table>
              </div>
            </Card>

            <Card className="flex flex-col justify-between border-t-2 border-t-state-accent-solid p-4 xl:col-span-4">
              <div className="flex flex-col gap-3">
                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-1.5 text-sm font-semibold text-text-primary">
                    <span className="icon-[ri--sparkling-2-line] h-4 w-4 text-text-accent" />
                    <span>智能故障诊断</span>
                  </div>
                  <Badge tone="blue" size="small">
                    Logs + Events
                  </Badge>
                </div>

                {diagnoseQuery.isLoading ? (
                  <Loading label="正在聚合 Pod 状态、Events 与日志..." />
                ) : diagnosis ? (
                  <div className="flex flex-col gap-2 text-xs">
                    {diagnosis.findings.map((finding, index) => (
                      <div key={index} className="rounded-lg bg-background-section p-2.5 leading-5 text-text-primary">
                        {finding}
                      </div>
                    ))}
                    {diagnosis.suggestions.map((suggestion, index) => (
                      <div key={index} className="text-text-secondary">
                        · {suggestion}
                      </div>
                    ))}
                  </div>
                ) : null}
              </div>

              {diagnosis?.rollback_candidate && canOperate ? (
                <div className="mt-4 flex flex-wrap gap-2 border-t border-divider-subtle pt-3">
                  <Button
                    size="small"
                    onClick={() => setRollbackRevision(diagnosis.rollback_candidate!.revision)}
                  >
                    回滚至 Rev #{diagnosis.rollback_candidate.revision}
                  </Button>
                  <Button size="small" variant="secondary" onClick={() => setActiveTab('revisions')}>
                    查看历史版本
                  </Button>
                </div>
              ) : null}
            </Card>
          </div>

          <Card className="overflow-hidden">
            <div className="border-b border-divider-regular px-4 pt-2">
              <Tabs
                value={activeTab}
                onChange={setActiveTab}
                items={[
                  { value: 'logs', label: '实时日志 (SSE)' },
                  { value: 'exec', label: 'Web Exec 终端' },
                  { value: 'events', label: `Events 事件 (${detail.events.length})` },
                  { value: 'revisions', label: `Rollout 历史 (${detail.revisions.length})` },
                  { value: 'yaml', label: 'YAML 定义' },
                ]}
              />
            </div>

            <div className="p-4">
              {activeTab === 'logs' ? (
                selectedPod ? (
                  <PodLogViewer
                    clusterId={clusterId}
                    namespace={namespace}
                    podName={selectedPod.name}
                    containers={podContainers}
                    projectId={currentProjectId}
                    initialPrevious={!selectedPod.healthy && selectedPod.restarts > 0}
                  />
                ) : (
                  <EmptyState icon="icon-[ri--terminal-line]" title="当前没有可查看日志的 Pod" />
                )
              ) : null}

              {activeTab === 'exec' ? (
                canExec && selectedPod ? (
                  <PodExecTerminal
                    clusterId={clusterId}
                    namespace={namespace}
                    podName={selectedPod.name}
                    containers={podContainers}
                    projectId={currentProjectId}
                  />
                ) : (
                  <EmptyState
                    icon="icon-[ri--lock-line]"
                    title={canExec ? '请先选择一个运行中的 Pod' : '缺少容器 Web Exec 权限（k8s.exec）'}
                  />
                )
              ) : null}

              {activeTab === 'events' ? (
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-3 py-2 font-medium">级别</th>
                        <th className="px-3 py-2 font-medium">原因</th>
                        <th className="px-3 py-2 font-medium">对象</th>
                        <th className="px-3 py-2 font-medium">详情</th>
                        <th className="px-3 py-2 font-medium">最近发生</th>
                      </tr>
                    </thead>
                    <tbody>
                      {detail.events.map((event) => (
                        <tr key={event.name} className="border-b border-divider-subtle">
                          <td className="px-3 py-2.5">
                            <Badge tone={event.type === 'Warning' ? 'orange' : 'gray'} size="small">
                              {event.type}
                            </Badge>
                          </td>
                          <td className="px-3 py-2.5 font-medium text-text-primary">{event.reason}</td>
                          <td className="px-3 py-2.5 text-text-secondary">
                            {event.involved_kind}/{event.involved_name}
                          </td>
                          <td className="px-3 py-2.5 text-text-secondary">{event.message}</td>
                          <td className="px-3 py-2.5 tabular-nums text-text-tertiary">
                            {event.last_timestamp ? formatRelative(event.last_timestamp) : '-'}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              ) : null}

              {activeTab === 'revisions' ? (
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-divider-regular bg-background-section text-text-tertiary">
                        <th className="px-3 py-2 font-medium">Revision</th>
                        <th className="px-3 py-2 font-medium">容器镜像</th>
                        <th className="px-3 py-2 font-medium">变更原因</th>
                        <th className="px-3 py-2 font-medium">创建时间</th>
                        <th className="px-3 py-2 text-right font-medium">操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {detail.revisions.map((item) => (
                        <tr key={item.revision} className="border-b border-divider-subtle">
                          <td className="px-3 py-2.5 font-semibold text-text-primary">#{item.revision}</td>
                          <td className="px-3 py-2.5 text-text-secondary">{item.images.join(', ')}</td>
                          <td className="px-3 py-2.5 text-text-secondary">{item.change_cause || '-'}</td>
                          <td className="px-3 py-2.5 tabular-nums text-text-tertiary">
                            {item.created_at ? formatRelative(item.created_at) : '-'}
                          </td>
                          <td className="px-3 py-2.5 text-right">
                            {canOperate && String(item.revision) !== workload.revision ? (
                              <Button
                                size="small"
                                variant="secondary"
                                onClick={() => setRollbackRevision(item.revision)}
                              >
                                回滚到此版本
                              </Button>
                            ) : (
                              <Badge tone="blue" size="small">
                                当前版本
                              </Badge>
                            )}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              ) : null}

              {activeTab === 'yaml' ? (
                <div className="flex flex-col gap-3">
                  <CodeEditor value={detail.yaml} onChange={() => undefined} language="yaml" readOnly minHeight={380} />
                  {canApply ? (
                    <div className="flex justify-end">
                      <Button onClick={() => setYamlDialogOpen(true)}>编辑并 Dry-Run 应用 YAML</Button>
                    </div>
                  ) : null}
                </div>
              ) : null}
            </div>
          </Card>
        </div>
      </PageBody>

      <ApplyYamlDialog
        open={yamlDialogOpen}
        onOpenChange={setYamlDialogOpen}
        clusterId={clusterId}
        namespace={namespace}
        projectId={currentProjectId}
        initialYaml={detail.yaml}
        title={`编辑 YAML · ${kind}/${name}`}
        onApplied={refreshDetail}
      />

      <ProdConfirmDialog
        open={rollbackRevision !== null}
        onOpenChange={(open) => {
          if (!open) {
            setRollbackRevision(null)
          }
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
        description={`删除操作不可撤销，请确认目标资源。`}
        resourceName={name}
        requireExactMatch={requireProdConfirm}
        loading={deleteMutation.isPending}
        onConfirm={(confirmName) => deleteMutation.mutate(confirmName)}
      />
    </div>
  )
}
