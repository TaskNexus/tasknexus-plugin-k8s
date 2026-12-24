import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { useNavigate } from 'react-router'
import {
  Badge,
  Button,
  EmptyState,
  Panel,
  SettingsQueryGuard,
  SettingsSection,
  StatusDot,
  buildPluginConfigPath,
  usePermission,
  type PluginProjectSettingsSectionProps,
} from '@tasknexus/plugin-sdk'
import { k8sApi, k8sKeys, type K8sEnvironment } from '@/service/k8s-api'

const ENV_TONE: Record<Exclude<K8sEnvironment, ''>, 'red' | 'orange' | 'blue' | 'gray'> = {
  prod: 'red',
  staging: 'orange',
  test: 'blue',
  dev: 'gray',
}

export function K8sProjectSettingsPanel({ projectId }: PluginProjectSettingsSectionProps) {
  const { t } = useTranslation('k8sSettings')
  const navigate = useNavigate()
  const canManage = usePermission('k8s.manage')
  const bindingsQuery = useQuery({
    queryKey: k8sKeys.bindings(projectId),
    queryFn: () => k8sApi.listBindings(projectId),
  })

  const bindings = bindingsQuery.data ?? []

  return (
    <SettingsQueryGuard
      isLoading={bindingsQuery.isLoading}
      isError={bindingsQuery.isError}
      error={bindingsQuery.error}
      errorTitle={t('project.loadFailed')}
      onRetry={() => void bindingsQuery.refetch()}
    >
      <SettingsSection
        icon="icon-[ri--ship-2-line]"
        iconTone="accent"
        title={t('project.sectionTitle')}
        description={t('project.sectionDescription')}
        badge={
          <Badge tone="gray" size="small" className="tabular-nums">
            {bindings.length}
          </Badge>
        }
        actions={
          canManage ? (
            <Button
              size="small"
              variant="secondary"
              onClick={() => navigate(buildPluginConfigPath('k8s'))}
            >
              <span className="icon-[ri--settings-3-line] size-3.5" />
              {t('project.manageAccess')}
            </Button>
          ) : undefined
        }
      >
        {bindings.length === 0 ? (
          <EmptyState
            icon="icon-[ri--ship-2-line]"
            title={t('project.emptyTitle')}
            description={t('project.emptyDescription')}
          />
        ) : (
          <div className="grid grid-cols-1 gap-3.5 md:grid-cols-2 2xl:grid-cols-3">
            {bindings.map((binding) => (
              <Panel
                key={binding.id}
                className="flex flex-col justify-between gap-3 border-l-2 border-l-state-accent-solid p-4"
              >
                <div className="flex flex-col gap-2.5">
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <StatusDot tone="success" />
                      <span className="text-text-primary system-sm-semibold">{binding.cluster_name}</span>
                      {binding.cluster_environment ? (
                        <Badge tone={ENV_TONE[binding.cluster_environment]} size="small" uppercase>
                          {binding.cluster_environment}
                        </Badge>
                      ) : null}
                      {binding.default_namespace ? (
                        <Badge tone="gray" size="small">
                          {t('project.defaultNamespace', { namespace: binding.default_namespace })}
                        </Badge>
                      ) : null}
                    </div>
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
                      <span className="icon-[ri--external-link-line] size-3.5" />
                      {t('project.openConsole')}
                    </Button>
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <span className="text-text-tertiary system-2xs-medium">
                      {t('project.allowedNamespaces')}
                    </span>
                    <div className="flex flex-wrap items-center gap-1.5">
                      {binding.allowed_namespaces.map((pattern) =>
                        pattern.includes('*') ? (
                          <Badge key={pattern} tone="gray" size="small">
                            {pattern}
                          </Badge>
                        ) : (
                          <button
                            key={pattern}
                            type="button"
                            onClick={() =>
                              navigate(
                                `/k8s?clusterId=${binding.cluster}&namespace=${encodeURIComponent(pattern)}`,
                              )
                            }
                            className="inline-flex items-center gap-1 rounded-md bg-badge-accent-bg px-2 py-0.5 text-text-accent transition-colors system-xs-medium hover:bg-state-accent-hover-alt"
                          >
                            <span>{pattern}</span>
                            <span className="icon-[ri--arrow-right-up-line] size-3" />
                          </button>
                        ),
                      )}
                    </div>
                  </div>
                </div>

                <div className="flex flex-wrap items-center gap-2 border-t border-divider-subtle pt-2.5">
                  <Badge tone={binding.allow_exec ? 'green' : 'gray'} size="small">
                    {binding.allow_exec ? t('project.execAllowed') : t('project.execDenied')}
                  </Badge>
                  <Badge tone={binding.allow_ai_write ? 'blue' : 'gray'} size="small">
                    {binding.allow_ai_write ? t('project.aiWriteEnabled') : t('project.aiWriteDisabled')}
                  </Badge>
                </div>
              </Panel>
            ))}
          </div>
        )}
      </SettingsSection>
    </SettingsQueryGuard>
  )
}
