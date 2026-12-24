import '@testing-library/jest-dom/vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { copyToClipboard, streamSse } from '@tasknexus/plugin-sdk'
import { PodLogViewer } from '@/features/console/components/pod-log-viewer'
import { parseAnsiLine, stripAnsi } from '@/features/console/lib/ansi-log'

describe('ansi-log', () => {
  it('parses Rust tracing ANSI sequences into styled segments and clean plainText', () => {
    const rawLine =
      '2026-12-24T19:20:08.055893195+08:00 \x1b[2m2026-12-24T11:20:08.055850Z\x1b[0m \x1b[32m INFO\x1b[0m \x1b[2mdatahub_backend::formula_cache::eval_cache\x1b[0m\x1b[2m:\x1b[0m formula cache component evaluated \x1b[3mworkspace_id\x1b[0m\x1b[2m=\x1b[0m724d6f1c15391da6'
    const parsed = parseAnsiLine(rawLine)

    expect(parsed.plainText).toBe(
      '2026-12-24T19:20:08.055893195+08:00 2026-12-24T11:20:08.055850Z  INFO datahub_backend::formula_cache::eval_cache: formula cache component evaluated workspace_id=724d6f1c15391da6',
    )
    expect(parsed.plainText).not.toContain('\x1b')
    expect(parsed.plainText).not.toContain('[2m')
    expect(parsed.plainText).not.toContain('[32m')

    expect(parsed.segments.find((segment) => segment.text === '2026-12-24T11:20:08.055850Z')).toEqual({
      text: '2026-12-24T11:20:08.055850Z',
      className: 'opacity-60',
    })
    expect(parsed.segments.find((segment) => segment.text === ' INFO')).toEqual({
      text: ' INFO',
      style: { color: 'var(--k8s-ansi-2)' },
    })
    expect(parsed.segments.find((segment) => segment.text === 'workspace_id')).toEqual({
      text: 'workspace_id',
      className: 'italic',
    })
  })

  it('supports combined SGR styles, 256-color, truecolor, inverse, and partial resets', () => {
    const rawLine =
      '\x1b[1;31;4malert\x1b[24m \x1b[38;5;196mhot\x1b[39m \x1b[38;2;12;34;56mrgb\x1b[0m \x1b[7minv\x1b[27mplain'
    const parsed = parseAnsiLine(rawLine)

    expect(parsed.plainText).toBe('alert hot rgb invplain')
    expect(parsed.segments[0]).toEqual({
      text: 'alert',
      className: 'font-semibold underline',
      style: { color: 'var(--k8s-ansi-1)' },
    })
    expect(parsed.segments[2]).toEqual({
      text: 'hot',
      className: 'font-semibold',
      style: { color: 'rgb(255, 0, 0)' },
    })
    expect(parsed.segments[4]).toEqual({
      text: 'rgb',
      className: 'font-semibold',
      style: { color: 'rgb(12, 34, 56)' },
    })
    expect(parsed.segments[6]).toEqual({
      text: 'inv',
      style: {
        color: 'var(--color-components-panel-bg)',
        backgroundColor: 'var(--color-text-primary)',
      },
    })
    expect(parsed.segments[7]).toEqual({ text: 'plain' })
  })

  it('strips non-SGR CSI, OSC hyperlinks, stray control characters, and overwrites carriage returns', () => {
    const rawLine = 'progress 50%\r\x1b[2K\x1b]8;;https://example.com\x07link\x1b]8;;\x07\x00 done'
    expect(stripAnsi(rawLine)).toBe('link done')
    expect(parseAnsiLine(rawLine)).toEqual({
      plainText: 'link done',
      segments: [{ text: 'link done' }],
    })
  })
})

describe('PodLogViewer ANSI rendering', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it('renders styled ANSI logs without escape artifacts and uses plainText for level detection, search, and copy', async () => {
    vi.mocked(streamSse).mockImplementationOnce(async (_path, _body, onEvent) => {
      onEvent?.({ event: 'ready', data: '{}' })
      onEvent?.({
        event: 'log',
        data: JSON.stringify({
          seq: 1,
          line: '2026-12-24T19:20:08Z \x1b[32mINFO\x1b[0m \x1b[3mworkspace_id\x1b[0m=abc123',
        }),
      })
      onEvent?.({
        event: 'log',
        data: JSON.stringify({
          seq: 2,
          line: '2026-12-24T19:20:09Z \x1b[31mERR\x1b[0mOR failed to load cache',
        }),
      })
    })

    const { container } = render(
      <PodLogViewer
        clusterId={1}
        namespace="default"
        podName="tn-psvc-datahub-engine-0"
        containers={['engine']}
      />,
    )

    await screen.findByText('workspace_id')
    expect(container.textContent).not.toContain('\x1b')
    expect(container.textContent).not.toContain('[32m')
    expect(container.textContent).not.toContain('[3m')

    const infoNode = screen.getByText('INFO')
    expect(infoNode).toHaveStyle({ color: 'var(--k8s-ansi-2)' })
    expect(screen.getByText('workspace_id')).toHaveClass('italic')

    expect(screen.getByRole('button', { name: '全部 2' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'ERROR 1' })).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '复制' }))
    await waitFor(() =>
      expect(copyToClipboard).toHaveBeenCalledWith(
        '2026-12-24T19:20:08Z INFO workspace_id=abc123\n2026-12-24T19:20:09Z ERROR failed to load cache',
      ),
    )

    fireEvent.change(screen.getByPlaceholderText('过滤关键词 (OOM / ERROR...)'), {
      target: { value: 'ERROR failed' },
    })
    expect(screen.queryByText('workspace_id')).not.toBeInTheDocument()
    expect(screen.getByText('ERR')).toBeInTheDocument()
    expect(screen.getByText((_, node) => node?.textContent === '2026-12-24T19:20:09Z ERROR failed to load cache')).toBeInTheDocument()
  })
})
