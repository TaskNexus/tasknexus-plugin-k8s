import { useEffect, useState } from 'react'
import { Badge, Button, CodeEditor, Dialog, errorMessage, toast } from '@tasknexus/plugin-sdk'
import { k8sApi, type K8sApplyItemResult } from '@/service/k8s-api'

type ApplyYamlDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  clusterId: number
  namespace: string
  projectId?: number | string | null
  initialYaml?: string
  title?: string
  onApplied?: () => void
}

const DEFAULT_MANIFEST_TEMPLATE = `apiVersion: v1
kind: ConfigMap
metadata:
  name: example-config
data:
  APP_ENV: staging
`

export function ApplyYamlDialog({
  open,
  onOpenChange,
  clusterId,
  namespace,
  projectId,
  initialYaml,
  title = '应用 Kubernetes YAML 清单',
  onApplied,
}: ApplyYamlDialogProps) {
  const [yamlContent, setYamlContent] = useState(initialYaml || DEFAULT_MANIFEST_TEMPLATE)
  const [loadingDryRun, setLoadingDryRun] = useState(false)
  const [loadingApply, setLoadingApply] = useState(false)
  const [previewResults, setPreviewResults] = useState<K8sApplyItemResult[]>([])

  useEffect(() => {
    if (open) {
      setYamlContent(initialYaml || DEFAULT_MANIFEST_TEMPLATE)
      setPreviewResults([])
    }
  }, [open, initialYaml])

  const handleDryRun = async () => {
    setLoadingDryRun(true)
    try {
      const response = await k8sApi.applyYaml(clusterId, namespace, yamlContent, true, projectId)
      setPreviewResults(response.results)
      toast.success(`Server-Side Dry-Run 校验通过，共 ${response.results.length} 个资源对象。`)
    } catch (error) {
      toast.error(errorMessage(error, 'Dry-Run 校验失败。'))
    } finally {
      setLoadingDryRun(false)
    }
  }

  const handleApply = async () => {
    setLoadingApply(true)
    try {
      const response = await k8sApi.applyYaml(clusterId, namespace, yamlContent, false, projectId)
      toast.success(`已成功应用 ${response.results.length} 个资源对象。`)
      setPreviewResults([])
      onOpenChange(false)
      onApplied?.()
    } catch (error) {
      toast.error(errorMessage(error, '应用 YAML 清单失败。'))
    } finally {
      setLoadingApply(false)
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={title}
      description={`默认命名空间：${namespace}。建议先执行 Server-Side Dry-Run 预检变更 Diff 后再提交应用。`}
      width={860}
      footer={
        <div className="flex items-center justify-end gap-2">
          <Button variant="secondary" onClick={() => onOpenChange(false)}>
            取消
          </Button>
          <Button variant="secondary" loading={loadingDryRun} onClick={() => void handleDryRun()}>
            Dry-Run 预检 Diff
          </Button>
          <Button variant="primary" loading={loadingApply} onClick={() => void handleApply()}>
            确认应用
          </Button>
        </div>
      }
    >
      <div className="flex flex-col gap-4">
        <CodeEditor
          value={yamlContent}
          onChange={setYamlContent}
          language="yaml"
          minHeight={280}
          maxHeight={420}
        />

        {previewResults.length > 0 ? (
          <div className="flex flex-col gap-3">
            <div className="text-text-secondary system-xs-medium">Dry-Run 变更预览</div>
            {previewResults.map((item) => (
              <div
                key={`${item.kind}-${item.namespace}-${item.name}`}
                className="overflow-hidden rounded-lg border border-divider-regular bg-background-default"
              >
                <div className="flex items-center justify-between border-b border-divider-regular bg-background-section px-3 py-2 system-xs-medium">
                  <span className="text-text-primary">
                    {item.kind} / {item.name}（{item.namespace}）
                  </span>
                  <Badge tone={item.operation === 'create' ? 'green' : 'blue'} size="small">
                    {item.operation === 'create' ? '新建' : '更新'}
                  </Badge>
                </div>
                <pre className="max-h-56 overflow-auto p-3 code-xs-regular">
                  {item.diff ? (
                    item.diff.split('\n').map((line, index) => (
                      <div
                        key={index}
                        className={
                          line.startsWith('+') && !line.startsWith('+++')
                            ? 'bg-state-success-hover text-text-success'
                            : line.startsWith('-') && !line.startsWith('---')
                              ? 'bg-state-destructive-hover text-text-destructive'
                              : 'text-text-secondary'
                        }
                      >
                        {line}
                      </div>
                    ))
                  ) : (
                    <span className="text-text-tertiary">无内容变更</span>
                  )}
                </pre>
              </div>
            ))}
          </div>
        ) : null}
      </div>
    </Dialog>
  )
}
