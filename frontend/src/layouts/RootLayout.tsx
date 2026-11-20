import { Outlet } from 'react-router-dom'
import Sidebar from '../components/layout/Sidebar'
import { Topbar } from '../components/layout/Topbar'
import MobileNav from '../components/layout/MobileNav'

export default function RootLayout() {
  return (
    <div className="app-bg min-h-screen">
      <div className="app-shell relative">
        <Sidebar />
        <div className="min-w-0 flex-1 flex flex-col">
          <Topbar />
          <main className="flex-1 min-h-0 overflow-y-auto overscroll-contain">
            <Outlet />
          </main>
          <MobileNav />
        </div>
      </div>
    </div>
  )
}
