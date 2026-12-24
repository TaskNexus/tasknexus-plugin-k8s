import { Fragment, useEffect, useMemo, useRef, useState } from 'react'
import {
  Badge,
  Button,
  Input,
  SegmentedControl,
  Select,
  StatusDot,
  Switch,
  cn,
  copyToClipboard,
  errorMessage,
  streamSse,
  toast,
} from '@tasknexus/plugin-sdk'
import { parseAnsiLine, type AnsiSegment } from '@/features/console/lib/ansi-log'
import { k8sApi } from '@/service/k8s-api'

type PodLogViewerProps = {
  clusterId: number
  namespace: string
  podName: string
  containers: string[]
  projectId?: number | string | null
  initialPrevious?: boolean
  fillHeight?: boolean
}

type LogEntry = {
  sequence: number
  plainText: string
  segments: AnsiSegment[]
  level: 'normal' | 'warn' | 'error'
}

type LogLevelFilter = 'all' | 'warn' | 'error'

function detectLogLevel(line: string): LogEntry['level'] {
  const lower = line.toLowerCase()
  if (
    lower.includes('error') ||
    lower.includes('fatal') ||
    lower.includes('panic') ||
    lower.includes('oom') ||
    lower.includes('exception') ||
    lower.includes('sigkill')
  ) {
    return 'error'
  }
  if (lower.includes('warn')) {
    return 'warn'
  }
  return 'normal'
}

