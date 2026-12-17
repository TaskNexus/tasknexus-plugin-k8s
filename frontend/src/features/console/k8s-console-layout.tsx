import { Outlet } from 'react-router'

export function K8sConsoleLayout() {
  return (
    <div className="flex min-h-full flex-col">
      <Outlet />
    </div>
  )
}
