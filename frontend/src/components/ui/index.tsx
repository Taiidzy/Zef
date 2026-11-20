import { AnimatePresence, motion } from 'motion/react'
import { useEffect, type ButtonHTMLAttributes, type ReactNode } from 'react'
import { FiFilm, FiX } from 'react-icons/fi'
import { createPortal } from 'react-dom'

/* ------------------------------------------------------------------ */
/*  Spinner / loaders                                                  */
/* ------------------------------------------------------------------ */
export function Spinner({ size = 24, className = '' }: { size?: number; className?: string }) {
  return (
    <motion.div
      className={`rounded-full border-2 border-white/15 border-t-accent-500 ${className}`}
      style={{ width: size, height: size }}
      animate={{ rotate: 360 }}
      transition={{ repeat: Infinity, duration: 0.8, ease: 'linear' }}
    />
  )
}

export function CenterLoader() {
  return (
    <div className="min-h-screen flex items-center justify-center app-bg">
      <Spinner size={36} />
    </div>
  )
}

export function Skeleton({ className = '' }: { className?: string }) {
  return <div className={`skeleton rounded-xl ${className}`} />
}

/* ------------------------------------------------------------------ */
/*  Button                                                             */
/* ------------------------------------------------------------------ */
type Variant = 'primary' | 'ghost' | 'outline' | 'danger'
type Size = 'sm' | 'md' | 'lg' | 'icon'

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: Variant
  size?: Size
  loading?: boolean
}

export function Button({
  variant = 'ghost',
  size = 'md',
  loading = false,
  className = '',
  children,
  disabled,
  ...rest
}: ButtonProps) {
  const sizes: Record<Size, string> = {
    sm: 'h-8 px-3 text-[13px]',
    md: 'h-10 px-4 text-sm',
    lg: 'h-12 px-6 text-[15px]',
    icon: 'h-10 w-10 p-0',
  }
  return (
    <button
      className={`btn btn-${variant} ${sizes[size]} ${className}`}
      disabled={disabled || loading}
      {...rest}
    >
      {loading && <Spinner size={15} />}
      {children}
    </button>
  )
}

/* ------------------------------------------------------------------ */
/*  Progress bar                                                       */
/* ------------------------------------------------------------------ */
export function ProgressBar({ value, className = '', trackClassName = '' }: {
  value: number
  className?: string
  trackClassName?: string
}) {
  const clamped = Math.max(0, Math.min(100, value))
  return (
    <div className={`h-1 w-full rounded-full bg-white/15 overflow-hidden ${trackClassName}`}>
      <motion.div
        className={`h-full rounded-full bg-gradient-to-r from-accent-600 to-accent-400 ${className}`}
        initial={{ width: 0 }}
        animate={{ width: `${clamped}%` }}
        transition={{ duration: 0.4 }}
      />
    </div>
  )
}

/* ------------------------------------------------------------------ */
/*  Chip / badge                                                       */
/* ------------------------------------------------------------------ */
export function Chip({ children, tone = 'neutral' }: {
  children: ReactNode
  tone?: 'neutral' | 'accent' | 'success' | 'danger'
}) {
  const tones: Record<string, string> = {
    neutral: 'bg-white/5 text-ink-300',
    accent: 'bg-accent-500/15 text-accent-300',
    success: 'bg-emerald-500/15 text-emerald-300',
    danger: 'bg-accent-500/15 text-accent-400',
  }
  return (
    <span className={`inline-flex items-center gap-1 text-[11px] font-medium px-2 py-0.5 rounded-md ${tones[tone]}`}>
      {children}
    </span>
  )
}

/* ------------------------------------------------------------------ */
/*  Avatar                                                             */
/* ------------------------------------------------------------------ */
export function Avatar({ name, size = 'md', className = '' }: {
  name?: string
  size?: 'sm' | 'md' | 'lg'
  className?: string
}) {
  const s = size === 'lg' ? 'h-12 w-12 text-base' : size === 'sm' ? 'h-8 w-8 text-xs' : 'h-9 w-9 text-sm'
  return (
    <div className={`grid ${s} place-items-center rounded-full bg-gradient-to-br from-accent-600 to-burgundy-900 font-bold text-white shrink-0 ${className}`}>
      {name?.charAt(0)?.toUpperCase() || '?'}
    </div>
  )
}

