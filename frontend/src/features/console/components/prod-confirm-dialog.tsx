import { useEffect, useState } from 'react'
import { Alert, Button, Dialog, Field, Input } from '@tasknexus/plugin-sdk'

type ProdConfirmDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  description: string
  resourceName: string
  requireExactMatch: boolean
  loading?: boolean
  onConfirm: (confirmName: string) => void
}

export function ProdConfirmDialog({
  open,
  onOpenChange,
  title,
  description,
  resourceName,
  requireExactMatch,
  loading = false,
  onConfirm,
}: ProdConfirmDialogProps) {
  const [confirmInput, setConfirmInput] = useState('')

  useEffect(() => {
    if (open) {
      setConfirmInput('')
    }
  }, [open])

  const canSubmit = !requireExactMatch || confirmInput.trim() === resourceName.trim()

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={title}
      description={description}
      footer={
        <div className="flex items-center justify-end gap-2">
          <Button variant="secondary" onClick={() => onOpenChange(false)}>
            取消
          </Button>
          <Button
            tone="destructive"
            loading={loading}
            disabled={!canSubmit}
            onClick={() => onConfirm(confirmInput.trim())}
          >
            确认执行
          </Button>
        </div>
      }
    >
      <div className="flex flex-col gap-3">
        {requireExactMatch ? (
          <>
            <Alert tone="warning" title="生产集群高危操作保护">
              当前目标属于生产环境集群，请输入资源名称「{resourceName}」以二次确认。
            </Alert>
            <Field label={`请输入 ${resourceName}`} required>
              <Input
                value={confirmInput}
                onChange={(event) => setConfirmInput(event.target.value)}
                placeholder={resourceName}
              />
            </Field>
          </>
        ) : (
          <div className="text-sm text-text-secondary">
            确定要对资源「{resourceName}」执行此操作吗？
          </div>
        )}
      </div>
    </Dialog>
  )
}
