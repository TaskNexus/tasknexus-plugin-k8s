import { useQuery } from '@tanstack/react-query'
import {
  Input,
  Select,
  type PluginParamControlDefinition,
  type PluginParamControlInputProps,
} from '@tasknexus/plugin-sdk'
import { k8sApi, k8sKeys } from '@/service/k8s-api'

function K8sClusterParamInput({
  value,
  onChange,
  placeholder,
  projectId,
  disabled,
}: PluginParamControlInputProps) {
  const clustersQuery = useQuery({
    queryKey: k8sKeys.clusters(projectId),
    queryFn: () => k8sApi.listClusters(projectId),
  })
  const clusters = clustersQuery.data ?? []

  return (
    <Select
      value={String(value ?? '')}
      onChange={(nextValue) => onChange(String(nextValue))}
      disabled={disabled}
      placeholder={placeholder || '选择 Kubernetes 集群'}
      options={clusters.map((cluster) => ({
        value: cluster.slug,
        label: cluster.environment
          ? `${cluster.name} (${cluster.environment.toUpperCase()})`
          : cluster.name,
      }))}
    />
  )
}

function K8sNamespaceParamInput({
  value,
  onChange,
  placeholder,
  projectId,
  disabled,
}: PluginParamControlInputProps) {
  const clustersQuery = useQuery({
    queryKey: k8sKeys.clusters(projectId),
    queryFn: () => k8sApi.listClusters(projectId),
  })
  const defaultCluster = (clustersQuery.data ?? []).find((item) => item.is_default) ?? clustersQuery.data?.[0]

  const namespacesQuery = useQuery({
    queryKey: k8sKeys.namespaces(defaultCluster?.id ?? 0, projectId),
    queryFn: () => k8sApi.listNamespaces(defaultCluster!.id, projectId),
    enabled: Boolean(defaultCluster?.id),
  })
  const namespaces = namespacesQuery.data?.namespaces ?? []

  if (namespaces.length === 0) {
    return (
      <Input
        value={String(value ?? '')}
        onChange={(event) => onChange(event.target.value)}
        disabled={disabled}
        placeholder={placeholder || '输入命名空间名称'}
      />
    )
  }

  return (
    <Select
      value={String(value ?? '')}
      onChange={(nextValue) => onChange(String(nextValue))}
      disabled={disabled}
      placeholder={placeholder || '选择命名空间'}
      options={namespaces.map((namespace) => ({ value: namespace, label: namespace }))}
    />
  )
}

function K8sWorkloadParamInput({
  value,
  onChange,
  placeholder,
  disabled,
}: PluginParamControlInputProps) {
  return (
    <Input
      value={String(value ?? '')}
      onChange={(event) => onChange(event.target.value)}
      disabled={disabled}
      placeholder={placeholder || '例如：deployment/game-server'}
    />
  )
}

export const k8sParamControls: PluginParamControlDefinition[] = [
  {
    type: 'k8s_cluster',
    labelKey: 'workflow.paramCluster',
    namespace: 'k8s',
    supportedValueTypes: ['string'],
    inputComponent: K8sClusterParamInput,
  },
  {
    type: 'k8s_namespace',
    labelKey: 'workflow.paramNamespace',
    namespace: 'k8s',
    supportedValueTypes: ['string'],
    inputComponent: K8sNamespaceParamInput,
  },
  {
    type: 'k8s_workload',
    labelKey: 'workflow.paramWorkload',
    namespace: 'k8s',
    supportedValueTypes: ['string'],
    inputComponent: K8sWorkloadParamInput,
  },
]
