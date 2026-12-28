import {
  cloneElement,
  createElement,
  useState,
  type InputHTMLAttributes,
  type ReactElement,
  type ReactNode,
  type TextareaHTMLAttributes,
} from 'react'
import { vi } from 'vitest'

export function definePlugin<T>(plugin: T): T {
  return plugin
}

export function cn(...inputs: Array<string | false | null | undefined>): string {
  return inputs.filter(Boolean).join(' ')
}

export const copyToClipboard = vi.fn(async (_text: string) => {})

export const http = {
  get: async () => ({ data: {} }),
  post: async () => ({ data: {} }),
  patch: async () => ({ data: {} }),
  put: async () => ({ data: {} }),
  delete: async () => ({ data: {} }),
}

export const tokenStorage = {
  get access() {
    return 'mock-access-token'
  },
  get refresh() {
    return null
  },
  set() {},
  clear() {},
}

export function listOf<T>(data: T[] | { results?: T[] }): T[] {
  return Array.isArray(data) ? data : data.results ?? []
}

export function errorMessage(error: unknown, fallback = ''): string {
  if (error instanceof Error && error.message) {
    return error.message
  }
  return fallback || String(error ?? '')
}

export function formatRelative(value: string | null | undefined): string {
  return value ?? ''
}

export function buildPluginConfigPath(pluginId: string): string {
  return `/plugins/${pluginId}/config`
}

export const toast = {
  success: vi.fn(),
  error: vi.fn(),
}

export const confirm = vi.fn(
  async (_options?: {
    title?: ReactNode
    description?: ReactNode
    confirmText?: string
    cancelText?: string
    destructive?: boolean
  }): Promise<boolean> => true,
)

export function usePermission(): boolean {
  return true
}

export function useCurrentProjectId(): number | null {
  return null
}

export function useProjects() {
  return { data: [] as Array<{ id: number; name: string }>, isLoading: false }
}

export const streamSse = vi.fn(
  async (
    _path?: string,
    _body?: unknown,
    _onEvent?: (event: { event: string; data: string }) => void,
    _signal?: AbortSignal,
  ) => {},
)

export function compileStagesToCells(_stages: unknown[], cells: unknown[]) {
  return cells
}

export function createStageActivityCell(spec: { label?: string }) {
  return { id: spec.label ?? 'node-1' }
}

export function Alert({
  title,
  action,
  children,
}: {
  title?: ReactNode
  action?: ReactNode
  children?: ReactNode
}) {
  return createElement('div', { role: 'alert' }, title, children, action)
}

export function Badge({ children }: { children?: ReactNode }) {
  return createElement('span', null, children)
}

export function StatusDot({ tone }: { tone?: string }) {
  return createElement('span', { 'data-testid': 'status-dot', 'data-tone': tone })
}

export function Button({
  children,
  onClick,
  disabled,
  loading,
}: {
  children?: ReactNode
  onClick?: () => void
  disabled?: boolean
  loading?: boolean
}) {
  return createElement(
    'button',
    {
      type: 'button',
      disabled: Boolean(disabled || loading),
      'data-loading': loading ? 'true' : 'false',
      onClick,
    },
    children,
  )
}

export function Card({ children, className }: { children?: ReactNode; className?: string }) {
  return createElement('div', { className }, children)
}

export function Panel({
  children,
  className,
  onClick,
}: {
  children?: ReactNode
  className?: string
  onClick?: () => void
}) {
  return createElement('div', { className, onClick }, children)
}

export function IconButton({
  label,
  onClick,
  disabled,
}: {
  icon?: string
  label: string
  onClick?: () => void
  disabled?: boolean
}) {
  return createElement(
    'button',
    {
      type: 'button',
      'aria-label': label,
      disabled,
      onClick,
    },
    label,
  )
}

export function Tooltip({ children }: { content?: ReactNode; side?: string; children: ReactNode }) {
  return createElement('span', null, children)
}

export function Popover({
  trigger,
  children,
  open,
  onOpenChange,
}: {
  trigger: ReactElement<{ onClick?: () => void }>
  children: ReactNode | ((close: () => void) => ReactNode)
  open?: boolean
  onOpenChange?: (open: boolean) => void
  side?: string
  align?: string
  sideOffset?: number
  className?: string
}) {
  const [innerOpen, setInnerOpen] = useState(false)
  const isOpen = open ?? innerOpen
  const setOpen = (next: boolean) => {
    setInnerOpen(next)
    onOpenChange?.(next)
  }
  const triggerNode = cloneElement(trigger, {
    onClick: () => {
      trigger.props.onClick?.()
      setOpen(!isOpen)
    },
  })
  return createElement(
    'div',
    null,
    triggerNode,
    isOpen
      ? createElement(
          'div',
          { role: 'dialog' },
          typeof children === 'function' ? children(() => setOpen(false)) : children,
        )
      : null,
  )
}

