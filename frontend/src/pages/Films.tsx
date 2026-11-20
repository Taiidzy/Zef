import { useMemo, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { motion } from 'motion/react'
import { FiGrid, FiList, FiPlay, FiSearch } from 'react-icons/fi'
import { api } from '../services/api'
import { useApi } from '../hooks/useApi'
import type { Film } from '../types'
import { Button, Chip, EmptyState, Poster, Skeleton } from '../components/ui'
import { PosterCard } from '../components/media/PosterCard'

function fmtDuration(sec: number | null | undefined) {
  if (!sec) return ''
  const h = Math.floor(sec / 3600)
  const m = Math.floor((sec % 3600) / 60)
  return h > 0 ? `${h} ч ${m} мин` : `${m} мин`
}

type SortKey = 'recent' | 'title' | 'year'

export default function Films() {
  const navigate = useNavigate()
  const { data, loading } = useApi<Film[]>(() => api.get('/films'), [])
  const [query, setQuery] = useState('')
  const [sort, setSort] = useState<SortKey>('recent')
  const [yearFilter, setYearFilter] = useState<number | ''>('')
  const [view, setView] = useState<'grid' | 'list'>('grid')

  const years = useMemo(() => {
    const set = new Set<number>()
    ;(data ?? []).forEach((f) => f.year && set.add(f.year))
    return Array.from(set).sort((a, b) => b - a)
  }, [data])

  const list = useMemo(() => {
    let arr = data ?? []
    const q = query.trim().toLowerCase()
    if (q) {
      arr = arr.filter(
        (f) =>
          f.title.toLowerCase().includes(q) ||
          String(f.year ?? '').includes(q) ||
          (f.description ?? '').toLowerCase().includes(q),
      )
    }
    if (yearFilter !== '') arr = arr.filter((f) => f.year === yearFilter)
    switch (sort) {
      case 'title':
        arr = [...arr].sort((a, b) => a.title.localeCompare(b.title))
        break
      case 'year':
        arr = [...arr].sort((a, b) => (b.year ?? 0) - (a.year ?? 0))
        break
      default:
        arr = [...arr].sort((a, b) => b.added_at.localeCompare(a.added_at))
    }
    return arr
  }, [data, query, sort, yearFilter])

  return (
    <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }} className="max-w-[1500px] mx-auto px-4 sm:px-6 lg:px-8 py-6 pb-24">
      <div className="flex flex-wrap items-end justify-between gap-4 mb-6">
        <div>
          <h1 className="text-3xl font-black text-white tracking-tight">Фильмы</h1>
          <p className="text-sm text-ink-400 mt-1">{list.length} в медиатеке</p>
        </div>
        <div className="flex flex-wrap items-center gap-3">
          <div className="flex items-center gap-2 rounded-xl border border-white/[.08] bg-black/20 px-3.5 py-2.5 focus-within:border-white/[.18]">
            <FiSearch className="text-ink-400 shrink-0" size={16} />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Поиск…"
              className="w-36 sm:w-48 bg-transparent text-sm outline-none placeholder:text-ink-500"
            />
          </div>
          <select value={sort} onChange={(e) => setSort(e.target.value as SortKey)} className="field !w-auto h-11 !py-0 text-sm">
            <option value="recent">Сначала новые</option>
            <option value="title">По алфавиту</option>
            <option value="year">По году</option>
          </select>
          <select value={yearFilter} onChange={(e) => setYearFilter(e.target.value ? Number(e.target.value) : '')} className="field !w-auto h-11 !py-0 text-sm">
            <option value="">Все годы</option>
            {years.map((y) => <option key={y} value={y}>{y}</option>)}
          </select>
          <div className="flex rounded-xl border border-white/[.08] overflow-hidden">
            <button
              onClick={() => setView('grid')}
              className={`grid place-items-center h-11 w-11 transition-colors ${view === 'grid' ? 'bg-accent-500/20 text-accent-300' : 'text-ink-400 hover:text-white'}`}
              aria-label="Сетка"
            >
              <FiGrid size={17} />
            </button>
            <button
              onClick={() => setView('list')}
              className={`grid place-items-center h-11 w-11 transition-colors border-l border-white/[.06] ${view === 'list' ? 'bg-accent-500/20 text-accent-300' : 'text-ink-400 hover:text-white'}`}
              aria-label="Список"
            >
              <FiList size={17} />
            </button>
          </div>
        </div>
      </div>

      {loading ? (
        <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
          {Array.from({ length: 12 }).map((_, i) => (
            <Skeleton key={i} className="aspect-[2/3] w-full rounded-2xl" />
          ))}
        </div>
      ) : list.length === 0 ? (
        <EmptyState
          title={query ? 'Ничего не найдено' : 'Пока нет фильмов'}
          hint={query ? 'Попробуйте изменить запрос' : 'Добавьте фильм через страницу загрузок'}
        />
      ) : view === 'grid' ? (
        <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
          {list.map((f) => (
            <PosterCard
              key={f.id}
              title={f.title}
              subtitle={f.year ? String(f.year) : undefined}
              poster={f.poster_url}
              onClick={() => navigate(`/films/${f.id}`)}
            />
          ))}
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          {list.map((f) => (
            <motion.button
              key={f.id}
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              onClick={() => navigate(`/films/${f.id}`)}
              className="glass rounded-2xl p-3 sm:p-4 flex items-center gap-4 text-left glass-hover"
            >
              <Poster poster={f.poster_url} title={f.title} className="w-16 sm:w-20 rounded-xl shrink-0" />
              <div className="flex-1 min-w-0">
                <div className="font-semibold text-white truncate">{f.title}</div>
                <div className="flex items-center gap-2 mt-1.5 flex-wrap">
                  {f.year && <Chip tone="neutral">{f.year}</Chip>}
                  {f.duration_seconds && (
                    <span className="text-xs text-ink-400">{fmtDuration(f.duration_seconds)}</span>
                  )}
                  {f.container_format && (
                    <span className="text-[11px] text-ink-500 uppercase">{f.container_format}</span>
                  )}
                </div>
              </div>
              <div className="flex items-center gap-2 shrink-0">
                <Button variant="ghost" size="icon" onClick={(e) => { e.stopPropagation(); navigate(`/watch/film/${f.id}`) }}>
                  <FiPlay size={17} />
                </Button>
              </div>
            </motion.button>
          ))}
        </div>
      )}
    </motion.div>
  )
}
