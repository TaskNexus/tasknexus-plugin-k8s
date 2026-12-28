import '@testing-library/jest-dom/vitest'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import i18next from 'i18next'
import { I18nextProvider, initReactI18next } from 'react-i18next'
import { MemoryRouter, Route, Routes } from 'react-router'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { confirm, http } from '@tasknexus/plugin-sdk'
import { K8sConsoleLayout } from '@/features/console/k8s-console-layout'
import { useK8sDockStore } from '@/features/console/k8s-dock-store'
import K8sConsolePage from '@/features/console/pages/k8s-console-page'
import K8sWorkloadDetailPage from '@/features/console/pages/k8s-workload-detail-page'
import { K8sClustersSettingsPanel } from '@/features/settings/k8s-clusters-settings'
import { K8sProjectSettingsPanel } from '@/features/settings/k8s-project-settings'
import { K8sSetImageNodePanel } from '@/features/workflow/k8s-node-panels'
import k8sPlugin from '@/index'
import { k8sLocale, k8sSettingsLocale } from '@/locales'
import {
  k8sApi,
  type K8sCluster,
  type K8sGitLabSyncSource,
  type K8sProjectBinding,
  type K8sWorkload,
} from '@/service/k8s-api'

function createTestI18n() {
  const instance = i18next.createInstance()
  void instance.use(initReactI18next).init({
    lng: 'zh',
    fallbackLng: 'zh',
    resources: {
      zh: {
        k8s: k8sLocale.zh,
        k8sSettings: k8sSettingsLocale.zh,
      },
      en: {
        k8s: k8sLocale.en,
        k8sSettings: k8sSettingsLocale.en,
      },
    },
    interpolation: { escapeValue: false },
  })
  return instance
}

function renderWithProviders(element: React.ReactElement, initialEntries?: string[]) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
    },
  })
  return render(
    <I18nextProvider i18n={createTestI18n()}>
      <QueryClientProvider client={queryClient}>
        <MemoryRouter initialEntries={initialEntries}>{element}</MemoryRouter>
      </QueryClientProvider>
    </I18nextProvider>,
  )
}

const sampleClusters: K8sCluster[] = [
  {
    id: 1,
    name: '杭州生产集群',
    slug: 'prod-hz',
    environment: 'prod',
    auth_type: 'kubeconfig',
    api_server: 'https://10.0.0.1:6443',
    kube_context: 'prod-ctx',
    has_kubeconfig: true,
    has_token: false,
    has_ca_cert: false,
    verify_ssl: true,
    default_namespace: 'default',
    require_prod_confirm: true,
    allow_ai_write: false,
    is_default: true,
    enabled: true,
    description: '核心生产业务集群',
    last_version: 'v1.29.4',
    last_node_count: 6,
    last_latency_ms: 42,
    last_checked_at: '2026-01-01T00:00:00Z',
    project_binding_count: 2,
    sync_source: null,
    sync_source_name: '',
    synced_context: '',
    last_synced_at: null,
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  },
  {
    id: 2,
    name: '已停用测试集群',
    slug: 'dev-disabled',
    environment: 'dev',
    auth_type: 'token',
    api_server: 'https://10.0.0.2:6443',
    kube_context: '',
    has_kubeconfig: false,
    has_token: true,
    has_ca_cert: false,
    verify_ssl: false,
    default_namespace: 'dev',
    require_prod_confirm: false,
    allow_ai_write: true,
    is_default: false,
    enabled: false,
    description: '',
    last_version: 'v1.28.1',
    last_node_count: 2,
    last_latency_ms: 30,
    last_checked_at: '2026-01-01T00:00:00Z',
    project_binding_count: 0,
    sync_source: null,
    sync_source_name: '',
    synced_context: '',
    last_synced_at: null,
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  },
]

const sampleSyncSources: K8sGitLabSyncSource[] = [
  {
    id: 11,
    name: 'GEM 发布源',
    slug: 'gem-publish',
    gitlab_base_url: 'http://git.gem.io',
    repository_path: 'tasknexus/publish',
    branch: 'main',
    file_path: 'k8s/config',
    has_access_token: true,
    verify_ssl: true,
    context_include: [],
    context_exclude: [],
    missing_context_policy: 'disable',
    auto_test_connection: true,
    default_verify_cluster_ssl: true,
    last_commit_sha: 'abcdef123456',
    last_sync_status: 'succeeded',
    last_sync_summary: '已同步 2 个集群',
    last_sync_error: '',
    last_synced_at: '2026-01-01T00:00:00Z',
    enabled: true,
    cluster_count: 2,
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  },
]