export function PodLogViewer({
  clusterId,
  namespace,
  podName,
  containers,
  projectId,
  initialPrevious = false,
  fillHeight = false,
}: PodLogViewerProps) {
  const [selectedContainer, setSelectedContainer] = useState(containers[0] ?? '')
  const [tailLines, setTailLines] = useState('200')
  const [previous, setPrevious] = useState(initialPrevious)
  const [follow, setFollow] = useState(!initialPrevious)
  const [wrapLines, setWrapLines] = useState(true)
  const [levelFilter, setLevelFilter] = useState<LogLevelFilter>('all')
  const [searchKeyword, setSearchKeyword] = useState('')
  const [connected, setConnected] = useState(false)
  const [streamError, setStreamError] = useState('')
  const [entries, setEntries] = useState<LogEntry[]>([])
  const containerRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    setSelectedContainer((current) =>
      containers.length > 0 && !containers.includes(current) ? containers[0] : current,
    )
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
          const parsed = parseAnsiLine(payload.line ?? '')
          setEntries((current) => {
            const next: LogEntry[] = [
              ...current,
              {
                sequence: payload.seq ?? current.length + 1,
                plainText: parsed.plainText,
                segments: parsed.segments,
                level: detectLogLevel(parsed.plainText),
              },
            ]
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

  const counts = useMemo(() => {
    let warnCount = 0
    let errorCount = 0
    for (const entry of entries) {
      if (entry.level === 'warn') warnCount += 1
      if (entry.level === 'error') errorCount += 1
    }
    return { total: entries.length, warn: warnCount, error: errorCount }
  }, [entries])

  const filteredEntries = useMemo(() => {
    const keyword = searchKeyword.trim().toLowerCase()
    return entries.filter((entry) => {
      if (levelFilter !== 'all' && entry.level !== levelFilter) {
        return false
      }
      if (!keyword) {
        return true
      }
      return entry.plainText.toLowerCase().includes(keyword)
    })
  }, [entries, levelFilter, searchKeyword])

  const handleCopy = async () => {
    const content = filteredEntries.map((item) => item.plainText).join('\n')
    await copyToClipboard(content)
    toast.success(`已复制 ${filteredEntries.length} 行日志。`)
  }

  const handleDownload = () => {
    const blob = new Blob([filteredEntries.map((item) => item.plainText).join('\n')], {
      type: 'text/plain;charset=utf-8',
    })
    const downloadUrl = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = downloadUrl
    link.download = `${podName}-${selectedContainer || 'pod'}.log`
    link.click()
    URL.revokeObjectURL(downloadUrl)
  }

  return (
    <div className={cn('flex flex-col', fillHeight ? 'h-full min-h-0' : 'gap-2.5')}>
      <div
        className={cn(
          'flex flex-wrap items-center justify-between gap-2 border-divider-subtle bg-background-section px-3 py-1.5',
          fillHeight ? 'shrink-0 border-b' : 'rounded-lg border border-divider-regular',
        )}
      >
        <div className="flex flex-wrap items-center gap-2">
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
          <div className="w-28">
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
          <SegmentedControl
            size="small"
            value={levelFilter}
            onChange={(value) => setLevelFilter(value as LogLevelFilter)}
            options={[
              { value: 'all', label: `全部 ${counts.total}` },
              { value: 'warn', label: `WARN ${counts.warn}` },
              { value: 'error', label: `ERROR ${counts.error}` },
            ]}
          />
          <Switch checked={previous} onChange={setPrevious} size="sm" label="上次崩溃" />
          <Switch checked={follow} onChange={setFollow} size="sm" label="跟随" disabled={previous} />
          <Switch checked={wrapLines} onChange={setWrapLines} size="sm" label="换行" />
        </div>

        <div className="flex items-center gap-1.5">
          <div className="w-44">
            <Input
              size="small"
              value={searchKeyword}
              onChange={(event) => setSearchKeyword(event.target.value)}
              placeholder="过滤关键词 (OOM / ERROR...)"
            />
          </div>
          <Button size="small" variant="secondary" onClick={() => setEntries([])}>
            清空
          </Button>
          <Button
            size="small"
            variant="secondary"
            disabled={filteredEntries.length === 0}
            onClick={() => void handleCopy()}
          >
            复制
          </Button>
          <Button
            size="small"
            variant="secondary"
            disabled={filteredEntries.length === 0}
            onClick={handleDownload}
          >
            下载
          </Button>
        </div>
      </div>

      {streamError ? (
        <div className="shrink-0 border-b border-state-destructive-border bg-state-destructive-hover px-3 py-1.5 text-text-destructive system-xs-regular">
          {streamError}
        </div>
      ) : null}

      <div
        className={cn(
          'flex min-h-0 flex-1 flex-col overflow-hidden bg-components-panel-bg',
          !fillHeight && 'rounded-lg border border-divider-regular',
        )}
      >
        <div
          ref={containerRef}
          className={cn(
            'k8s-ansi-log overflow-auto p-2.5 text-text-secondary system-xs-regular leading-5',
            fillHeight ? 'min-h-0 flex-1' : 'h-[400px]',
          )}
        >
          {filteredEntries.length === 0 ? (
            <div className="py-12 text-center text-text-tertiary system-xs-regular">
              {connected ? '已连接 SSE 实时日志流，等待容器输出...' : '暂无匹配的日志内容'}
            </div>
          ) : (
            <div className="flex flex-col gap-0.5">
              {filteredEntries.map((entry) => (
                <div
                  key={entry.sequence}
                  className={cn(
                    'flex gap-3 rounded px-1.5 py-0.5',
                    wrapLines ? 'whitespace-pre-wrap break-all' : 'whitespace-pre',
                    entry.level === 'error' && 'bg-state-destructive-hover text-text-destructive',
                    entry.level === 'warn' && 'bg-state-warning-hover text-text-warning',
                  )}
                >
                  <span className="w-10 shrink-0 select-none text-right tabular-nums text-text-quaternary">
                    {entry.sequence}
                  </span>
                  <span className="min-w-0 flex-1 tabular-nums">
                    {entry.segments.length === 0
                      ? '\u00a0'
                      : entry.segments.map((segment, index) =>
                          segment.className || segment.style ? (
                            <span key={index} className={segment.className} style={segment.style}>
                              {segment.text}
                            </span>
                          ) : (
                            <Fragment key={index}>{segment.text}</Fragment>
                          ),
                        )}
                  </span>
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="flex shrink-0 items-center justify-between border-t border-divider-subtle bg-background-section px-3 py-1 text-text-tertiary system-2xs-regular tabular-nums">
          <div className="flex items-center gap-2">
            <StatusDot tone={connected ? 'success' : previous ? 'warning' : 'disabled'} pulse={connected} />
            <span>
              {connected ? 'SSE 实时连接中' : previous ? '已加载上一次崩溃日志 (--previous)' : '日志流已结束'}
            </span>
            <Badge tone="gray" size="small" className="tabular-nums">
              {filteredEntries.length} / {entries.length} 行
            </Badge>
          </div>
          <span>
            {namespace}/{podName}
            {selectedContainer ? ` · ${selectedContainer}` : ''} · UTF-8
          </span>
        </div>
      </div>
    </div>
  )
}
