import { motion } from 'motion/react'
import { FiPlay } from 'react-icons/fi'
import type { ReactNode } from 'react'
import { Poster, ProgressBar } from '../ui'

export interface PosterCardProps {
  title: string
  subtitle?: string | null
  poster?: string | null
  progress?: number
  onClick?: () => void
  overlay?: ReactNode
  children?: ReactNode
  badge?: ReactNode
}

export function PosterCard({
  title,
  subtitle,
  poster,
  progress,
  onClick,
  overlay,
  children,
  badge,
}: PosterCardProps) {
  const pct = typeof progress === 'number' ? progress : 0
  const showProgress = pct > 0 && pct < 100

  return (
    <motion.button
      type="button"
      onClick={onClick}
      whileTap={{ scale: 0.97 }}
      className="group text-left w-full focus-visible:outline-none"
    >
      <div className="glass glass-hover rounded-2xl overflow-hidden relative">
        <Poster poster={poster} title={title} className="w-full" />
        {badge && <div className="absolute top-2.5 left-2.5 z-10">{badge}</div>}
        {showProgress && (
          <div className="absolute bottom-0 inset-x-0 p-2.5 z-10 bg-gradient-to-t from-black/85 to-transparent">
            <ProgressBar value={pct} trackClassName="bg-white/25" />
          </div>
        )}
        <div className="absolute inset-0 flex items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity duration-300 bg-gradient-to-t from-black/60 via-black/20 to-transparent">
          <span className="grid place-items-center w-14 h-14 rounded-full glass-elevated text-accent-400 shadow-glow group-hover:scale-105 transition-transform">
            <FiPlay size={22} />
          </span>
        </div>
        {overlay}
      </div>
      <div className="mt-2.5 px-0.5">
        <div className="font-semibold text-sm text-ink-100 truncate leading-snug">{title}</div>
        {subtitle && <div className="text-xs text-ink-400 truncate mt-0.5">{subtitle}</div>}
        {children}
      </div>
    </motion.button>
  )
}

export function PosterGrid({ children, className = '' }: { children: ReactNode; className?: string }) {
  return (
    <div className={`grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-4 sm:gap-5 ${className}`}>
      {children}
    </div>
  )
}