const sampleBindings: K8sProjectBinding[] = [
  {
    id: 21,
    project: 7,
    project_name: '核心游戏服',
    cluster: 1,
    cluster_name: '杭州生产集群',
    cluster_slug: 'prod-hz',
    cluster_environment: 'prod',
    allowed_namespaces: ['game-prod', 'qa-*'],
    default_namespace: 'game-prod',
    allow_exec: true,
    allow_ai_write: false,
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  },
]

describe('k8sPlugin', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.mocked(confirm).mockResolvedValue(true)
    window.localStorage.clear()
    useK8sDockStore.getState().reset()
  })

  it('declares routes, navigation, settings, permissions, workflow designer, and param controls', () => {
    expect(k8sPlugin.id).toBe('k8s')
    expect(k8sPlugin.routes).toHaveLength(1)
    expect(k8sPlugin.navigation?.[0]?.items[0]?.to).toBe('/k8s')
    expect(k8sPlugin.settings?.general).toHaveLength(1)
    expect(k8sPlugin.settings?.project).toHaveLength(1)
    expect(k8sPlugin.permissionGroups?.[0]?.permissions).toHaveLength(7)
    expect(k8sPlugin.paramControls?.map((item) => item.type)).toEqual([
      'k8s_cluster',
      'k8s_namespace',
      'k8s_workload',
    ])
    expect(Object.keys(k8sPlugin.workflowDesigner?.nodeConfigPanels ?? {})).toEqual([
      'k8s_set_image',
      'k8s_rollout',
      'k8s_run_job',
      'k8s_apply_manifest',
    ])
  })

  it('calls REST endpoints with /api/k8s/ prefix and builds stream/ws URLs', async () => {
    const getSpy = vi.spyOn(http, 'get').mockResolvedValueOnce({ data: [] } as never)
    await k8sApi.listClusters(7)
    expect(getSpy).toHaveBeenCalledWith('/api/k8s/clusters/', { params: { project_id: 7 } })
    getSpy.mockRestore()

    expect(k8sApi.buildLogStreamPath(3, 'api-pod-1')).toBe('/api/stream/k8s/clusters/3/pods/api-pod-1/logs/')
    const wsUrl = k8sApi.buildExecWebSocketUrl(3, 'game-prod', 'api-pod-1', 'api', 12)
    expect(wsUrl).toContain('/ws/k8s/clusters/3/pods/api-pod-1/exec/')
    expect(wsUrl).toContain('namespace=game-prod')
    expect(wsUrl).toContain('container=api')
    expect(wsUrl).toContain('project_id=12')
  })

  it('renders tabbed general settings, accurate status dots, delete confirmation, and drawer validation', async () => {
    vi.spyOn(k8sApi, 'listClusters').mockResolvedValue(sampleClusters)
    vi.spyOn(k8sApi, 'listSyncSources').mockResolvedValue(sampleSyncSources)
    vi.spyOn(k8sApi, 'listBindings').mockResolvedValue(sampleBindings)
    const deleteClusterSpy = vi.spyOn(k8sApi, 'deleteCluster').mockResolvedValue(undefined)

    renderWithProviders(<K8sClustersSettingsPanel onDirtyChange={() => {}} />)

    await screen.findByText('杭州生产集群')

    const statusDots = screen.getAllByTestId('status-dot')
    expect(statusDots[0]).toHaveAttribute('data-tone', 'success')
    expect(statusDots[1]).toHaveAttribute('data-tone', 'disabled')

    vi.mocked(confirm).mockResolvedValueOnce(false)
    fireEvent.click(screen.getAllByRole('button', { name: '删除' })[0])
    await waitFor(() => expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ destructive: true })))
    expect(deleteClusterSpy).not.toHaveBeenCalled()

    fireEvent.click(screen.getByRole('button', { name: '接入集群' }))
    expect(screen.getByRole('button', { name: '保存集群' })).toBeDisabled()
    expect(screen.getByText('启用此集群')).toBeInTheDocument()
    expect(screen.getByText('集群备注（可选）')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    fireEvent.click(screen.getByRole('tab', { name: /GitLab 同步源/ }))
    expect(screen.getByText('GEM 发布源')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('tab', { name: /项目命名空间授权/ }))
    expect(screen.getByText('核心游戏服')).toBeInTheDocument()
  })

  it('renders read-only project settings overview with full binding metadata', async () => {
    vi.spyOn(k8sApi, 'listBindings').mockResolvedValue(sampleBindings)

    renderWithProviders(<K8sProjectSettingsPanel projectId="7" onDirtyChange={() => {}} />)

    await screen.findByText('杭州生产集群')
    expect(screen.getByText('前往全局集群设置')).toBeInTheDocument()
    expect(screen.getByText('默认命名空间：game-prod')).toBeInTheDocument()
    expect(screen.getByText('game-prod')).toBeInTheDocument()
    expect(screen.getByText('qa-*')).toBeInTheDocument()
    expect(screen.getByText('支持 Web Exec')).toBeInTheDocument()
    expect(screen.getByText('禁止 AI 写操作')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '打开控制台' })).toBeInTheDocument()
  })

  it('edits project namespace binding inline via updateBinding', async () => {
    vi.spyOn(k8sApi, 'listClusters').mockResolvedValue(sampleClusters)
    vi.spyOn(k8sApi, 'listSyncSources').mockResolvedValue(sampleSyncSources)
    vi.spyOn(k8sApi, 'listBindings').mockResolvedValue(sampleBindings)
    const updateBindingSpy = vi
      .spyOn(k8sApi, 'updateBinding')
      .mockResolvedValue({ ...sampleBindings[0], allowed_namespaces: ['game-prod', 'staging-*'] })

    renderWithProviders(<K8sClustersSettingsPanel onDirtyChange={() => {}} />)

    await screen.findByText('杭州生产集群')
    fireEvent.click(screen.getByRole('tab', { name: /项目命名空间授权/ }))
    await screen.findByText('核心游戏服')

    fireEvent.click(screen.getByRole('button', { name: '编辑' }))
    expect(screen.getByText(/编辑项目授权/)).toBeInTheDocument()

    const namespacesTextarea = screen.getByDisplayValue('game-prod, qa-*')
    fireEvent.change(namespacesTextarea, { target: { value: 'game-prod, staging-*' } })
    fireEvent.click(screen.getByRole('button', { name: '保存变更' }))

    await waitFor(() =>
      expect(updateBindingSpy).toHaveBeenCalledWith(
        21,
        expect.objectContaining({
          allowed_namespaces: ['game-prod', 'staging-*'],
          default_namespace: 'game-prod',
        }),
      ),
    )
  })

  it('renders console with floating sidebar, object inspector, ConfigMap editor, and bottom dock', async () => {
    const sampleWorkload: K8sWorkload = {
      kind: 'Deployment',
      name: 'match-gateway',
      namespace: 'game-prod',
      desired_replicas: 3,
      ready_replicas: 2,
      updated_replicas: 3,
      available_replicas: 2,
      health: 'degraded',
      strategy: 'RollingUpdate',
      revision: '31',
      containers: [{ name: 'gateway', image: 'registry.gem.io/game/match:v1.9.8' }],
      images: ['registry.gem.io/game/match:v1.9.8'],
      selector: { app: 'match-gateway' },
      labels: { app: 'match-gateway' },
      annotations: {},
      created_at: '2026-12-21T00:00:00Z',
    }
    vi.spyOn(k8sApi, 'listClusters').mockResolvedValue(sampleClusters)
    vi.spyOn(k8sApi, 'listNamespaces').mockResolvedValue({
      namespaces: ['game-prod', 'default'],
      default_namespace: 'game-prod',
    })
    vi.spyOn(k8sApi, 'getOverview').mockResolvedValue({
      namespace: 'game-prod',
      deployment_total: 1,
      deployment_healthy: 0,
      statefulset_total: 0,
      daemonset_total: 0,
      pod_total: 3,
      pod_ready: 2,
      abnormal_pods: [],
      warning_event_count: 1,
      recent_warnings: [],
      recent_change_count: 4,
    })
    vi.spyOn(k8sApi, 'listNodes').mockResolvedValue([])
    vi.spyOn(k8sApi, 'listEvents').mockResolvedValue([])
    vi.spyOn(k8sApi, 'listWorkloads').mockResolvedValue([sampleWorkload])
    vi.spyOn(k8sApi, 'getWorkloadDetail').mockResolvedValue({
      workload: sampleWorkload,
      pods: [
        {
          name: 'match-gateway-7d89f4c-x9k2p',
          namespace: 'game-prod',
          phase: 'Running',
          status: 'CrashLoopBackOff',
          healthy: false,
          ready: '0/1',
          ready_count: 0,
          total_count: 1,
          restarts: 14,
          node_name: 'node-hz-03',
          pod_ip: '10.244.2.81',
          created_at: '2026-12-21T00:00:00Z',
          labels: { app: 'match-gateway' },
          containers: [
            {
              name: 'gateway',
              image: 'registry.gem.io/game/match:v1.9.8',
              ready: false,
              restart_count: 14,
              state: 'waiting',
              reason: 'CrashLoopBackOff',
              exit_code: 137,
              cpu_request: '500m',
              memory_request: '512Mi',
              cpu_limit: '1000m',
              memory_limit: '1Gi',
            },
          ],
          init_containers: [],
          last_termination: {
            container: 'gateway',
            reason: 'OOMKilled',
            exit_code: 137,
            finished_at: '2026-12-24T00:00:00Z',
          },
        },
      ],
      events: [],
      revisions: [],
      yaml: 'kind: Deployment\nmetadata:\n  name: match-gateway\n',
    })
    vi.spyOn(k8sApi, 'listConfigs').mockResolvedValue({
      configmaps: [
        {
          name: 'game-runtime-cfg',
          namespace: 'game-prod',
          keys: ['LOG_LEVEL'],
          data: { LOG_LEVEL: 'info' },
          created_at: '2026-12-20T00:00:00Z',
        },
      ],
      secrets: [],
    })
    const updateConfigMapSpy = vi.spyOn(k8sApi, 'updateConfigMap').mockResolvedValue({
      name: 'game-runtime-cfg',
      namespace: 'game-prod',
      keys: ['LOG_LEVEL'],
      data: { LOG_LEVEL: 'debug' },
      created_at: '2026-12-20T00:00:00Z',
    })

    renderWithProviders(
      <Routes>
        <Route path="/k8s" element={<K8sConsoleLayout />}>
          <Route index element={<K8sConsolePage />} />
        </Route>
      </Routes>,
      ['/k8s?clusterId=1&namespace=game-prod'],
    )

    await screen.findByText('Cluster Overview')

    fireEvent.click(screen.getAllByRole('button', { name: /Deployments/ })[0])
    await screen.findByText('match-gateway')

    fireEvent.click(screen.getByText('match-gateway'))
    await screen.findByText('Deployment: match-gateway')
    await screen.findByText('match-gateway-7d89f4c-x9k2p')

    fireEvent.click(screen.getByRole('button', { name: '日志' }))
    await screen.findByText('Logs: match-gateway-7d89f4c-x9k2p')

    fireEvent.click(screen.getAllByRole('button', { name: /ConfigMaps/ })[0])
    await screen.findByText('game-runtime-cfg')
    fireEvent.click(screen.getByText('game-runtime-cfg'))
    await screen.findByText('ConfigMap: game-runtime-cfg')

    const valueInput = screen.getByDisplayValue('info')
    fireEvent.change(valueInput, { target: { value: 'debug' } })
    fireEvent.click(screen.getByRole('button', { name: '保存变更' }))

    await waitFor(() =>
      expect(updateConfigMapSpy).toHaveBeenCalledWith(
        1,
        'game-prod',
        'game-runtime-cfg',
        { LOG_LEVEL: 'debug' },
        null,
      ),
    )
  })

  it('supports unified floating sidebar cluster/namespace popovers, collapse state, prod guard, and detail route sync', async () => {
    const sampleWorkload: K8sWorkload = {
      kind: 'Deployment',
      name: 'match-gateway',
      namespace: 'game-prod',
      desired_replicas: 3,
      ready_replicas: 2,
      updated_replicas: 3,
      available_replicas: 2,
      health: 'degraded',
      strategy: 'RollingUpdate',
      revision: '31',
      containers: [{ name: 'gateway', image: 'registry.gem.io/game/match:v1.9.8' }],
      images: ['registry.gem.io/game/match:v1.9.8'],
      selector: { app: 'match-gateway' },
      labels: { app: 'match-gateway' },
      annotations: {},
      created_at: '2026-12-21T00:00:00Z',
    }
    vi.spyOn(k8sApi, 'listClusters').mockResolvedValue(sampleClusters)
    vi.spyOn(k8sApi, 'listNamespaces').mockResolvedValue({
      namespaces: ['game-prod', 'default'],
      default_namespace: 'game-prod',
    })
    vi.spyOn(k8sApi, 'getOverview').mockResolvedValue({
      namespace: 'game-prod',
      deployment_total: 1,
      deployment_healthy: 0,
      statefulset_total: 0,
      daemonset_total: 0,
      pod_total: 3,
      pod_ready: 2,
      abnormal_pods: [
        {
          name: 'match-gateway-7d89f4c-x9k2p',
          namespace: 'game-prod',
          phase: 'Running',
          status: 'CrashLoopBackOff',
          healthy: false,
          ready: '0/1',
          ready_count: 0,
          total_count: 1,
          restarts: 14,
          node_name: 'node-hz-03',
          pod_ip: '10.244.2.81',
          created_at: '2026-12-21T00:00:00Z',
          labels: { app: 'match-gateway' },
          containers: [],
          init_containers: [],
          last_termination: null,
        },
      ],
      warning_event_count: 2,
      recent_warnings: [],
      recent_change_count: 4,
    })
    vi.spyOn(k8sApi, 'listNodes').mockResolvedValue([])
    vi.spyOn(k8sApi, 'listEvents').mockResolvedValue([])
    vi.spyOn(k8sApi, 'getWorkloadDetail').mockResolvedValue({
      workload: sampleWorkload,
      pods: [],
      events: [],
      revisions: [],
      yaml: 'kind: Deployment\nmetadata:\n  name: match-gateway\n',
    })
    vi.spyOn(k8sApi, 'diagnoseWorkload').mockResolvedValue({
      cluster: 'prod-hz',
      namespace: 'game-prod',
      kind: 'Deployment',
      name: 'match-gateway',
      health: 'degraded',
      ready: '2/3',
      findings: ['存在异常副本'],
      suggestions: [],
      abnormal_pods: [],
      warning_events: [],
      error_logs: [],
      rollback_candidate: null,
    })

    renderWithProviders(
      <Routes>
        <Route path="/k8s" element={<K8sConsoleLayout />}>
          <Route index element={<K8sConsolePage />} />
          <Route
            path="clusters/:clusterId/namespaces/:namespace/workloads/:kind/:name"
            element={<K8sWorkloadDetailPage />}
          />
        </Route>
      </Routes>,
      ['/k8s?clusterId=1&namespace=game-prod'],
    )

    await screen.findByText('Cluster Overview')
    expect(screen.getByText('2 集群')).toBeInTheDocument()
    expect(screen.getByText('生产二次确认保护')).toBeInTheDocument()
    expect(screen.getByText('v1.29.4 · 6 Nodes · 42ms')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '切换命名空间：game-prod' }))
    const namespaceSearch = await screen.findByPlaceholderText('筛选命名空间 (2)...')
    fireEvent.change(namespaceSearch, { target: { value: 'def' } })
    fireEvent.click(screen.getByRole('button', { name: 'default' }))
    await screen.findByRole('button', { name: '切换命名空间：default' })

    fireEvent.click(screen.getByRole('button', { name: '折叠集群导航' }))
    expect(window.localStorage.getItem('tasknexus.k8s.sidebarCollapsed')).toBe('true')
    expect(screen.getByTestId('k8s-nav-alert-pods')).toBeInTheDocument()
    expect(screen.getByTestId('k8s-nav-alert-events')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '展开集群导航' }))
    expect(window.localStorage.getItem('tasknexus.k8s.sidebarCollapsed')).toBe('false')

    fireEvent.click(screen.getByRole('button', { name: '切换集群：杭州生产集群' }))
    const clusterSearch = screen.getByPlaceholderText('搜索集群名称、标识或环境...')
    fireEvent.change(clusterSearch, { target: { value: 'dev-disabled' } })
    fireEvent.click(screen.getByRole('button', { name: /已停用测试集群/ }))

    await screen.findByRole('button', { name: '切换集群：已停用测试集群' })
    expect(screen.queryByText('生产二次确认保护')).not.toBeInTheDocument()
  })

  it('keeps sidebar mounted and highlights active workload kind on workload detail route', async () => {
    const sampleWorkload: K8sWorkload = {
      kind: 'StatefulSet',
      name: 'game-db',
      namespace: 'game-prod',
      desired_replicas: 3,
      ready_replicas: 3,
      updated_replicas: 3,
      available_replicas: 3,
      health: 'healthy',
      strategy: 'RollingUpdate',
      revision: '5',
      containers: [{ name: 'db', image: 'postgres:16' }],
      images: ['postgres:16'],
      selector: { app: 'game-db' },
      labels: { app: 'game-db' },
      annotations: {},
      created_at: '2026-12-21T00:00:00Z',
    }
    vi.spyOn(k8sApi, 'listClusters').mockResolvedValue(sampleClusters)
    vi.spyOn(k8sApi, 'listNamespaces').mockResolvedValue({
      namespaces: ['game-prod'],
      default_namespace: 'game-prod',
    })
    vi.spyOn(k8sApi, 'getOverview').mockResolvedValue({
      namespace: 'game-prod',
      deployment_total: 1,
      deployment_healthy: 1,
      statefulset_total: 2,
      daemonset_total: 0,
      pod_total: 3,
      pod_ready: 3,
      abnormal_pods: [],
      warning_event_count: 0,
      recent_warnings: [],
      recent_change_count: 0,
    })
    vi.spyOn(k8sApi, 'getWorkloadDetail').mockResolvedValue({
      workload: sampleWorkload,
      pods: [],
      events: [],
      revisions: [],
      yaml: 'kind: StatefulSet\nmetadata:\n  name: game-db\n',
    })
    vi.spyOn(k8sApi, 'diagnoseWorkload').mockResolvedValue({
      cluster: 'prod-hz',
      namespace: 'game-prod',
      kind: 'StatefulSet',
      name: 'game-db',
      health: 'healthy',
      ready: '3/3',
      findings: ['运行健康'],
      suggestions: [],
      abnormal_pods: [],
      warning_events: [],
      error_logs: [],
      rollback_candidate: null,
    })

    renderWithProviders(
      <Routes>
        <Route path="/k8s" element={<K8sConsoleLayout />}>
          <Route index element={<K8sConsolePage />} />
          <Route
            path="clusters/:clusterId/namespaces/:namespace/workloads/:kind/:name"
            element={<K8sWorkloadDetailPage />}
          />
        </Route>
      </Routes>,
      ['/k8s/clusters/1/namespaces/game-prod/workloads/StatefulSet/game-db'],
    )

    await screen.findByText('game-db')
    const statefulSetsButtons = screen.getAllByRole('button', { name: /StatefulSets/ })
    expect(statefulSetsButtons[0]).toHaveAttribute('aria-current', 'page')
  })

  it('renders grouped workflow node panel with live online workload preview', async () => {
    vi.spyOn(k8sApi, 'listClusters').mockResolvedValue(sampleClusters)
    vi.spyOn(k8sApi, 'listNamespaces').mockResolvedValue({
      namespaces: ['game-prod'],
      default_namespace: 'game-prod',
    })
    vi.spyOn(k8sApi, 'listWorkloads').mockResolvedValue([
      {
        kind: 'Deployment',
        name: 'game-lobby-api',
        namespace: 'game-prod',
        desired_replicas: 6,
        ready_replicas: 6,
        updated_replicas: 6,
        available_replicas: 6,
        health: 'healthy',
        strategy: 'RollingUpdate',
        revision: '42',
        containers: [{ name: 'lobby', image: 'registry.gem.io/game/lobby:v3.14.2' }],
        images: ['registry.gem.io/game/lobby:v3.14.2'],
        selector: {},
        labels: {},
        annotations: {},
        created_at: '2026-12-20T00:00:00Z',
      },
    ])

    renderWithProviders(
      <K8sSetImageNodePanel
        projectId={7}
        cells={[]}
        nodeId="n1"
        inputs={{
          cluster: 'prod-hz',
          namespace: 'game-prod',
          workload_kind: 'Deployment',
          workload_name: 'game-lobby-api',
          container: 'lobby',
          image: 'registry.gem.io/game/lobby:v3.15.0',
        }}
        readOnly={false}
        onInputChange={() => {}}
      />,
    )

    await screen.findByText('线上实时状态预览')
    expect(screen.getByText('6/6 Ready')).toBeInTheDocument()
    expect(screen.getByText(/registry\.gem\.io\/game\/lobby:v3\.14\.2/)).toBeInTheDocument()
  })
})
