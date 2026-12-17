import { createElement, type InputHTMLAttributes, type ReactNode, type TextareaHTMLAttributes } from 'react'

export function definePlugin<T>(plugin: T): T {
  return plugin
}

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
  success: () => {},
  error: () => {},
}

export function usePermission(): boolean {
  return true
}

export function useCurrentProjectId(): number | null {
  return null
}

export function useProjects() {
  return { data: [], isLoading: false }
}

export async function streamSse() {}

export function compileStagesToCells(_stages: unknown[], cells: unknown[]) {
  return cells
}

export function createStageActivityCell(spec: { label?: string }) {
  return { id: spec.label ?? 'node-1' }
}

export function Alert({ children }: { children?: ReactNode }) {
  return createElement('div', null, children)
}

export function Badge({ children }: { children?: ReactNode }) {
  return createElement('span', null, children)
}

export function StatusDot() {
  return createElement('span')
}

export function Button({
  children,
  onClick,
  disabled,
}: {
  children?: ReactNode
  onClick?: () => void
  disabled?: boolean
}) {
  return createElement('button', { type: 'button', disabled, onClick }, children)
}

export function Card({ children }: { children?: ReactNode }) {
  return createElement('div', null, children)
}

export function PageHeader({ title, children }: { title: string; children?: ReactNode }) {
  return createElement('header', null, createElement('h1', null, title), children)
}

export function PageBody({ children }: { children?: ReactNode }) {
  return createElement('main', null, children)
}

export function Loading({ label }: { label?: string }) {
  return createElement('div', null, label)
}

export function EmptyState({ title }: { title: string }) {
  return createElement('div', null, title)
}

export function Field({ label, children }: { label: string; children?: ReactNode }) {
  return createElement('label', null, createElement('span', null, label), children)
}

export function Input(props: InputHTMLAttributes<HTMLInputElement>) {
  return createElement('input', props)
}

export function SearchInput({ value, onChange }: { value: string; onChange: (next: string) => void }) {
  return createElement('input', {
    value,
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
    options.map((option) => createElement('option', { key: String(option.value), value: option.value }, option.label)),
  )
}

export function SegmentedControl({
  value,
  options,
  onChange,
}: {
  value: string
  options: Array<{ value: string; label: string }>
  onChange: (value: string) => void
}) {
  return createElement(
    'div',
    null,
    options.map((option) =>
      createElement(
        'button',
        { key: option.value, type: 'button', 'data-active': option.value === value, onClick: () => onChange(option.value) },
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
  items: Array<{ value: string; label: string }>
  onChange: (value: string) => void
}) {
  return createElement(
    'div',
    null,
    items.map((item) =>
      createElement(
        'button',
        { key: item.value, type: 'button', 'data-active': item.value === value, onClick: () => onChange(item.value) },
        item.label,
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

export function Dialog({ open, title, children }: { open: boolean; title?: ReactNode; children?: ReactNode }) {
  if (!open) {
    return null
  }
  return createElement('div', { role: 'dialog' }, createElement('h2', null, title), children)
}

export function Drawer({ open, title, children }: { open: boolean; title?: ReactNode; children?: ReactNode }) {
  if (!open) {
    return null
  }
  return createElement('div', { role: 'dialog' }, createElement('h2', null, title), children)
}