export function DropdownMenu({
  trigger,
  items,
}: {
  trigger: ReactNode
  items: Array<{ type?: string; label?: ReactNode; onSelect?: () => void }>
}) {
  return createElement(
    'div',
    null,
    trigger,
    items.map((item, index) =>
      item.onSelect
        ? createElement('button', { key: index, type: 'button', onClick: item.onSelect }, item.label)
        : null,
    ),
  )
}

export function DataTable<Row>({
  columns,
  rows,
  rowKey,
  loading,
  emptyText = '暂无数据',
  onRowClick,
}: {
  columns: Array<{ key: string; title: ReactNode; render: (row: Row, index: number) => ReactNode }>
  rows: Row[]
  rowKey: (row: Row) => string | number
  loading?: boolean
  emptyText?: ReactNode
  onRowClick?: (row: Row) => void
}) {
  if (loading && rows.length === 0) {
    return createElement('div', null, 'loading')
  }
  if (rows.length === 0) {
    return createElement('div', null, emptyText)
  }
  return createElement(
    'table',
    null,
    createElement(
      'thead',
      null,
      createElement(
        'tr',
        null,
        columns.map((column) => createElement('th', { key: column.key }, column.title)),
      ),
    ),
    createElement(
      'tbody',
      null,
      rows.map((row, index) =>
        createElement(
          'tr',
          {
            key: String(rowKey(row)),
            onClick: onRowClick ? () => onRowClick(row) : undefined,
          },
          columns.map((column) => createElement('td', { key: column.key }, column.render(row, index))),
        ),
      ),
    ),
  )
}

export function PageHeader({ title, children }: { title: string; children?: ReactNode }) {
  return createElement('header', null, createElement('h1', null, title), children)
}

export function PageBody({ children }: { children?: ReactNode }) {
  return createElement('main', null, children)
}

export function Loading({ label }: { label?: string }) {
  return createElement('div', null, label ?? 'loading')
}

export function EmptyState({
  title,
  description,
  action,
}: {
  title: ReactNode
  description?: ReactNode
  action?: ReactNode
}) {
  return createElement('div', null, createElement('div', null, title), description, action)
}

export function Field({
  label,
  action,
  children,
}: {
  label?: ReactNode
  action?: ReactNode
  children?: ReactNode
}) {
  return createElement('label', null, createElement('span', null, label), action, children)
}

export function Input(props: InputHTMLAttributes<HTMLInputElement>) {
  return createElement('input', props)
}

export function SearchInput({
  value,
  placeholder,
  onChange,
}: {
  value: string
  placeholder?: string
  onChange: (next: string) => void
}) {
  return createElement('input', {
    value,
    placeholder,
    onChange: (event: { target: { value: string } }) => onChange(event.target.value),
  })
}

export function TemplateInput({ value, onChange }: { value: string; onChange: (next: string) => void }) {
  return createElement('input', {
    value,
    onChange: (event: { target: { value: string } }) => onChange(event.target.value),
  })
}

export function Textarea(props: TextareaHTMLAttributes<HTMLTextAreaElement> & { mono?: boolean }) {
  const { mono: _mono, ...rest } = props
  return createElement('textarea', rest)
}

export function CodeEditor({ value, onChange }: { value: string; onChange: (next: string) => void }) {
  return createElement('textarea', {
    value,
    onChange: (event: { target: { value: string } }) => onChange(event.target.value),
  })
}

export function Select({
  value,
  options,
  onChange,
}: {
  value: string | number
  options: Array<{ value: string | number; label: string }>
  onChange: (value: string | number) => void
}) {
  return createElement(
    'select',
    {
      value,
      onChange: (event: { target: { value: string } }) => onChange(event.target.value),
    },
    options.map((option) =>
      createElement('option', { key: String(option.value), value: option.value }, option.label),
    ),
  )
}

