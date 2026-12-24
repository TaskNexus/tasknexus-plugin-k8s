import { useEffect, useState } from 'react'
import { useMutation } from '@tanstack/react-query'
import { Alert, Button, Dialog, Field, Input, errorMessage, toast } from '@tasknexus/plugin-sdk'
import { k8sApi, type K8sWorkload } from '@/service/k8s-api'

export function ScaleWorkloadDialog({
  open,
  onOpenChange,
  clusterId,
  namespace,
  workload,
  requireProdConfirm,
  projectId,
  onScaled,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  clusterId: number
  namespace: string
  workload: K8sWorkload | null
  requireProdConfirm: boolean
  projectId?: number | string | null
  onScaled: () => void
}) {
  const [replicas, setReplicas] = useState('1')
  const [confirmName, setConfirmName] = useState('')

  useEffect(() => {
    if (open && workload) {
      setReplicas(String(workload.desired_replicas))
      setConfirmName('')
    }
  }, [open, workload])

  const scaleMutation = useMutation({
    mutationFn: () =>
      k8sApi.scaleWorkload(
        clusterId,
        namespace,
        workload!.kind,
        workload!.name,
        Number(replicas),
        confirmName.trim(),
        projectId,
      ),
    onSuccess: () => {
      toast.success(`已更新 ${workload!.name} 副本数为 ${replicas}。`)
      onOpenChange(false)
      onScaled()
    },
    onError: (error) => toast.error(errorMessage(error, '调整副本数失败。')),
  })

  const needsConfirm = Number(replicas) === 0 && requireProdConfirm && Boolean(workload)
  const submitDisabled = needsConfirm && confirmName.trim() !== workload!.name

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={`扩缩容 · ${workload?.name ?? ''}`}
      description={workload ? `${workload.kind} · 当前副本 ${workload.ready_replicas}/${workload.desired_replicas}` : undefined}
      footer={
        <div className="flex justify-end gap-2">
          <Button variant="secondary" onClick={() => onOpenChange(false)}>
            取消
          </Button>
          <Button
            variant="primary"
            loading={scaleMutation.isPending}
            disabled={submitDisabled}
            onClick={() => scaleMutation.mutate()}
          >
            确认调整
          </Button>
        </div>
      }
    >
      <div className="flex flex-col gap-3">
        <Field label="目标副本数" required>
          <Input
            type="number"
            min={0}
            value={replicas}
            onChange={(event) => setReplicas(event.target.value)}
          />
        </Field>
        {needsConfirm && workload ? (
          <>
            <Alert tone="warning" title="生产环境缩容至 0 保护">
              将副本数缩容至 0 会中断服务流量，请输入资源名称「{workload.name}」确认。
            </Alert>
            <Field label={`请输入 ${workload.name}`} required>
              <Input
                value={confirmName}
                onChange={(event) => setConfirmName(event.target.value)}
                placeholder={workload.name}
              />
            </Field>
          </>
        ) : null}
      </div>
    </Dialog>
  )
}

export function SetImageWorkloadDialog({
  open,
  onOpenChange,
  clusterId,
  namespace,
  workload,
  projectId,
  onUpdated,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  clusterId: number
  namespace: string
  workload: K8sWorkload | null
  projectId?: number | string | null
  onUpdated: () => void
}) {
  const [imageEdits, setImageEdits] = useState<Record<string, string>>({})

  useEffect(() => {
    if (open && workload) {
      const next: Record<string, string> = {}
      for (const container of workload.containers) {
        next[container.name] = container.image
      }
      setImageEdits(next)
    }
  }, [open, workload])

  const setImageMutation = useMutation({
    mutationFn: () =>
      k8sApi.setWorkloadImages(
        clusterId,
        namespace,
        workload!.kind,
        workload!.name,
        imageEdits,
        projectId,
      ),
    onSuccess: () => {
      toast.success(`已更新 ${workload!.name} 容器镜像。`)
      onOpenChange(false)
      onUpdated()
    },
    onError: (error) => toast.error(errorMessage(error, '更新容器镜像失败。')),
  })

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={`更新容器镜像 · ${workload?.name ?? ''}`}
      description={workload ? `${workload.kind} · 命名空间 ${namespace}` : undefined}
      width={560}
      footer={
        <div className="flex justify-end gap-2">
          <Button variant="secondary" onClick={() => onOpenChange(false)}>
            取消
          </Button>
          <Button
            variant="primary"
            loading={setImageMutation.isPending}
            onClick={() => setImageMutation.mutate()}
          >
            确认更新
          </Button>
        </div>
      }
    >
      <div className="flex flex-col gap-3">
        {(workload?.containers ?? []).map((container) => (
          <Field
            key={container.name}
            label={`容器 ${container.name}`}
            hint={`当前线上镜像：${container.image}`}
            required
          >
            <Input
              value={imageEdits[container.name] ?? ''}
              onChange={(event) =>
                setImageEdits((current) => ({ ...current, [container.name]: event.target.value }))
              }
            />
          </Field>
        ))}
      </div>
    </Dialog>
  )
}
