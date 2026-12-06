import { useState, type FormEvent } from 'react'
import { useNavigate } from 'react-router-dom'
import { FiLogOut, FiSearch, FiSettings, FiUser } from 'react-icons/fi'
import { useAuth } from '../../features/auth/AuthContext'
import { Avatar } from '../ui'
import { Dropdown } from '../ui/Dropdown'
import { NotificationsBell } from './NotificationsBell'

export function Topbar() {
  const { user, logout } = useAuth()
  const navigate = useNavigate()
  const [query, setQuery] = useState('')
  const isAdmin = user?.role === 'admin'

  const goSearch = (e: FormEvent) => {
    e.preventDefault()
    const q = query.trim()
    if (q) navigate(`/search?q=${encodeURIComponent(q)}`)
  }

  return (
    <header className="sticky top-0 z-30 flex h-[64px] shrink-0 items-center gap-3 border-b border-white/[.06] bg-black/25 px-4 backdrop-blur-xl safe-top sm:px-7">
      <form onSubmit={goSearch} className="group flex max-w-md flex-1 items-center gap-2 rounded-xl border border-white/[.08] bg-black/20 px-3.5 py-2.5 transition focus-within:border-white/[.18] focus-within:bg-black/30">
        <FiSearch className="text-ink-400 shrink-0" size={17} />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Поиск по медиатеке"
          className="w-full bg-transparent text-sm outline-none placeholder:text-ink-500"
          aria-label="Поиск"
        />
      </form>

      <div className="ml-auto flex items-center gap-1">
        <NotificationsBell />
        <Dropdown
          width="w-56"
          trigger={() => (
            <button className="flex items-center gap-2.5 rounded-xl px-2 py-1.5 transition hover:bg-white/[.06]">
              <Avatar name={user?.username} />
              <div className="hidden text-left sm:block">
                <div className="text-sm font-semibold text-white leading-tight">{user?.username}</div>
                <div className="text-[10px] uppercase tracking-wider text-ink-500">{user?.role}</div>
              </div>
            </button>
          )}
        >
          {(close) => (
            <>
              <div className="px-3 py-2 border-b border-white/[.06] mb-1">
                <div className="text-sm font-semibold text-white">{user?.username}</div>
                <div className="text-xs text-ink-400">{user?.email || 'Нет email'}</div>
              </div>
              <button
                onClick={() => {
                  close()
                  navigate('/settings')
                }}
                className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2.5 text-sm text-ink-200 hover:bg-white/[.06] hover:text-white transition-colors"
              >
                <FiUser size={16} /> Мой профиль
              </button>
              {isAdmin && (
                <button
                  onClick={() => {
                    close()
                    navigate('/settings')
                  }}
                  className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2.5 text-sm text-ink-200 hover:bg-white/[.06] hover:text-white transition-colors"
                >
                  <FiSettings size={16} /> Настройки
                </button>
              )}
              <button
                onClick={() => {
                  close()
                  void logout()
                }}
                className="w-full flex items-center gap-2.5 rounded-xl px-3 py-2.5 text-sm text-accent-300 hover:bg-accent-500/10 transition-colors"
              >
                <FiLogOut size={16} /> Выйти
              </button>
            </>
          )}
        </Dropdown>
      </div>
    </header>
  )
}
