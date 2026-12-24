import { useMemo, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import {
  Badge,
  CodeEditor,
  Field,
  Input,
  Panel,
  Select,
  Switch,
  TemplateInput,
  compileStagesToCells,
  createStageActivityCell,
  type ComponentDefinition,
  type PluginNodeConfigPanelProps,
  type PluginWorkflowDesignerExtension,
  type WorkflowStageItem,
  type WorkflowStageLayoutMeta,
} from '@tasknexus/plugin-sdk'
import { EnvironmentBadge } from '@/features/console/components/k8s-primitives'
import { k8sApi, k8sKeys, type K8sWorkloadKind } from '@/service/k8s-api'

function asText(value: unknown, fallback = ''): string {
  return value === undefined || value === null ? fallback : String(value)
}

function asBool(value: unknown, fallback = false): boolean {
  if (value === undefined || value === null || value === '') {
    return fallback
  }
  if (typeof value === 'boolean') {
    return value
  }
  return ['1', 'true', 'yes', 'on'].includes(String(value).toLowerCase())
}

function PanelGroup({
  title,
  badge,
  children,
}: {
  title: string
  badge?: ReactNode
  children: ReactNode
}) {
  return (
    <Panel className="flex flex-col gap-3 p-3">
      <div className="flex items-center justify-between gap-2 border-b border-divider-subtle pb-1.5">
        <span className="text-text-tertiary system-2xs-semibold-uppercase">{title}</span>
        {badge}
      </div>
      {children}
    </Panel>
  )
}

function useClusterAndNamespaceOptions(
  projectId: number | string | null | undefined,
  clusterSlug: string,
  namespace: string,
  workloadKind: K8sWorkloadKind,
) {
  const clustersQuery = useQuery({
    queryKey: k8sKeys.clusters(projectId),
    queryFn: () => k8sApi.listClusters(projectId),
  })
  const clusters = clustersQuery.data ?? []
  const selectedCluster = clusters.find(
    (item) => item.slug === clusterSlug || String(item.id) === clusterSlug,
  )

  const namespacesQuery = useQuery({
    queryKey: k8sKeys.namespaces(selectedCluster?.id ?? 0, projectId),
    queryFn: () => k8sApi.listNamespaces(selectedCluster!.id, projectId),
    enabled: Boolean(selectedCluster?.id),
  })

  const isTemplateNamespace = namespace.includes('${')
  const workloadsQuery = useQuery({
    queryKey: k8sKeys.workloads(selectedCluster?.id ?? 0, namespace, workloadKind, projectId),
    queryFn: () => k8sApi.listWorkloads(selectedCluster!.id, namespace, workloadKind, projectId),
    enabled: Boolean(selectedCluster?.id && namespace && !isTemplateNamespace),
  })

  return {
    clusters,
    selectedCluster,
    namespaces: namespacesQuery.data?.namespaces ?? [],
    workloads: workloadsQuery.data ?? [],
  }
}

export function K8sSetImageNodePanel({
  projectId,
  inputs,
  readOnly,
  onInputChange,
}: PluginNodeConfigPanelProps) {
  const cluster = asText(inputs.cluster)
  const namespace = asText(inputs.namespace, 'default')
  const workloadKind = (asText(inputs.workload_kind, 'Deployment') as K8sWorkloadKind) || 'Deployment'
  const workloadName = asText(inputs.workload_name)
  const container = asText(inputs.container)
  const image = asText(inputs.image)

  const { clusters, selectedCluster, namespaces, workloads } = useClusterAndNamespaceOptions(
    projectId,
    cluster,
    namespace,
    workloadKind,
  )

  const matchedWorkload = useMemo(
    () => workloads.find((item) => item.name === workloadName),
    [workloads, workloadName],
  )
  const matchedContainer = matchedWorkload?.containers.find((item) => item.name === container)

  return (
    <div className="flex flex-col gap-3">
      <PanelGroup
        title="1. 目标工作负载"
        badge={selectedCluster ? <EnvironmentBadge environment={selectedCluster.environment} /> : null}
      >
        <Field label="目标集群" required>
          <Select
            value={cluster}
            disabled={readOnly}
            onChange={(value) => onInputChange('cluster', String(value))}
            placeholder="选择已接入集群"
            options={clusters.map((item) => ({
              value: item.slug,
              label: item.environment ? `${item.name} (${item.environment.toUpperCase()})` : item.name,
            }))}
          />
        </Field>

        <div className="grid grid-cols-2 gap-2">
          <Field label="命名空间" required>
            {namespaces.length > 0 && !namespace.includes('${') ? (
              <Select
                value={namespace}
                disabled={readOnly}
                onChange={(value) => onInputChange('namespace', String(value))}
                options={namespaces.map((item) => ({ value: item, label: item }))}
              />
            ) : (
              <TemplateInput
                value={namespace}
                disabled={readOnly}
                onChange={(value) => onInputChange('namespace', value)}
                placeholder="例如：game-prod 或 ${k8s_namespace}"
              />
            )}
          </Field>
          <Field label="工作负载类型">
            <Select
              value={workloadKind}
              disabled={readOnly}
              onChange={(value) => onInputChange('workload_kind', String(value))}
              options={[
                { value: 'Deployment', label: 'Deployment' },
                { value: 'StatefulSet', label: 'StatefulSet' },
                { value: 'DaemonSet', label: 'DaemonSet' },
              ]}
            />
          </Field>
        </div>

        <Field label="工作负载名称" required>
          {workloads.length > 0 && !workloadName.includes('${') ? (
            <Select
              value={workloadName}
              disabled={readOnly}
              onChange={(value) => onInputChange('workload_name', String(value))}
              options={workloads.map((item) => ({
                value: item.name,
                label: `${item.name} (${item.ready_replicas}/${item.desired_replicas})`,
              }))}
            />
          ) : (
            <TemplateInput
              value={workloadName}
              disabled={readOnly}
              onChange={(value) => onInputChange('workload_name', value)}
              placeholder="例如：game-lobby-api"
            />
          )}
        </Field>

        {matchedWorkload ? (
          <div className="flex flex-col gap-1 rounded-lg bg-state-accent-active px-2.5 py-2 system-xs-regular">
            <div className="flex items-center justify-between gap-2">
              <span className="text-text-accent system-xs-semibold">线上实时状态预览</span>
              <Badge tone={matchedWorkload.health === 'healthy' ? 'green' : 'red'} size="small">
                {matchedWorkload.ready_replicas}/{matchedWorkload.desired_replicas} Ready
              </Badge>
            </div>
            {matchedContainer ? (
              <div className="truncate text-text-secondary">
                容器 {matchedContainer.name} 当前镜像：{matchedContainer.image}
              </div>
            ) : null}
          </div>
        ) : null}
      </PanelGroup>

      <PanelGroup title="2. 容器与目标镜像">
        <Field label="容器名称" required>
          {matchedWorkload && matchedWorkload.containers.length > 0 ? (
            <Select
              value={container}
              disabled={readOnly}
              onChange={(value) => onInputChange('container', String(value))}
              options={matchedWorkload.containers.map((item) => ({ value: item.name, label: item.name }))}
            />
          ) : (
            <Input
              value={container}
              disabled={readOnly}
              onChange={(event) => onInputChange('container', event.target.value)}
              placeholder="例如：api"
            />
          )}
        </Field>

        <Field label="目标镜像地址" required>
          <TemplateInput
            value={image}
            disabled={readOnly}
            onChange={(value) => onInputChange('image', value)}
            placeholder="例如：registry.cn-hangzhou.aliyuncs.com/ns/app:${image_tag}"
          />
        </Field>
      </PanelGroup>

      <PanelGroup title="3. 发布等待与自动回滚策略">
        <Switch
          size="sm"
          checked={asBool(inputs.wait_ready, true)}
          disabled={readOnly}
          onChange={(checked) => onInputChange('wait_ready', checked)}
          label="等待 Rollout 全部副本就绪"
        />
        <Switch
          size="sm"
          checked={asBool(inputs.rollback_on_failure, false)}
          disabled={readOnly}
          onChange={(checked) => onInputChange('rollback_on_failure', checked)}
          label="发布超时或失败时自动回滚至上一版本"
        />
        <Field label="超时时间（秒）">
          <Input
            type="number"
            min={30}
            value={asText(inputs.wait_timeout, '300')}
            disabled={readOnly}
            onChange={(event) => onInputChange('wait_timeout', Number(event.target.value) || 300)}
          />
        </Field>
      </PanelGroup>
    </div>
  )
}

export function K8sRolloutNodePanel({
  projectId,
  inputs,
  readOnly,
  onInputChange,
}: PluginNodeConfigPanelProps) {
  const cluster = asText(inputs.cluster)
  const namespace = asText(inputs.namespace, 'default')
  const workloadKind = (asText(inputs.workload_kind, 'Deployment') as K8sWorkloadKind) || 'Deployment'
  const action = asText(inputs.action, 'restart')
  const { clusters, selectedCluster } = useClusterAndNamespaceOptions(
    projectId,
    cluster,
    namespace,
    workloadKind,
  )

  return (
    <div className="flex flex-col gap-3">
      <PanelGroup
        title="1. 目标资源"
        badge={selectedCluster ? <EnvironmentBadge environment={selectedCluster.environment} /> : null}
      >
        <Field label="目标集群" required>
          <Select
            value={cluster}
            disabled={readOnly}
            onChange={(value) => onInputChange('cluster', String(value))}
            options={clusters.map((item) => ({
              value: item.slug,
              label: item.environment ? `${item.name} (${item.environment.toUpperCase()})` : item.name,
            }))}
          />
        </Field>
        <div className="grid grid-cols-2 gap-2">
          <Field label="命名空间" required>
            <TemplateInput
              value={namespace}
              disabled={readOnly}
              onChange={(value) => onInputChange('namespace', value)}
            />
          </Field>
          <Field label="工作负载名称" required>
            <TemplateInput
              value={asText(inputs.workload_name)}
              disabled={readOnly}
              onChange={(value) => onInputChange('workload_name', value)}
            />
          </Field>
        </div>
      </PanelGroup>

      <PanelGroup title="2. 发布控制动作">
        <Field label="发布动作">
          <Select
            value={action}
            disabled={readOnly}
            onChange={(value) => onInputChange('action', String(value))}
            options={[
              { value: 'restart', label: '滚动重启 (restart)' },
              { value: 'undo', label: '回滚历史版本 (undo)' },
              { value: 'scale', label: '调整副本数 (scale)' },
            ]}
          />
        </Field>
        {action === 'scale' ? (
          <Field label="目标副本数">
            <Input
              type="number"
              min={0}
              value={asText(inputs.replicas, '1')}
              disabled={readOnly}
              onChange={(event) => onInputChange('replicas', Number(event.target.value) || 0)}
            />
          </Field>
        ) : null}
        {action === 'undo' ? (
          <Field label="指定 Revision（留空回滚至上一版本）">
            <Input
              type="number"
              min={1}
              value={asText(inputs.revision)}
              disabled={readOnly}
              onChange={(event) =>
                onInputChange('revision', event.target.value ? Number(event.target.value) : '')
              }
            />
          </Field>
        ) : null}
      </PanelGroup>
    </div>
  )
}

export function K8sRunJobNodePanel({
  projectId,
  inputs,
  readOnly,
  onInputChange,
}: PluginNodeConfigPanelProps) {
  const cluster = asText(inputs.cluster)
  const namespace = asText(inputs.namespace, 'default')
  const { clusters, selectedCluster } = useClusterAndNamespaceOptions(
    projectId,
    cluster,
    namespace,
    'Deployment',
  )

  return (
    <div className="flex flex-col gap-3">
      <PanelGroup
        title="1. 目标集群与执行模式"
        badge={selectedCluster ? <EnvironmentBadge environment={selectedCluster.environment} /> : null}
      >
        <Field label="目标集群" required>
          <Select
            value={cluster}
            disabled={readOnly}
            onChange={(value) => onInputChange('cluster', String(value))}
            options={clusters.map((item) => ({
              value: item.slug,
              label: item.environment ? `${item.name} (${item.environment.toUpperCase()})` : item.name,
            }))}
          />
        </Field>
        <div className="grid grid-cols-2 gap-2">
          <Field label="命名空间" required>
            <TemplateInput
              value={namespace}
              disabled={readOnly}
              onChange={(value) => onInputChange('namespace', value)}
            />
          </Field>
          <Field label="执行模式">
            <Select
              value={asText(inputs.run_mode, 'auto')}
              disabled={readOnly}
              onChange={(value) => onInputChange('run_mode', String(value))}
              options={[
                { value: 'auto', label: 'auto（指纹一致跳过）' },
                { value: 'force', label: 'force（强制执行）' },
                { value: 'skip', label: 'skip（跳过）' },
              ]}
            />
          </Field>
        </div>
        <Field label="Job 名称前缀">
          <Input
            value={asText(inputs.job_name, 'tasknexus-job')}
            disabled={readOnly}
            onChange={(event) => onInputChange('job_name', event.target.value)}
          />
        </Field>
      </PanelGroup>

      <PanelGroup title="2. 派生模板与运行参数">
        <div className="grid grid-cols-2 gap-2">
          <Field label="源 Deployment（派生模板）">
            <TemplateInput
              value={asText(inputs.source_deployment)}
              disabled={readOnly}
              onChange={(value) => onInputChange('source_deployment', value)}
              placeholder="deployment/perfsight-api"
            />
          </Field>
          <Field label="源容器名称">
            <Input
              value={asText(inputs.source_container)}
              disabled={readOnly}
              onChange={(event) => onInputChange('source_container', event.target.value)}
              placeholder="api"
            />
          </Field>
        </div>
        <Field label="覆盖镜像">
          <TemplateInput
            value={asText(inputs.image)}
            disabled={readOnly}
            onChange={(value) => onInputChange('image', value)}
          />
        </Field>
        <Field label="容器启动参数（args）">
          <TemplateInput
            value={asText(inputs.args)}
            disabled={readOnly}
            onChange={(value) => onInputChange('args', value)}
            placeholder="-role=migrate -migrations=/app/migrations"
          />
        </Field>
      </PanelGroup>

      <PanelGroup title="3. 幂等指纹校验">
        <div className="grid grid-cols-2 gap-2">
          <Field label="状态指纹哈希（watch_hash）">
            <TemplateInput
              value={asText(inputs.watch_hash)}
              disabled={readOnly}
              onChange={(value) => onInputChange('watch_hash', value)}
            />
          </Field>
          <Field label="状态 Annotation 键">
            <Input
              value={asText(inputs.state_annotation)}
              disabled={readOnly}
              onChange={(event) => onInputChange('state_annotation', event.target.value)}
              placeholder="tasknexus.io/migrations-sha256"
            />
          </Field>
        </div>
      </PanelGroup>
    </div>
  )
}

export function K8sApplyManifestNodePanel({
  projectId,
  inputs,
  readOnly,
  onInputChange,
}: PluginNodeConfigPanelProps) {
  const cluster = asText(inputs.cluster)
  const { clusters, selectedCluster } = useClusterAndNamespaceOptions(
    projectId,
    cluster,
    'default',
    'Deployment',
  )

  return (
    <div className="flex flex-col gap-3">
      <PanelGroup
        title="1. 目标集群与命名空间"
        badge={selectedCluster ? <EnvironmentBadge environment={selectedCluster.environment} /> : null}
      >
        <Field label="目标集群" required>
          <Select
            value={cluster}
            disabled={readOnly}
            onChange={(value) => onInputChange('cluster', String(value))}
            options={clusters.map((item) => ({
              value: item.slug,
              label: item.environment ? `${item.name} (${item.environment.toUpperCase()})` : item.name,
            }))}
          />
        </Field>
        <Field label="默认命名空间">
          <TemplateInput
            value={asText(inputs.namespace, 'default')}
            disabled={readOnly}
            onChange={(value) => onInputChange('namespace', value)}
          />
        </Field>
        <Switch
          size="sm"
          checked={asBool(inputs.dry_run, false)}
          disabled={readOnly}
          onChange={(checked) => onInputChange('dry_run', checked)}
          label="仅执行 Server-Side Dry-Run 预检"
        />
      </PanelGroup>

      <PanelGroup
        title="2. Kubernetes YAML 清单"
        badge={<Badge tone="gray" size="small">支持 {'${var}'}</Badge>}
      >
        <CodeEditor
          value={asText(inputs.manifest_yaml)}
          onChange={(value) => onInputChange('manifest_yaml', value)}
          language="yaml"
          readOnly={readOnly}
          minHeight={220}
        />
      </PanelGroup>
    </div>
  )
}

export const k8sWorkflowDesignerExtension: PluginWorkflowDesignerExtension = {
  nodeConfigPanels: {
    k8s_set_image: K8sSetImageNodePanel,
    k8s_rollout: K8sRolloutNodePanel,
    k8s_run_job: K8sRunJobNodePanel,
    k8s_apply_manifest: K8sApplyManifestNodePanel,
  },
  stageNodeLabels: {
    k8s_set_image: 'K8s 更新镜像',
    k8s_rollout: 'K8s 发布控制',
    k8s_run_job: 'K8s 一次性 Job',
    k8s_apply_manifest: 'K8s 应用 YAML',
    k8s_wait_ready: 'K8s 等待就绪',
  },
  stageNodeSummaries: {
    k8s_set_image: (inputs) => ({
      badge: asText(inputs.cluster) || 'K8s',
      subtitle: [asText(inputs.namespace), asText(inputs.workload_name)].filter(Boolean).join(' / ') || '未配置目标',
      tags: asBool(inputs.rollback_on_failure) ? ['失败自动回滚'] : undefined,
    }),
    k8s_run_job: (inputs) => ({
      badge: asText(inputs.run_mode, 'auto'),
      subtitle: asText(inputs.source_deployment) || asText(inputs.job_name, 'Job'),
    }),
  },
  stagePickerGroup: {
    id: 'k8s',
    labelKey: 'workflow.stageGroup',
    namespace: 'k8s',
    componentCodes: [
      'k8s_set_image',
      'k8s_rollout',
      'k8s_run_job',
      'k8s_apply_manifest',
      'k8s_wait_ready',
    ],
  },
  workflowPresets: [
    {
      preset: 'k8s_standard_release',
      label: 'K8s 服务标准发布流水线',
      icon: 'icon-[ri--ship-2-line]',
      view: 'stage',
    },
  ],
  workflowPresetBuilders: {
    k8s_standard_release: async (context) => {
      const definitions = (context.definitions ?? []) as ComponentDefinition[]
      const findDefinition = (code: string, fallbackName: string): ComponentDefinition =>
        definitions.find((item) => item.code === code) ?? {
          code,
          name: fallbackName,
          version: '1.0',
          category: 'Kubernetes',
          description: '',
          icon: 'icon-[ri--ship-2-line]',
          definitionSource: 'plugin',
          inputs: [],
          outputs: [],
        }

      const migrateNode = createStageActivityCell({
        kind: 'component',
        definition: findDefinition('k8s_run_job', 'K8s 运行一次性 Job'),
        label: 'K8s 迁移 Job',
        inputs: {
          run_mode: 'auto',
          job_name: 'db-migrate',
          wait_timeout: 300,
        },
      })
      const setImageNode = createStageActivityCell({
        kind: 'component',
        definition: findDefinition('k8s_set_image', 'K8s 更新工作负载镜像'),
        label: 'K8s 更新工作负载镜像',
        inputs: {
          workload_kind: 'Deployment',
          wait_ready: true,
          rollback_on_failure: true,
          wait_timeout: 300,
        },
      })
      const waitNode = createStageActivityCell({
        kind: 'component',
        definition: findDefinition('k8s_wait_ready', 'K8s 等待工作负载就绪'),
        label: 'K8s 健康就绪校验',
        inputs: {
          workload_kind: 'Deployment',
          wait_timeout: 180,
        },
      })
      const stages: WorkflowStageItem[] = [
        { id: 'stage-migrate', name: '前置迁移', join_mode: 'barrier', node_ids: [migrateNode.id] },
        { id: 'stage-deploy', name: '镜像发布', join_mode: 'barrier', node_ids: [setImageNode.id] },
        { id: 'stage-verify', name: '就绪校验', join_mode: 'barrier', node_ids: [waitNode.id] },
      ]
      const cells = compileStagesToCells(stages, [migrateNode, setImageNode, waitNode])
      const stageLayout: WorkflowStageLayoutMeta = {
        preferred_view: 'stage',
        stages,
      }
      return {
        cells,
        stageLayout,
        suggestedName: 'Kubernetes 服务标准发布流水线',
      }
    },
  },
}
