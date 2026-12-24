import { create } from 'zustand'
import type { K8sAuditLogItem } from '@/service/k8s-api'

export type DockMode = 'collapsed' | 'open' | 'maximized'

export type DockTab =
  | {
      id: string
      kind: 'logs'
      title: string
      clusterId: number
      namespace: string
      podName: string
      containers: string[]
      initialPrevious?: boolean
    }
  | {
      id: string
      kind: 'exec'
      title: string
      clusterId: number
      namespace: string
      podName: string
      containers: string[]
    }
  | {
      id: string
      kind: 'yaml'
      title: string
      clusterId: number
      namespace: string
      resourceKind?: string
      resourceName?: string
      initialYaml?: string
    }
  | {
      id: string
      kind: 'audit-diff'
      title: string
      clusterId: number
      auditLog: K8sAuditLogItem
    }

interface K8sDockState {
  tabs: DockTab[]
  activeTabId: string | null
  mode: DockMode
  height: number
  openLogsTab: (params: {
    clusterId: number
    namespace: string
    podName: string
    containers: string[]
    initialPrevious?: boolean
  }) => void
  openExecTab: (params: {
    clusterId: number
    namespace: string
    podName: string
    containers: string[]
  }) => void
  openYamlTab: (params: {
    clusterId: number
    namespace: string
    resourceKind?: string
    resourceName?: string
    initialYaml?: string
  }) => void
  openAuditDiffTab: (clusterId: number, auditLog: K8sAuditLogItem) => void
  closeTab: (tabId: string) => void
  setActiveTab: (tabId: string) => void
  setMode: (mode: DockMode) => void
  setHeight: (height: number) => void
  clearClusterTabs: (clusterId: number) => void
  reset: () => void
}

function upsertTab(
  state: Pick<K8sDockState, 'tabs'>,
  nextTab: DockTab,
): Pick<K8sDockState, 'tabs' | 'activeTabId' | 'mode'> {
  const existing = state.tabs.find((item) => item.id === nextTab.id)
  const tabs = existing
    ? state.tabs.map((item) => (item.id === nextTab.id ? nextTab : item))
    : [...state.tabs, nextTab]
  return {
    tabs,
    activeTabId: nextTab.id,
    mode: 'open',
  }
}

export const useK8sDockStore = create<K8sDockState>((set) => ({
  tabs: [],
  activeTabId: null,
  mode: 'collapsed',
  height: 360,

  openLogsTab: ({ clusterId, namespace, podName, containers, initialPrevious }) =>
    set((state) =>
      upsertTab(state, {
        id: `logs:${clusterId}:${namespace}:${podName}`,
        kind: 'logs',
        title: `Logs: ${podName}`,
        clusterId,
        namespace,
        podName,
        containers,
        initialPrevious,
      }),
    ),

  openExecTab: ({ clusterId, namespace, podName, containers }) =>
    set((state) =>
      upsertTab(state, {
        id: `exec:${clusterId}:${namespace}:${podName}`,
        kind: 'exec',
        title: `Shell: ${podName}`,
        clusterId,
        namespace,
        podName,
        containers,
      }),
    ),

  openYamlTab: ({ clusterId, namespace, resourceKind, resourceName, initialYaml }) =>
    set((state) => {
      const id =
        resourceKind && resourceName
          ? `yaml:${clusterId}:${namespace}:${resourceKind}:${resourceName}`
          : `apply:${clusterId}:${namespace}:${Date.now()}`
      const title =
        resourceKind && resourceName ? `YAML: ${resourceKind}/${resourceName}` : `Apply YAML (${namespace})`
      return upsertTab(state, {
        id,
        kind: 'yaml',
        title,
        clusterId,
        namespace,
        resourceKind,
        resourceName,
        initialYaml,
      })
    }),

  openAuditDiffTab: (clusterId, auditLog) =>
    set((state) =>
      upsertTab(state, {
        id: `audit:${auditLog.id}`,
        kind: 'audit-diff',
        title: `Audit: ${auditLog.action} #${auditLog.id}`,
        clusterId,
        auditLog,
      }),
    ),

  closeTab: (tabId) =>
    set((state) => {
      const remaining = state.tabs.filter((item) => item.id !== tabId)
      if (remaining.length === 0) {
        return { tabs: [], activeTabId: null, mode: 'collapsed' }
      }
      const nextActive =
        state.activeTabId === tabId ? remaining[remaining.length - 1].id : state.activeTabId
      return { tabs: remaining, activeTabId: nextActive }
    }),

  setActiveTab: (tabId) =>
    set((state) => ({
      activeTabId: tabId,
      mode: state.mode === 'collapsed' ? 'open' : state.mode,
    })),

  setMode: (mode) => set({ mode }),

  setHeight: (height) =>
    set({ height: Math.max(220, Math.min(height, Math.round(window.innerHeight * 0.78))) }),

  clearClusterTabs: (clusterId) =>
    set((state) => {
      const remaining = state.tabs.filter((item) => item.clusterId === clusterId)
      if (remaining.length === 0) {
        return { tabs: [], activeTabId: null, mode: 'collapsed' }
      }
      const activeStillExists = remaining.some((item) => item.id === state.activeTabId)
      return {
        tabs: remaining,
        activeTabId: activeStillExists ? state.activeTabId : remaining[remaining.length - 1].id,
      }
    }),

  reset: () => set({ tabs: [], activeTabId: null, mode: 'collapsed', height: 360 }),
}))
