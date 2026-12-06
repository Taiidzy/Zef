import { useNavigate } from 'react-router-dom'
import { FiBell, FiCheck } from 'react-icons/fi'
import {
  fmtWhen,
  kindIcon,
  notificationTarget,
  useNotifications,
} from '../../features/notifications/NotificationsContext'
import { Dropdown } from '../ui/Dropdown'

/**
 * Bell with an unread badge: a dropdown holds the history (newest first,
 * click marks read and navigates), "mark all read" clears the counter.
 * Live updates and toasts come from the provider in the root layout.
 */
export function NotificationsBell() {
  const { items, unread, markRead, markAll } = useNotifications()
  const navigate = useNavigate()

  const activate = (id: number, target: string | null, close: () => void) => {
    close()
    const item = items.find((n) => n.id === id)
    if (item && !item.read) void markRead(id)
    if (target) navigate(target)
  }

  return (
    <Dropdown
      width="w-[380px] max-w-[calc(100vw-2rem)]"
      trigger={() => (
        <button
          className="relative grid h-10 w-10 place-items-center rounded-xl text-ink-300 transition hover:bg-white/[.06] hover:text-white"
          aria-label={unread > 0 ? `Уведомления (${unread})` : 'Уведомления'}
        >
          <FiBell size={19} />
          {unread > 0 && (
            <span className="absolute -top-0.5 -right-0.5 min-w-[18px] h-[18px] px-1 rounded-full bg-accent-500 text-white text-[10px] font-bold grid place-items-center leading-none">
              {unread > 99 ? '99+' : unread}
            </span>
          )}
        </button>
      )}
    >
      {(close) => (
        <div className="flex max-h-[70vh] flex-col">
          <div className="flex items-center justify-between gap-2 px-3 py-2 border-b border-white/[.06]">
            <span className="text-sm font-semibold text-white">Уведомления</span>
            {unread > 0 && (
              <button
                onClick={() => void markAll()}
                className="flex items-center gap-1 text-xs text-accent-300 hover:text-accent-200 transition-colors"
              >
                <FiCheck size={13} /> Прочитать все
              </button>
            )}
          </div>

          <div className="overflow-y-auto overscroll-contain py-1">
            {items.length === 0 && (
              <div className="px-4 py-8 text-center text-sm text-ink-500">
                Пока нет уведомлений
              </div>
            )}
            {items.map((n) => (
              <button
                key={n.id}
                onClick={() => activate(n.id, notificationTarget(n), close)}
                className={`w-full flex items-start gap-3 rounded-xl px-3 py-2.5 text-left transition-colors ${
                  n.read ? 'hover:bg-white/[.05]' : 'bg-accent-500/[.07] hover:bg-accent-500/[.12]'
                }`}
              >
                <span
                  className={`mt-0.5 shrink-0 ${
                    n.kind === 'import_failed' ? 'text-accent-400' : 'text-emerald-300'
                  }`}
                >
                  {kindIcon(n.kind)}
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex items-center gap-2">
                    <span className={`text-sm truncate ${n.read ? 'text-ink-200' : 'text-white font-semibold'}`}>
                      {n.title}
                    </span>
                    {!n.read && <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-accent-400" />}
                  </span>
                  {n.body && <span className="block text-xs text-ink-400 mt-0.5 line-clamp-2">{n.body}</span>}
                  <span className="block text-[10px] text-ink-500 mt-1">{fmtWhen(n.created_at)}</span>
                </span>
              </button>
            ))}
          </div>
        </div>
      )}
    </Dropdown>
  )
}
