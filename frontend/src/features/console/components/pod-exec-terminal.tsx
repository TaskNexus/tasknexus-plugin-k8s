import { useEffect, useRef, useState } from 'react'
import { FitAddon } from '@xterm/addon-fit'
import { Terminal } from '@xterm/xterm'
import { Badge, Button, Select, StatusDot, cn } from '@tasknexus/plugin-sdk'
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
  fillHeight?: boolean
}

export function PodExecTerminal({
  clusterId,
  namespace,
  podName,
  containers,
  projectId,
  fillHeight = false,
}: PodExecTerminalProps) {
  const [selectedContainer, setSelectedContainer] = useState(containers[0] ?? '')
  const [status, setStatus] = useState<'connecting' | 'connected' | 'closed' | 'error'>('connecting')
  const [statusMessage, setStatusMessage] = useState('')
  const [dimensions, setDimensions] = useState({ cols: 80, rows: 24 })
  const [reconnectSeed, setReconnectSeed] = useState(0)
  const hostElementRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    setSelectedContainer((current) =>
      containers.length > 0 && !containers.includes(current) ? containers[0] : current,
    )
  }, [podName, containers])

  useEffect(() => {
    const mountElement = hostElementRef.current
    if (!mountElement || !podName) {
      return
    }

    const terminal = new Terminal({
      cursorBlink: true,
      fontSize: 13,
      lineHeight: 1.38,
      fontFamily: resolveHostMonoFont(),
      theme: {
        background: '#131417',
        foreground: '#e4e4e7',
        cursor: '#6694ff',
        selectionBackground: 'rgba(48, 114, 255, 0.35)',
      },
    })
    const fitAddon = new FitAddon()
    terminal.loadAddon(fitAddon)
    terminal.open(mountElement)

    const fitAndSync = () => {
      if (mountElement.clientWidth === 0 || mountElement.clientHeight === 0) {
        return
      }
      fitAddon.fit()
      setDimensions({ cols: terminal.cols, rows: terminal.rows })
    }

    fitAndSync()

    let cancelled = false
    if (document.fonts?.ready) {
      void document.fonts.ready.then(() => {
        if (cancelled) {
          return
        }
        terminal.options.fontFamily = resolveHostMonoFont()
        fitAndSync()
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
      fitAndSync()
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
      fitAndSync()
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
    <div className={cn('flex flex-col', fillHeight ? 'h-full min-h-0' : 'gap-2.5')}>
      <div
        className={cn(
          'flex flex-wrap items-center justify-between gap-2 border-divider-subtle bg-background-section px-3 py-1.5',
          fillHeight ? 'shrink-0 border-b' : 'rounded-lg border border-divider-regular',
        )}
      >
        <div className="flex items-center gap-2">
          {containers.length > 0 ? (
            <div className="w-36">
              <Select
                size="small"
                value={selectedContainer}
                onChange={(value) => setSelectedContainer(String(value))}
                options={containers.map((name) => ({ value: name, label: name }))}
                placeholder="选择容器"
              />
            </div>
          ) : null}
          <Badge tone={status === 'connected' ? 'green' : status === 'error' ? 'red' : 'gray'} size="small">
            <StatusDot
              tone={status === 'connected' ? 'success' : status === 'error' ? 'error' : 'disabled'}
              pulse={status === 'connecting'}
            />
            <span className="ml-1">
              {status === 'connected'
                ? 'WebSocket Exec 已连接'
                : status === 'connecting'
                  ? '正在连接容器...'
                  : status === 'error'
                    ? '连接异常'
                    : '会话已断开'}
            </span>
          </Badge>
        </div>
        <Button size="small" variant="secondary" onClick={() => setReconnectSeed((value) => value + 1)}>
          <span className="icon-[ri--refresh-line] size-3.5" />
          重新连接
        </Button>
      </div>

      {statusMessage ? (
        <div className="shrink-0 border-b border-state-destructive-border bg-state-destructive-hover px-3 py-1.5 text-text-destructive system-xs-regular">
          {statusMessage}
        </div>
      ) : null}

      <div
        className={cn(
          'k8s-xterm flex flex-col overflow-hidden bg-[#131417]',
          fillHeight ? 'min-h-0 flex-1' : 'rounded-lg border border-divider-regular',
        )}
      >
        <div ref={hostElementRef} className={cn('w-full p-2', fillHeight ? 'min-h-0 flex-1' : 'h-[400px]')} />
        <div className="flex shrink-0 items-center justify-between border-t border-white/10 bg-[#18191d] px-3 py-1 text-[#a1a1aa] system-2xs-regular tabular-nums">
          <span>
            PTY {dimensions.cols}×{dimensions.rows} · {namespace}/{podName}
            {selectedContainer ? ` (${selectedContainer})` : ''}
          </span>
          <span>容器 Web Exec 会话已纳入平台审计</span>
        </div>
      </div>
    </div>
  )
}
