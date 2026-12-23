import '@testing-library/jest-dom/vitest'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import i18next from 'i18next'
import { I18nextProvider, initReactI18next } from 'react-i18next'
import { MemoryRouter } from 'react-router'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { confirm, http } from '@tasknexus/plugin-sdk'
import { K8sClustersSettingsPanel } from '@/features/settings/k8s-clusters-settings'
import { K8sProjectSettingsPanel } from '@/features/settings/k8s-project-settings'
import k8sPlugin from '@/index'
import { k8sLocale, k8sSettingsLocale } from '@/locales'
import { k8sApi, type K8sCluster, type K8sGitLabSyncSource, type K8sProjectBinding } from '@/service/k8s-api'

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

function renderWithProviders(element: React.ReactElement) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
    },
  })
  return render(
    <I18nextProvider i18n={createTestI18n()}>
      <QueryClientProvider client={queryClient}>
        <MemoryRouter>{element}</MemoryRouter>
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
})
