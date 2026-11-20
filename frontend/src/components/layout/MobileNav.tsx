import { NavLink } from 'react-router-dom'
import {
  FiDownload,
  FiFilm,
  FiHome,
  FiSettings,
  FiTv,
} from 'react-icons/fi'

const ITEMS = [
  { to: '/', label: 'Главная', icon: FiHome, end: true },
  { to: '/films', label: 'Фильмы', icon: FiFilm },
  { to: '/serials', label: 'Сериалы', icon: FiTv },
  { to: '/downloads', label: 'Загрузки', icon: FiDownload },
  { to: '/settings', label: 'Настройки', icon: FiSettings },
]

export default function MobileNav() {
  return (
    <nav className="lg:hidden shrink-0 border-t border-white/[.06] bg-black/40 backdrop-blur-2xl safe-bottom">
      <div className="flex items-stretch px-1">
        {ITEMS.map((item) => (
          <NavLink key={item.to} to={item.to} end={item.end} className="flex-1">
            {({ isActive }) => (
              <div className="flex flex-col items-center gap-1 py-2.5 pt-2.5">
                <item.icon
                  size={21}
                  className={`transition-colors ${isActive ? 'text-accent-300' : 'text-ink-400'}`}
                />
                <span className={`text-[10px] font-medium leading-none transition-colors ${isActive ? 'text-white' : 'text-ink-400'}`}>
                  {item.label}
                </span>
              </div>
            )}
          </NavLink>
        ))}
      </div>
    </nav>
  )
}
