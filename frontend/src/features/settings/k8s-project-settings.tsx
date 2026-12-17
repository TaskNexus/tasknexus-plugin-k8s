import { useQuery } from '@tanstack/react-query'
import { useNavigate } from 'react-router'
import {
  Badge,
  Button,
  Card,
  EmptyState,
  Loading,
  buildPluginConfigPath,
  usePermission,
  type PluginProjectSettingsSectionProps,
} from '@tasknexus/plugin-sdk'
import { k8sApi, k8sKeys } from '@/service/k8s-api'

export function K8sProjectSettingsPanel({ projectId }: PluginProjectSettingsSectionProps) {
  const navigate = useNavigate()
  const canManage = usePermission('k8s.manage')
  const bindingsQuery = useQuery({
    queryKey: k8sKeys.bindings(projectId),
    queryFn: () => k8sApi.listBindings(projectId),
  })

  if (bindingsQuery.isLoading) {
    return <Loading label="正在加载当前项目的 Kubernetes 授权配置..." />
  }

  const bindings = bindingsQuery.data ?? []

  if (bindings.length === 0) {
    return (
      <EmptyState
        icon="icon-[ri--ship-2-line]"
        title="当前项目尚未绑定 Kubernetes 集群"
        description="联系平台管理员在全局插件设置中为该项目分配可访问的集群与命名空间白名单。"
        action={
          canManage ? (
            <Button onClick={() => navigate(buildPluginConfigPath('k8s'))}>前往管理集群授权</Button>
          ) : undefined
        }
      />
    )
  }

  return (
    <div className="flex flex-col gap-3">
      {bindings.map((binding) => (
        <Card key={binding.id} className="flex flex-wrap items-center justify-between gap-3 p-4">
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center gap-2">
              <span className="text-sm font-semibold text-text-primary">{binding.cluster_name}</span>
              {binding.cluster_environment ? (
                <Badge tone={binding.cluster_environment === 'prod' ? 'red' : 'blue'} size="small" uppercase>
                  {binding.cluster_environment}
                </Badge>
              ) : null}
            </div>
            <div className="flex flex-wrap items-center gap-1.5 text-xs text-text-secondary">
              <span>授权命名空间：</span>
              {binding.allowed_namespaces.map((pattern) => (
                <Badge key={pattern} tone="gray" size="small">
                  {pattern}
                </Badge>
              ))}
            </div>
          </div>
          <div className="flex items-center gap-2">
            <Badge tone={binding.allow_exec ? 'green' : 'gray'} size="small">
              {binding.allow_exec ? '支持 Web Exec' : '禁止 Web Exec'}
            </Badge>
            <Button
              size="small"
              variant="secondary"
              onClick={() =>
                navigate(
                  `/k8s?clusterId=${binding.cluster}&namespace=${encodeURIComponent(
                    binding.default_namespace || 'default',
                  )}`,
                )
              }
            >
              打开控制台
            </Button>
          </div>
        </Card>
      ))}
    </div>
  )
}
