import { useEffect, useRef, useState } from 'react'
import { FitAddon } from '@xterm/addon-fit'
import { Terminal } from '@xterm/xterm'
import { Badge, Button, Select, StatusDot } from '@tasknexus/plugin-sdk'
import { k8sApi } from '@/service/k8s-api'

const DEFAULT_TERMINAL_FONT =
  "'Google Sans Code', 'Sarasa Mono SC', ui-monospace, SFMono-Regular, Menlo, 'PingFang SC', 'Microsoft YaHei', monospace"

function resolveHostMonoFont(): string {
  const computed = getComputedStyle(document.documentElement).getPropertyValue('--font-mono').trim()
  return computed || DEFAULT_TERMINAL_FONT
}

type PodExecTerminalProps = {
  clusterId: number
  namespace: string
  podName: string
  containers: string[]
  projectId?: number | string | null
}

export function PodExecTerminal({
  clusterId,
  namespace,
  podName,
  containers,
  projectId,
}: PodExecTerminalProps) {
  const [selectedContainer, setSelectedContainer] = useState(containers[0] ?? '')
  const [status, setStatus] = useState<'connecting' | 'connected' | 'closed' | 'error'>('connecting')
  const [statusMessage, setStatusMessage] = useState('')
  const [reconnectSeed, setReconnectSeed] = useState(0)
  const hostElementRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    setSelectedContainer(containers[0] ?? '')
  }, [podName, containers])

  useEffect(() => {
    const mountElement = hostElementRef.current
    if (!mountElement || !podName) {
      return
    }

    const terminal = new Terminal({
      cursorBlink: true,
      fontSize: 13,
      lineHeight: 1.35,
      fontFamily: resolveHostMonoFont(),
      theme: {
        background: '#18181b',
        foreground: '#e4e4e7',
        cursor: '#6694ff',
        selectionBackground: 'rgba(48, 114, 255, 0.35)',
      },
    })
    const fitAddon = new FitAddon()
    terminal.loadAddon(fitAddon)
    terminal.open(mountElement)
    fitAddon.fit()

    let cancelled = false
    if (document.fonts?.ready) {
      void document.fonts.ready.then(() => {
        if (cancelled) {
          return
        }
        terminal.options.fontFamily = resolveHostMonoFont()
        fitAddon.fit()
      })
    }

    const wsUrl = k8sApi.buildExecWebSocketUrl(
      clusterId,
      namespace,
      podName,
      selectedContainer,
      projectId,
    )
    setStatus('connecting')
    setStatusMessage('')
    const socket = new WebSocket(wsUrl)

    const sendResize = () => {
      if (socket.readyState === WebSocket.OPEN) {
        socket.send(JSON.stringify({ type: 'resize', cols: terminal.cols, rows: terminal.rows }))
      }
    }

    socket.onopen = () => {
      setStatus('connected')
      fitAddon.fit()
      sendResize()
      terminal.focus()
    }

    socket.onmessage = (event) => {
      const payload = JSON.parse(String(event.data)) as { type?: string; data?: string; detail?: string }
      if (payload.type === 'output' && payload.data) {
        terminal.write(payload.data)
      } else if (payload.type === 'error') {
        setStatus('error')
        setStatusMessage(payload.detail ?? '容器终端连接失败。')
        terminal.writeln(`\r\n[错误] ${payload.detail ?? '容器终端连接失败。'}`)
      }
    }

    socket.onerror = () => {
      setStatus('error')
      setStatusMessage('WebSocket 终端连接发生网络异常。')
    }

    socket.onclose = () => {
      setStatus((current) => (current === 'error' ? current : 'closed'))
    }

    const dataDisposable = terminal.onData((inputText) => {
      if (socket.readyState === WebSocket.OPEN) {
        socket.send(JSON.stringify({ type: 'input', data: inputText }))
      }
    })

    const resizeObserver = new ResizeObserver(() => {
      fitAddon.fit()
      sendResize()
    })
    resizeObserver.observe(mountElement)

    return () => {
      cancelled = true
      resizeObserver.disconnect()
      dataDisposable.dispose()
      socket.close()
      terminal.dispose()
    }
  }, [clusterId, namespace, podName, selectedContainer, projectId, reconnectSeed])

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-divider-regular bg-background-section px-3 py-2">
        <div className="flex items-center gap-2">
          <div className="w-40">
            <Select
              size="small"
              value={selectedContainer}
              onChange={(value) => setSelectedContainer(String(value))}
              options={containers.map((name) => ({ value: name, label: name }))}
              placeholder="选择容器"
            />
          </div>
          <Badge tone={status === 'connected' ? 'green' : status === 'error' ? 'red' : 'gray'} size="small">
            <StatusDot tone={status === 'connected' ? 'success' : status === 'error' ? 'error' : 'disabled'} />
            <span className="ml-1">
              {status === 'connected'
                ? 'Exec 终端已连接'
                : status === 'connecting'
                  ? '正在连接容器...'
                  : status === 'error'
                    ? '连接异常'
                    : '会话已断开'}
            </span>
          </Badge>
        </div>
        <Button size="small" variant="secondary" onClick={() => setReconnectSeed((value) => value + 1)}>
          重新连接
        </Button>
      </div>

      {statusMessage ? (
        <div className="rounded-lg border border-state-destructive-border bg-state-destructive-hover px-3 py-2 text-xs text-text-destructive">
          {statusMessage}
        </div>
      ) : null}

      <div className="k8s-xterm overflow-hidden rounded-lg border border-divider-regular bg-[#18181b] p-2">
        <div ref={hostElementRef} className="h-[420px] w-full" />
      </div>
    </div>
  )
}