/* ------------------------------------------------------------------ */
/*  Empty state                                                        */
/* ------------------------------------------------------------------ */
export function EmptyState({ title, hint, icon, action }: {
  title: string
  hint?: string
  icon?: ReactNode
  action?: ReactNode
}) {
  return (
    <motion.div
      initial={{ opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      className="glass rounded-2xl p-12 text-center flex flex-col items-center"
    >
      <div className="w-16 h-16 rounded-2xl glass-faint grid place-items-center text-ink-400 mb-4">
        {icon ?? <FiFilm size={28} />}
      </div>
      <div className="font-semibold text-ink-100 text-lg">{title}</div>
      {hint && <div className="text-sm text-ink-400 mt-1.5 max-w-sm leading-relaxed">{hint}</div>}
      {action && <div className="mt-5">{action}</div>}
    </motion.div>
  )
}

/* ------------------------------------------------------------------ */
/*  Modal (portal)                                                     */
/* ------------------------------------------------------------------ */
export function Modal({
  open,
  onClose,
  children,
  className = '',
  size = 'max-w-lg',
}: {
  open: boolean
  onClose: () => void
  children: ReactNode
  className?: string
  size?: string
}) {
  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose()
    }
    document.addEventListener('keydown', onKey)
    document.body.style.overflow = 'hidden'
    return () => {
      document.removeEventListener('keydown', onKey)
      document.body.style.overflow = ''
    }
  }, [open, onClose])

  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          className="fixed inset-0 z-50 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4"
          onClick={onClose}
        >
          <motion.div
            initial={{ scale: 0.96, y: 14 }}
            animate={{ scale: 1, y: 0 }}
            exit={{ scale: 0.96, y: 14 }}
            transition={{ type: 'spring', stiffness: 320, damping: 28 }}
            onClick={(e) => e.stopPropagation()}
            className={`w-full ${size} glass-elevated rounded-2xl shadow-card max-h-[90vh] flex flex-col ${className}`}
          >
            {children}
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  )
}

export function ModalHeader({ title, subtitle, onClose }: {
  title: string
  subtitle?: string
  onClose: () => void
}) {
  return (
    <div className="flex items-start justify-between gap-4 p-5 border-b border-white/[.06]">
      <div>
        <h2 className="text-lg font-bold text-white tracking-tight">{title}</h2>
        {subtitle && <p className="text-xs text-ink-400 mt-0.5">{subtitle}</p>}
      </div>
      <button
        onClick={onClose}
        className="shrink-0 grid place-items-center w-9 h-9 rounded-xl text-ink-400 hover:text-white hover:bg-white/10 transition-colors"
        aria-label="Закрыть"
      >
        <FiX size={19} />
      </button>
    </div>
  )
}

export function ModalFooter({ children }: { children: ReactNode }) {
  return (
    <div className="flex items-center justify-end gap-2 p-5 border-t border-white/[.06]">
      {children}
    </div>
  )
}

/* ------------------------------------------------------------------ */
/*  Confirm dialog                                                     */
/* ------------------------------------------------------------------ */
export function ConfirmDialog({
  open,
  title,
  message,
  confirmLabel = 'Удалить',
  danger = true,
  loading = false,
  onConfirm,
  onClose,
}: {
  open: boolean
  title: string
  message: ReactNode
  confirmLabel?: string
  danger?: boolean
  loading?: boolean
  onConfirm: () => void
  onClose: () => void
}) {
  return (
    <Modal open={open} onClose={onClose} size="max-w-sm">
      <div className="p-6">
        <div className={`w-12 h-12 rounded-2xl grid place-items-center mb-4 ${danger ? 'bg-accent-500/15 text-accent-400' : 'bg-white/5 text-ink-300'}`}>
          {danger ? <FiX size={22} /> : <FiFilm size={22} />}
        </div>
        <h3 className="text-lg font-bold text-white">{title}</h3>
        <p className="text-sm text-ink-400 mt-1.5 leading-relaxed">{message}</p>
        <div className="flex justify-end gap-2 mt-6">
          <Button variant="ghost" onClick={onClose}>Отмена</Button>
          <Button variant={danger ? 'danger' : 'primary'} loading={loading} onClick={onConfirm}>
            {confirmLabel}
          </Button>
        </div>
      </div>
    </Modal>
  )
}

/* ------------------------------------------------------------------ */
/*  Poster                                                             */
/* ------------------------------------------------------------------ */
const POSTER_BASE = '/api/media/poster/'

export function Poster({
  poster,
  className = '',
  ratio = 'aspect-[2/3]',
  title = '',
}: {
  poster?: string | null
  className?: string
  ratio?: string
  title?: string
}) {
  return (
    <div className={`relative overflow-hidden bg-ink-800 ${ratio} ${className}`}>
      {poster ? (
        <img
          src={poster.startsWith('http') || poster.startsWith('/') ? poster : POSTER_BASE + poster}
          alt={title}
          className="absolute inset-0 h-full w-full object-cover"
          loading="lazy"
        />
      ) : (
        <div className="absolute inset-0 flex items-center justify-center bg-gradient-to-br from-ink-700 via-ink-850 to-burgundy-900/80">
          <FiFilm className="text-white/30" size={34} />
        </div>
      )}
    </div>
  )
}

/* ------------------------------------------------------------------ */
/*  Toggle                                                             */
/* ------------------------------------------------------------------ */
export function Toggle({ checked, onChange, label }: {
  checked: boolean
  onChange: (v: boolean) => void
  label?: ReactNode
}) {
  return (
    <label className="flex items-center gap-3 cursor-pointer select-none">
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        onClick={() => onChange(!checked)}
        className={`relative h-6 w-11 rounded-full transition-colors ${checked ? 'bg-accent-500' : 'bg-white/12'}`}
      >
        <span className={`absolute top-0.5 h-5 w-5 rounded-full bg-white shadow transition-transform ${checked ? 'translate-x-[22px]' : 'translate-x-0.5'}`} />
      </button>
      {label && <span className="text-sm text-ink-200">{label}</span>}
    </label>
  )
}
