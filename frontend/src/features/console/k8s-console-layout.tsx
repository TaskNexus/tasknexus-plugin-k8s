import { useEffect, useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import {
  Outlet,
  useNavigate,
  useOutletContext,
  useParams,
  useSearchParams,
} from 'react-router'
import {
  Button,
  EmptyState,
  Loading,
  PageBody,
  PageHeader,
  buildPluginConfigPath,
  useCurrentProjectId,
  usePermission,
} from '@tasknexus/plugin-sdk'
import { K8sSidebar, type K8sResourceView } from '@/features/console/components/k8s-sidebar'
import { LensBottomDock } from '@/features/console/components/lens-bottom-dock'
import { useK8sDockStore } from '@/features/console/k8s-dock-store'
import { k8sApi, k8sKeys, type K8sCluster } from '@/service/k8s-api'

const SIDEBAR_COLLAPSED_STORAGE_KEY = 'tasknexus.k8s.sidebarCollapsed'

const VALID_VIEWS = new Set<K8sResourceView>([
  'overview',
  'nodes',
  'pods',
  'deployments',
  'statefulsets',
  'daemonsets',
  'jobs',
  'cronjobs',
  'configmaps',
  'secrets',
  'services',
  'ingresses',
  'events',
  'audit',
])

function resolveViewFromRoute(
  searchParams: URLSearchParams,
  workloadKind?: string,
): K8sResourceView {
  if (workloadKind) {
    if (workloadKind === 'StatefulSet') return 'statefulsets'
    if (workloadKind === 'DaemonSet') return 'daemonsets'
    return 'deployments'
  }
  const direct = searchParams.get('view')
  if (direct && VALID_VIEWS.has(direct as K8sResourceView)) {
    return direct as K8sResourceView
  }
  const legacyTab = searchParams.get('tab')
  if (legacyTab === 'workloads') return 'deployments'
  if (legacyTab === 'pods') return 'pods'
  if (legacyTab === 'jobs') return 'jobs'
  if (legacyTab === 'network') return 'services'
  if (legacyTab === 'configs') return 'configmaps'
  if (legacyTab === 'nodes') return 'nodes'
  if (legacyTab === 'events') return 'events'
  if (legacyTab === 'audit') return 'audit'
  return 'overview'
}

export interface K8sConsoleOutletContext {
  clusters: K8sCluster[]
  activeCluster: K8sCluster
  selectedClusterId: number
  selectedNamespace: string
  namespaces: string[]
  projectId: number | string | null
  activeView: K8sResourceView
  selectCluster: (clusterId: number) => void
  selectNamespace: (namespace: string) => void
  selectView: (view: K8sResourceView) => void
}

export function useK8sConsoleContext() {
  return useOutletContext<K8sConsoleOutletContext>()
}

export function K8sConsoleLayout() {
  const navigate = useNavigate()
  const currentProjectId = useCurrentProjectId()
  const params = useParams<{ clusterId?: string; namespace?: string; kind?: string }>()
  const [searchParams, setSearchParams] = useSearchParams()
  const canApply = usePermission('k8s.apply', currentProjectId)
  const canManage = usePermission('k8s.manage')
  const clearClusterTabs = useK8sDockStore((state) => state.clearClusterTabs)

  const routeClusterId = params.clusterId ? Number(params.clusterId) : null
  const queryClusterId = searchParams.get('clusterId') ? Number(searchParams.get('clusterId')) : null
  const routeNamespace = params.namespace ? decodeURIComponent(params.namespace) : ''

  const [selectedClusterId, setSelectedClusterId] = useState<number | null>(
    routeClusterId ?? queryClusterId,
  )
  const [selectedNamespace, setSelectedNamespace] = useState<string>(
    routeNamespace || searchParams.get('namespace') || '',
  )
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(
    () => window.localStorage.getItem(SIDEBAR_COLLAPSED_STORAGE_KEY) === 'true',
  )

  useEffect(() => {
    if (routeClusterId && routeClusterId !== selectedClusterId) {
      setSelectedClusterId(routeClusterId)
    }
  }, [routeClusterId, selectedClusterId])

  useEffect(() => {
    if (routeNamespace && routeNamespace !== selectedNamespace) {
      setSelectedNamespace(routeNamespace)
    }
  }, [routeNamespace, selectedNamespace])

  const clustersQuery = useQuery({
    queryKey: k8sKeys.clusters(currentProjectId),
    queryFn: () => k8sApi.listClusters(currentProjectId),
  })

  const clusters = clustersQuery.data ?? []

  useEffect(() => {
    if (clusters.length === 0) {
      return
    }
    if (!selectedClusterId || !clusters.some((item) => item.id === selectedClusterId)) {
      const preferred = clusters.find((item) => item.is_default) ?? clusters[0]
      setSelectedClusterId(preferred.id)
    }
  }, [clusters, selectedClusterId])

  const activeCluster = useMemo(
    () => clusters.find((item) => item.id === selectedClusterId) ?? clusters[0],
    [clusters, selectedClusterId],
  )

  const namespacesQuery = useQuery({
    queryKey: k8sKeys.namespaces(activeCluster?.id ?? 0, currentProjectId),
    queryFn: () => k8sApi.listNamespaces(activeCluster!.id, currentProjectId),
    enabled: Boolean(activeCluster?.id),
  })

  const namespaces = namespacesQuery.data?.namespaces ?? []

  useEffect(() => {
    if (!namespacesQuery.data || routeNamespace) {
      return
    }
    const available = namespacesQuery.data.namespaces
    if (!selectedNamespace || (available.length > 0 && !available.includes(selectedNamespace))) {
      setSelectedNamespace(namespacesQuery.data.default_namespace || available[0] || 'default')
    }
  }, [namespacesQuery.data, selectedNamespace, routeNamespace])

  const resolvedNamespace = selectedNamespace || activeCluster?.default_namespace || 'default'
  const activeView = resolveViewFromRoute(searchParams, params.kind)

  const overviewQuery = useQuery({
    queryKey: k8sKeys.overview(activeCluster?.id ?? 0, resolvedNamespace, currentProjectId),
    queryFn: () => k8sApi.getOverview(activeCluster!.id, resolvedNamespace, currentProjectId),
    enabled: Boolean(activeCluster?.id),
  })

  const toggleSidebarCollapsed = () => {
    setSidebarCollapsed((current) => {
      const next = !current
      window.localStorage.setItem(SIDEBAR_COLLAPSED_STORAGE_KEY, String(next))
      return next
    })
  }

  const selectCluster = (nextClusterId: number) => {
    if (nextClusterId === selectedClusterId) {
      return
    }
    clearClusterTabs(nextClusterId)
    setSelectedClusterId(nextClusterId)
    setSelectedNamespace('')
    if (params.clusterId) {
      navigate(`/k8s?clusterId=${nextClusterId}`)
    } else {
      const nextParams = new URLSearchParams(searchParams)
      nextParams.set('clusterId', String(nextClusterId))
      nextParams.delete('namespace')
      setSearchParams(nextParams, { replace: true })
    }
  }

  const selectNamespace = (nextNamespace: string) => {
    setSelectedNamespace(nextNamespace)
    if (params.clusterId) {
      navigate(
        `/k8s?clusterId=${activeCluster!.id}&namespace=${encodeURIComponent(nextNamespace)}&view=${activeView}`,
      )
    } else {
      const nextParams = new URLSearchParams(searchParams)
      nextParams.set('namespace', nextNamespace)
      setSearchParams(nextParams, { replace: true })
    }
  }

  const selectView = (nextView: K8sResourceView) => {
    if (params.clusterId) {
      navigate(
        `/k8s?clusterId=${activeCluster!.id}&namespace=${encodeURIComponent(resolvedNamespace)}&view=${nextView}`,
      )
    } else {
      const nextParams = new URLSearchParams(searchParams)
      nextParams.set('clusterId', String(activeCluster!.id))
      nextParams.set('namespace', resolvedNamespace)
      nextParams.set('view', nextView)
      nextParams.delete('tab')
      setSearchParams(nextParams, { replace: true })
    }
  }

  if (clustersQuery.isLoading) {
    return (
      <PageBody>
        <Loading label="正在加载 Kubernetes 集群列表..." />
      </PageBody>
    )
  }

  if (!activeCluster) {
    return (
      <div className="flex min-h-full flex-col">
        <PageHeader title="Kubernetes 控制台" description="多集群可视化运维、实时日志与排障工作台" />
        <PageBody>
          <EmptyState
            icon="icon-[ri--ship-2-line]"
            title="尚未接入可用的 Kubernetes 集群"
            description="请前往插件配置页接入集群并配置项目命名空间授权。"
            action={
              canManage ? (
                <Button variant="primary" onClick={() => navigate(buildPluginConfigPath('k8s'))}>
                  前往配置集群
                </Button>
              ) : undefined
            }
          />
        </PageBody>
      </div>
    )
  }

  const overview = overviewQuery.data

  const contextValue: K8sConsoleOutletContext = {
    clusters,
    activeCluster,
    selectedClusterId: activeCluster.id,
    selectedNamespace: resolvedNamespace,
    namespaces,
    projectId: currentProjectId,
    activeView,
    selectCluster,
    selectNamespace,
    selectView,
  }

  return (
    <div className="flex h-full min-h-0 w-full overflow-hidden bg-background-body">
      <K8sSidebar
        clusters={clusters}
        activeCluster={activeCluster}
        namespaces={namespaces}
        selectedNamespace={resolvedNamespace}
        activeView={activeView}
        collapsed={sidebarCollapsed}
        canManage={canManage}
        onToggleCollapse={toggleSidebarCollapsed}
        onSelectCluster={selectCluster}
        onSelectNamespace={selectNamespace}
        onSelectView={selectView}
        counts={{
          pods: overview?.pod_total,
          abnormalPods: overview?.abnormal_pods.length,
          deployments: overview?.deployment_total,
          statefulsets: overview?.statefulset_total,
          daemonsets: overview?.daemonset_total,
          nodes: activeCluster.last_node_count || undefined,
          warningEvents: overview?.warning_event_count,
          auditCount: overview?.recent_change_count,
        }}
      />
      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <div className="flex min-h-0 flex-1 overflow-hidden">
          <Outlet context={contextValue} />
        </div>
        <LensBottomDock
          clusterId={activeCluster.id}
          namespace={resolvedNamespace}
          projectId={currentProjectId}
          canApply={canApply}
        />
      </div>
    </div>
  )
}
