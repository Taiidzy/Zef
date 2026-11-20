import { motion } from 'motion/react'
import { FiChevronLeft, FiChevronRight, FiPlay } from 'react-icons/fi'
import { Chip } from '../ui'

export interface HeroData {
  id: string
  title: string
  year?: number | null
  tagline?: string | null
  description?: string | null
  poster?: string | null
  mediaType: 'film' | 'series'
  onWatch: () => void
}

export function Hero({
  hero,
  onPrev,
  onNext,
  showNav = false,
}: {
  hero: HeroData
  onPrev?: () => void
  onNext?: () => void
  showNav?: boolean
}) {
  const { poster, title } = hero
  return (
    <div className="relative w-full aspect-[16/10] sm:aspect-[21/9] rounded-3xl overflow-hidden glass">
      {/* Backdrop */}
      <div className="absolute inset-0">
        {poster ? (
          <img
            src={poster}
            alt={title}
            className="w-full h-full object-cover object-top scale-105"
            loading="eager"
          />
        ) : (
          <div className="w-full h-full bg-gradient-to-br from-ink-700 via-ink-850 to-burgundy-900/70" />
        )}
        <div className="absolute inset-0 bg-gradient-to-r from-black/90 via-black/55 to-transparent" />
        <div className="absolute inset-0 bg-gradient-to-t from-black/85 via-transparent to-black/35" />
      </div>

      {/* Prev / Next */}
      {showNav && (
        <>
          <div className="absolute left-3 top-1/2 -translate-y-1/2 z-20">
            <button
              onClick={onPrev}
              className="grid place-items-center h-11 w-11 rounded-full glass-strong text-white hover:text-accent-300 transition-colors"
              aria-label="Предыдущий"
            >
              <FiChevronLeft size={22} />
            </button>
          </div>
          <div className="absolute right-3 top-1/2 -translate-y-1/2 z-20">
            <button
              onClick={onNext}
              className="grid place-items-center h-11 w-11 rounded-full glass-strong text-white hover:text-accent-300 transition-colors"
              aria-label="Следующий"
            >
              <FiChevronRight size={22} />
            </button>
          </div>
        </>
      )}

      {/* Content */}
      <div className="absolute inset-0 flex flex-col justify-end p-6 sm:p-10 max-w-3xl">
        <motion.div
          key={hero.id}
          initial={{ opacity: 0, y: 20 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.5 }}
        >
          <div className="flex items-center gap-2.5 mb-3 flex-wrap">
            <Chip tone="accent">Из библиотеки</Chip>
            {hero.year && <span className="text-xs text-ink-300">{hero.year}</span>}
            {hero.tagline && (
              <span className="text-xs text-ink-400 hidden sm:inline">{hero.tagline}</span>
            )}
          </div>
          <h1 className="text-3xl sm:text-5xl font-black text-white tracking-tight leading-tight">
            {hero.title}
          </h1>
          {hero.description && (
            <p className="mt-3 text-sm sm:text-base text-ink-300 line-clamp-3 max-w-xl leading-relaxed">
              {hero.description}
            </p>
          )}
          <div className="mt-6 flex flex-wrap items-center gap-3">
            <button onClick={hero.onWatch} className="btn btn-primary px-6 h-12 text-base">
              <FiPlay size={19} />
              Смотреть
            </button>
          </div>
        </motion.div>
      </div>
    </div>
  )
}

export function HeroFallback() {
  return (
    <div className="relative w-full aspect-[16/9] sm:aspect-[21/9] rounded-3xl overflow-hidden glass">
      <div className="absolute inset-0 bg-gradient-to-br from-ink-700 via-ink-850 to-burgundy-900/70" />
    </div>
  )
}
