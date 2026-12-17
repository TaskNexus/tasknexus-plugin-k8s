import { useEffect, useMemo, useRef, useState } from 'react'
import {
  Badge,
  Button,
  Input,
  Select,
  StatusDot,
  Switch,
  errorMessage,
  streamSse,
} from '@tasknexus/plugin-sdk'
import { k8sApi } from '@/service/k8s-api'

type PodLogViewerProps = {
  clusterId: number
  namespace: string
  podName: string
  containers: string[]
  projectId?: number | string | null
  initialPrevious?: boolean
}

type LogEntry = {
  sequence: number
  text: string
}

export function PodLogViewer({
  clusterId,
  namespace,
  podName,
  containers,
  projectId,
  initialPrevious = false,
}: PodLogViewerProps) {
  const [selectedContainer, setSelectedContainer] = useState(containers[0] ?? '')
  const [tailLines, setTailLines] = useState('200')
  const [previous, setPrevious] = useState(initialPrevious)
  const [follow, setFollow] = useState(true)
  const [searchKeyword, setSearchKeyword] = useState('')
  const [connected, setConnected] = useState(false)
  const [streamError, setStreamError] = useState('')
  const [entries, setEntries] = useState<LogEntry[]>([])
  const containerRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    setSelectedContainer(containers[0] ?? '')
  }, [podName, containers])

  useEffect(() => {
    if (!podName) {
      return
    }
    const controller = new AbortController()
    setEntries([])
    setStreamError('')
    setConnected(false)

    const streamPath = k8sApi.buildLogStreamPath(clusterId, podName)
    void streamSse(
      streamPath,
      {
        namespace,
        container: selectedContainer,
        tail_lines: Number(tailLines) || 200,
        previous,
        timestamps: true,
        follow: follow && !previous,
        project_id: projectId,
      },
      (event) => {
        if (event.event === 'ready') {
          setConnected(true)
          return
        }
        if (event.event === 'log') {
          const payload = JSON.parse(event.data) as { seq?: number; line?: string }
          setEntries((current) => {
            const next = [...current, { sequence: payload.seq ?? current.length + 1, text: payload.line ?? '' }]
            return next.length > 5000 ? next.slice(next.length - 5000) : next
          })
          return
        }
        if (event.event === 'error') {
          const payload = JSON.parse(event.data) as { detail?: string }
          setStreamError(payload.detail ?? '日志流连接发生异常。')
          setConnected(false)
          return
        }
        if (event.event === 'done') {
          setConnected(false)
        }
      },
      controller.signal,
    ).catch((error) => {
      if (!controller.signal.aborted) {
        setStreamError(errorMessage(error, '无法建立实时日志连接。'))
        setConnected(false)
      }
    })

    return () => {
      controller.abort()
    }
  }, [clusterId, namespace, podName, selectedContainer, tailLines, previous, follow, projectId])

  useEffect(() => {
    if (!follow || !containerRef.current) {
      return
    }
    containerRef.current.scrollTop = containerRef.current.scrollHeight
  }, [entries, follow])

  const filteredEntries = useMemo(() => {
    const keyword = searchKeyword.trim().toLowerCase()
    if (!keyword) {
      return entries
    }
    return entries.filter((entry) => entry.text.toLowerCase().includes(keyword))
  }, [entries, searchKeyword])

  const handleDownload = () => {
    const blob = new Blob([entries.map((item) => item.text).join('\n')], { type: 'text/plain;charset=utf-8' })
    const downloadUrl = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = downloadUrl
    link.download = `${podName}-${selectedContainer || 'pod'}.log`
    link.click()
    URL.revokeObjectURL(downloadUrl)
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-divider-regular bg-background-section px-3 py-2">
        <div className="flex flex-wrap items-center gap-2">
          <div className="w-40">
            <Select
              size="small"
              value={selectedContainer}
              onChange={(value) => setSelectedContainer(String(value))}
              options={containers.map((name) => ({ value: name, label: name }))}
              placeholder="选择容器"
            />
          </div>
          <div className="w-32">
            <Select
              size="small"
              value={tailLines}
              onChange={(value) => setTailLines(String(value))}
              options={[
                { value: '100', label: '最近 100 行' },
                { value: '200', label: '最近 200 行' },
                { value: '500', label: '最近 500 行' },
                { value: '2000', label: '最近 2000 行' },
              ]}
            />
          </div>
          <Switch checked={previous} onChange={setPrevious} size="sm" label="上一次崩溃日志" />
          <Switch checked={follow} onChange={setFollow} size="sm" label="实时跟随" disabled={previous} />
        </div>
        <div className="flex items-center gap-2">
          <div className="w-52">
            <Input
              size="small"
              value={searchKeyword}
              onChange={(event) => setSearchKeyword(event.target.value)}
              placeholder="过滤关键词 (ERROR / OOM...)"
            />
          </div>
          <Button size="small" variant="secondary" onClick={() => setEntries([])}>
            清空
          </Button>
          <Button size="small" variant="secondary" onClick={handleDownload} disabled={entries.length === 0}>
            下载日志
          </Button>
        </div>
      </div>

      {streamError ? (
        <div className="rounded-lg border border-state-destructive-border bg-state-destructive-hover px-3 py-2 text-xs text-text-destructive">
          {streamError}
        </div>
      ) : null}

      <div className="overflow-hidden rounded-lg border border-divider-regular bg-[#18181b]">
        <div
          ref={containerRef}
          className="h-[420px] overflow-auto p-3 font-mono text-xs leading-5 text-[#e4e4e7]"
        >
          {filteredEntries.length === 0 ? (
            <div className="py-12 text-center font-sans text-xs text-[#a1a1aa]">
              {connected ? '已连接 SSE 日志流，等待容器输出...' : '暂无匹配的日志内容'}
            </div>
          ) : (
            filteredEntries.map((entry) => {
              const lowerText = entry.text.toLowerCase()
              const isErrorLine =
                lowerText.includes('error') ||
                lowerText.includes('fatal') ||
                lowerText.includes('panic') ||
                lowerText.includes('oom')
              const isWarnLine = !isErrorLine && lowerText.includes('warn')
              return (
                <div
                  key={`${entry.sequence}-${entry.text.slice(0, 16)}`}
                  className={`flex gap-3 whitespace-pre-wrap break-all px-1.5 py-0.5 ${
                    isErrorLine
                      ? 'rounded bg-[#f04438]/20 text-[#fecaca]'
                      : isWarnLine
                        ? 'text-[#fde68a]'
                        : ''
                  }`}
                >
                  <span className="w-10 shrink-0 select-none text-right tabular-nums text-[#71717a]">
                    {entry.sequence}
                  </span>
                  <span className="flex-1">{entry.text}</span>
                </div>
              )
            })
          )}
        </div>
        <div className="flex items-center justify-between border-t border-white/10 bg-[#141417] px-3 py-1.5 text-xs text-[#a1a1aa]">
          <div className="flex items-center gap-2">
            <StatusDot tone={connected ? 'success' : 'disabled'} pulse={connected} />
            <span>{connected ? 'SSE 实时连接中' : '日志流已结束'}</span>
            <Badge tone="gray" size="small">
              {filteredEntries.length} / {entries.length} 行
            </Badge>
          </div>
          <span>UTF-8 · LF</span>
        </div>
      </div>
    </div>
  )
}
