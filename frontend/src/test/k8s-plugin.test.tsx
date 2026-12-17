import { describe, expect, it } from 'vitest'
import k8sPlugin from '@/index'
import { k8sApi } from '@/service/k8s-api'

describe('k8sPlugin', () => {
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

  it('builds stream SSE log path and WebSocket exec URL', () => {
    expect(k8sApi.buildLogStreamPath(3, 'api-pod-1')).toBe('/api/stream/k8s/clusters/3/pods/api-pod-1/logs/')
    const wsUrl = k8sApi.buildExecWebSocketUrl(3, 'game-prod', 'api-pod-1', 'api', 12)
    expect(wsUrl).toContain('/ws/k8s/clusters/3/pods/api-pod-1/exec/')
    expect(wsUrl).toContain('namespace=game-prod')
    expect(wsUrl).toContain('container=api')
    expect(wsUrl).toContain('project_id=12')
  })
})
