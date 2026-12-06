import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import { AnimatePresence, motion } from 'motion/react'
import { FiCheckCircle, FiFilm, FiPlayCircle, FiX, FiXCircle } from 'react-icons/fi'
import { createPortal } from 'react-dom'
import { api } from '../../services/api'
import { useAuth } from '../auth/AuthContext'
import type { Notification, NotificationPage } from '../../types'

/** SQLite's `datetime('now')` is UTC without a zone marker. */
function parseWhen(sql: string): Date | null {
  if (!sql) return null
  const d = new Date(sql.replace(' ', 'T') + 'Z')
  return Number.isNaN(d.getTime()) ? null : d
}

export function fmtWhen(sql: string): string {
  const d = parseWhen(sql)
  if (!d) return ''
  const diff = (Date.now() - d.getTime()) / 1000
  if (diff < 60) return 'только что'
  if (diff < 3600) return `${Math.floor(diff / 60)} мин назад`
  if (diff < 86400) return `${Math.floor(diff / 3600)} ч назад`
  return d.toLocaleDateString('ru-RU', { day: 'numeric', month: 'short' })
}

/** Icon per event kind (used by both the panel and the toast). */
export function kindIcon(kind: Notification['kind']) {
  switch (kind) {
    case 'import_started':
      return <FiPlayCircle size={16} />
    case 'import_failed':
      return <FiXCircle size={16} />
    case 'episode_added':
      return <FiFilm size={16} />
    default:
      return <FiCheckCircle size={16} />
  }
}

/** Where a click on the notification should navigate. */
export function notificationTarget(n: Notification): string | null {
  if (n.ref_type === 'import_job') return '/tasks'
  if (n.ref_type === 'film' && n.ref_id) return `/films/${n.ref_id}`
  if (n.ref_type === 'series' && n.ref_id) return `/serials/${n.ref_id}`
  return null
}

interface NotificationsValue {
  items: Notification[]
  unread: number
  refresh: () => Promise<void>
  markRead: (id: number) => Promise<void>
  markAll: () => Promise<void>
}

const NotificationsContext = createContext<NotificationsValue | undefined>(undefined)

const TOAST_MS = 6000
/** Newest ids first; older ones fall out of the page on the server. */
const PAGE_SIZE = 50

interface Toast {
  key: number
  n: Notification
}

export function NotificationsProvider({ children }: { children: ReactNode }) {
  const { user } = useAuth()
  const [items, setItems] = useState<Notification[]>([])
  const [unread, setUnread] = useState(0)
  const [toasts, setToasts] = useState<Toast[]>([])
  const toastSeq = useRef(0)
  const timers = useRef<number[]>([])

  const refresh = useCallback(async () => {
    if (!user) return
    try {
      const page = await api.get<NotificationPage>('/notifications')
      setItems(page.items)
      setUnread(page.unread)
    } catch {
      // A transient outage keeps the last known state; the SSE stream
      // reconnects on its own and will resync.
    }
  }, [user])

  const dismissToast = useCallback((key: number) => {
    setToasts((prev) => prev.filter((t) => t.key !== key))
  }, [])

  useEffect(() => {
    if (!user) {
      setItems([])
      setUnread(0)
      setToasts([])
      return
    }
    void refresh()

    const es = new EventSource('/api/notifications/events')
    es.addEventListener('notification', (ev) => {
      let n: Notification
      try {
        const data = JSON.parse((ev as MessageEvent<string>).data)
        // The stream is shared by every session; ignore other users' rows.
        if (data.user_id !== user.id) return
        n = {
          id: data.id,
          kind: data.kind,
          title: data.title,
          body: data.body ?? null,
          ref_type: data.ref_type ?? null,
          ref_id: data.ref_id ?? null,
          read: false,
          created_at: data.created_at,
        }
      } catch {
        return
      }
      setItems((prev) => (prev.some((p) => p.id === n.id) ? prev : [n, ...prev].slice(0, PAGE_SIZE)))
      setUnread((u) => u + 1)

      const key = ++toastSeq.current
      setToasts((prev) => [...prev, { key, n }])
      const timer = window.setTimeout(() => dismissToast(key), TOAST_MS)
      timers.current.push(timer)
    })
    // A lagged/closed buffer means the client may have missed rows: refetch.
    es.addEventListener('resync', () => void refresh())
    return () => {
      es.close()
      timers.current.forEach((t) => window.clearTimeout(t))
      timers.current = []
    }
  }, [user, refresh, dismissToast])

  const markRead = useCallback(
    async (id: number) => {
      setItems((prev) => prev.map((n) => (n.id === id ? { ...n, read: true } : n)))
      setUnread((u) => Math.max(0, u - 1))
      try {
        await api.post(`/notifications/${id}/read`)
      } catch {
        void refresh()
      }
    },
    [refresh],
  )

  const markAll = useCallback(async () => {
    setItems((prev) => prev.map((n) => ({ ...n, read: true })))
    setUnread(0)
    try {
      await api.post('/notifications/read-all')
    } catch {
      void refresh()
    }
  }, [refresh])

  return (
    <NotificationsContext.Provider value={{ items, unread, refresh, markRead, markAll }}>
      {children}
      <NotificationToasts toasts={toasts} onDismiss={dismissToast} />
    </NotificationsContext.Provider>
  )
}

export function useNotifications(): NotificationsValue {
  const ctx = useContext(NotificationsContext)
  if (!ctx) throw new Error('useNotifications must be used inside NotificationsProvider')
  return ctx
}

/** Transient toast stack: bottom-right, auto-dismissing, click to close. */
function NotificationToasts({ toasts, onDismiss }: { toasts: Toast[]; onDismiss: (key: number) => void }) {
  if (toasts.length === 0) return null
  return createPortal(
    <div className="fixed bottom-4 right-4 z-[60] flex flex-col gap-2 w-[340px] max-w-[calc(100vw-2rem)]">
      <AnimatePresence>
        {toasts.map(({ key, n }) => (
          <motion.div
            key={key}
            layout
            initial={{ opacity: 0, x: 40, scale: 0.96 }}
            animate={{ opacity: 1, x: 0, scale: 1 }}
            exit={{ opacity: 0, x: 40, scale: 0.96 }}
            transition={{ type: 'spring', stiffness: 380, damping: 30 }}
            onClick={() => onDismiss(key)}
            role="status"
            className="glass-elevated rounded-xl shadow-card px-4 py-3 flex items-start gap-3 cursor-pointer"
          >
            <span
              className={`mt-0.5 shrink-0 ${
                n.kind === 'import_failed' ? 'text-accent-400' : 'text-emerald-300'
              }`}
            >
              {kindIcon(n.kind)}
            </span>
            <div className="min-w-0 flex-1">
              <div className="text-sm font-semibold text-white truncate">{n.title}</div>
              {n.body && <div className="text-xs text-ink-300 mt-0.5 line-clamp-2">{n.body}</div>}
            </div>
            <button
              onClick={(e) => {
                e.stopPropagation()
                onDismiss(key)
              }}
              aria-label="Скрыть"
              className="shrink-0 text-ink-500 hover:text-white transition-colors"
            >
              <FiX size={14} />
            </button>
          </motion.div>
        ))}
      </AnimatePresence>
    </div>,
    document.body,
  )
}