export function SegmentedControl({
  value,
  options,
  onChange,
}: {
  value: string
  options: Array<{ value: string; label: ReactNode }>
  onChange: (value: string) => void
}) {
  return createElement(
    'div',
    null,
    options.map((option) =>
      createElement(
        'button',
        {
          key: option.value,
          type: 'button',
          'data-active': option.value === value,
          onClick: () => onChange(option.value),
        },
        option.label,
      ),
    ),
  )
}

export function Tabs({
  value,
  items,
  onChange,
}: {
  value: string
  items: Array<{ value: string; label: ReactNode; badge?: ReactNode }>
  onChange: (value: string) => void
}) {
  return createElement(
    'div',
    { role: 'tablist' },
    items.map((item) =>
      createElement(
        'button',
        {
          key: item.value,
          type: 'button',
          role: 'tab',
          'aria-selected': item.value === value,
          'data-active': item.value === value,
          onClick: () => onChange(item.value),
        },
        item.label,
        item.badge,
      ),
    ),
  )
}

export function Switch({ checked, onChange }: { checked: boolean; onChange: (checked: boolean) => void }) {
  return createElement('input', {
    type: 'checkbox',
    checked,
    onChange: (event: { target: { checked: boolean } }) => onChange(event.target.checked),
  })
}

export function SettingSwitch({
  title,
  description,
  checked,
  disabled,
  onChange,
}: {
  title: ReactNode
  description?: ReactNode
  checked: boolean
  disabled?: boolean
  onChange: (checked: boolean) => void
}) {
  return createElement(
    'label',
    null,
    createElement('span', null, title),
    description ? createElement('span', null, description) : null,
    createElement('input', {
      type: 'checkbox',
      checked,
      disabled,
      onChange: (event: { target: { checked: boolean } }) => onChange(event.target.checked),
    }),
  )
}

export function SecretField({
  label,
  value,
  placeholder,
  disabled,
  onChange,
}: {
  label: string
  value: string
  placeholder?: string
  disabled?: boolean
  onChange: (value: string) => void
}) {
  return createElement(
    'label',
    null,
    createElement('span', null, label),
    createElement('input', {
      type: 'password',
      value,
      placeholder,
      disabled,
      onChange: (event: { target: { value: string } }) => onChange(event.target.value),
    }),
  )
}

export function ResourceToolbar({
  search,
  onSearchChange,
  searchPlaceholder,
  filters,
  summary,
  actions,
}: {
  search?: string
  onSearchChange?: (value: string) => void
  searchPlaceholder?: string
  filters?: ReactNode
  summary?: ReactNode
  actions?: ReactNode
}) {
  return createElement(
    'div',
    null,
    onSearchChange
      ? createElement('input', {
          value: search ?? '',
          placeholder: searchPlaceholder,
          onChange: (event: { target: { value: string } }) => onSearchChange(event.target.value),
        })
      : null,
    filters,
    summary,
    actions,
  )
}

export function SettingsSection({
  title,
  description,
  badge,
  actions,
  children,
}: {
  title: ReactNode
  description?: ReactNode
  badge?: ReactNode
  actions?: ReactNode
  children?: ReactNode
}) {
  return createElement(
    'section',
    null,
    createElement('div', null, createElement('h3', null, title), badge, description, actions),
    children,
  )
}

export function SettingsQueryGuard({
  isLoading,
  isError,
  error,
  errorTitle,
  onRetry,
  children,
}: {
  isLoading: boolean
  isError: boolean
  error?: unknown
  errorTitle?: ReactNode
  onRetry?: () => void
  children: ReactNode
}) {
  if (isLoading) {
    return createElement('div', null, 'loading')
  }
  if (isError) {
    return createElement(
      'div',
      { role: 'alert' },
      errorTitle,
      errorMessage(error),
      onRetry ? createElement('button', { type: 'button', onClick: onRetry }, 'Retry') : null,
    )
  }
  return createElement('div', null, children)
}

export function Dialog({
  open,
  title,
  footer,
  children,
}: {
  open: boolean
  title?: ReactNode
  footer?: ReactNode
  children?: ReactNode
}) {
  if (!open) {
    return null
  }
  return createElement('div', { role: 'dialog' }, createElement('h2', null, title), children, footer)
}

export function Drawer({
  open,
  title,
  footer,
  children,
}: {
  open: boolean
  title?: ReactNode
  footer?: ReactNode
  children?: ReactNode
}) {
  if (!open) {
    return null
  }
  return createElement('div', { role: 'dialog' }, createElement('h2', null, title), children, footer)
}
