import { NavLink } from 'react-router-dom'
import {
  FiClock,
  FiDownload,
  FiFilm,
  FiHome,
  FiList,
  FiSettings,
  FiTv,
} from 'react-icons/fi'

// Mirrors the desktop sidebar groups so both navigations expose the same
// destinations: library first, then continue watching / downloads / tasks.
const ITEMS = [
  { to: '/', label: 'Главная', icon: FiHome, end: true },
  { to: '/films', label: 'Фильмы', icon: FiFilm },
  { to: '/serials', label: 'Сериалы', icon: FiTv },
  { to: '/continue', label: 'Далее', icon: FiClock },
  { to: '/downloads', label: 'Загрузки', icon: FiDownload },
  { to: '/tasks', label: 'Задачи', icon: FiList },
  { to: '/settings', label: 'Настройки', icon: FiSettings },
]

export default function MobileNav() {
  return (
    <nav className="lg:hidden shrink-0 border-t border-white/[.06] bg-black/40 backdrop-blur-2xl safe-bottom">
      {/* Seven destinations do not fit a phone width: the row scrolls
          horizontally (hidden scrollbar) instead of dropping entries. */}
      <div className="flex items-stretch px-1 overflow-x-auto no-scrollbar">
        {ITEMS.map((item) => (
          <NavLink
            key={item.to}
            to={item.to}
            end={item.end}
            className="flex-1 shrink-0 min-w-[52px]"
            aria-label={item.label === 'Далее' ? 'Продолжить просмотр' : item.label}
          >
            {({ isActive }) => (
              <div className="flex flex-col items-center gap-1 py-2.5 px-1">
                <item.icon
                  size={21}
                  className={`transition-colors ${isActive ? 'text-accent-300' : 'text-ink-400'}`}
                />
                <span
                  className={`text-[10px] font-medium leading-none whitespace-nowrap transition-colors ${
                    isActive ? 'text-white' : 'text-ink-400'
                  }`}
                  title={item.label}
                >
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
