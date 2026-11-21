import { motion } from 'motion/react'
import { NavLink } from 'react-router-dom'
import {
  FiClock,
  FiDownload,
  FiFilm,
  FiHome,
  FiLogOut,
  FiSettings,
  FiTv,
  FiList,
} from 'react-icons/fi'
import { useAuth } from '../../features/auth/AuthContext'
import { Avatar } from '../ui'

const LIB_NAV = [
  { to: '/', label: 'Главная', icon: FiHome, end: true },
  { to: '/films', label: 'Фильмы', icon: FiFilm },
  { to: '/serials', label: 'Сериалы', icon: FiTv },
]

const MEDIA_NAV = [
  { to: '/continue', label: 'Продолжить просмотр', icon: FiClock },
  { to: '/downloads', label: 'Загрузки', icon: FiDownload },
  { to: '/tasks', label: 'Задачи', icon: FiList },
]

function NavItems({
  items,
  onNavigate,
}: {
  items: Array<{ to: string; label: string; icon: typeof FiHome; end?: boolean }>
  onNavigate?: () => void
}) {
  return (
    <>
      {items.map((item) => (
        <NavLink key={item.to} to={item.to} end={item.end} onClick={onNavigate}>
          {({ isActive }) => (
            <div
              className={`group relative flex items-center gap-3 rounded-xl px-3 py-2.5 text-sm transition-all duration-200 ${
                isActive
                  ? 'bg-white/[.09] text-white shadow-sm ring-1 ring-white/[.06]'
                  : 'text-ink-300 hover:bg-white/[.05] hover:text-white'
              }`}
            >
              <item.icon
                className={`transition-colors shrink-0 ${isActive ? 'text-accent-400' : 'text-ink-400 group-hover:text-ink-200'}`}
                size={18}
              />
              <span>{item.label}</span>
              {isActive && (
                <motion.span
                  layoutId="nav-active"
                  className="ml-auto h-1.5 w-1.5 rounded-full bg-accent-400"
                />
              )}
            </div>
          )}
        </NavLink>
      ))}
    </>
  )
}

export function Brand({ compact = false }: { compact?: boolean }) {
  return (
    <div className="flex items-center gap-3">
      <div className="grid h-10 w-10 place-items-center rounded-2xl bg-gradient-to-br from-accent-400 to-burgundy-800 text-lg font-black text-white shadow-glow">
        Z
      </div>
      {!compact && (
        <div>
          <div className="text-[16px] font-black tracking-tight text-white leading-none">Zef</div>
          <div className="text-[9px] font-semibold uppercase tracking-[.24em] text-ink-400 mt-1">
            Media
          </div>
        </div>
      )}
    </div>
  )
}

export default function Sidebar({ onNavigate }: { onNavigate?: () => void }) {
  const { user, logout } = useAuth()
  const isAdmin = user?.role === 'admin'

  return (
    <aside className="hidden lg:flex w-[264px] shrink-0 flex-col border-r border-white/[.06] bg-gradient-to-b from-white/[.03] to-transparent px-5 py-6">
      <Brand />

      <div className="mt-9 text-[10px] font-semibold uppercase tracking-[.2em] text-ink-500 px-3">
        Библиотека
      </div>
      <nav className="mt-3 flex flex-col gap-1">
        <NavItems items={LIB_NAV} onNavigate={onNavigate} />
      </nav>

      <div className="mt-6 text-[10px] font-semibold uppercase tracking-[.2em] text-ink-500 px-3">
        Медиатека
      </div>
      <nav className="mt-3 flex flex-1 flex-col gap-1">
        <NavItems items={MEDIA_NAV} onNavigate={onNavigate} />
        {isAdmin && (
          <NavLink to="/settings" onClick={onNavigate}>
            {({ isActive }) => (
              <div
                className={`group flex items-center gap-3 rounded-xl px-3 py-2.5 text-sm transition-all duration-200 ${
                  isActive
                    ? 'bg-white/[.09] text-white shadow-sm ring-1 ring-white/[.06]'
                    : 'text-ink-300 hover:bg-white/[.05] hover:text-white'
                }`}
              >
                <FiSettings
                  className={`transition-colors shrink-0 ${isActive ? 'text-accent-400' : 'text-ink-400 group-hover:text-ink-200'}`}
                  size={18}
                />
                <span>Настройки</span>
                {isActive && <span className="ml-auto h-1.5 w-1.5 rounded-full bg-accent-400" />}
              </div>
            )}
          </NavLink>
        )}
      </nav>

      <div className="glass rounded-2xl p-3 mt-6">
        <div className="flex items-center gap-3">
          <Avatar name={user?.username} />
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-semibold text-white">{user?.username}</div>
            <div className="text-[11px] capitalize text-ink-400">{user?.role}</div>
          </div>
          <button
            onClick={logout}
            className="grid place-items-center h-9 w-9 rounded-xl text-ink-400 transition hover:bg-white/10 hover:text-white"
            title="Выйти"
            aria-label="Выйти"
          >
            <FiLogOut size={17} />
          </button>
        </div>
      </div>
    </aside>
  )
}
