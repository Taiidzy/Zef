import { useMemo } from 'react'
import { useNavigate, useSearchParams } from 'react-router-dom'
import { motion } from 'motion/react'
import { FiSearch } from 'react-icons/fi'
import { api } from '../services/api'
import { useApi } from '../hooks/useApi'
import type { Film, SeriesList } from '../types'
import { EmptyState, Skeleton } from '../components/ui'
import { PosterCard } from '../components/media/PosterCard'

export default function Search() {
  const [params] = useSearchParams()
  const navigate = useNavigate()
  const q = (params.get('q') || '').trim()
  const films = useApi<Film[]>(() => api.get('/films'), [])
  const serials = useApi<SeriesList[]>(() => api.get('/serials'), [])

  const results = useMemo(() => {
    const query = q.toLowerCase()
    if (!query) return { films: [], serials: [] }
    const f = (films.data ?? []).filter(
      (x) => x.title.toLowerCase().includes(query) || String(x.year ?? '').includes(query),
    )
    const s = (serials.data ?? []).filter(
      (x) => x.title.toLowerCase().includes(query) || String(x.year ?? '').includes(query),
    )
    return { films: f, serials: s }
  }, [q, films.data, serials.data])

  const loading = films.loading || serials.loading
  const total = results.films.length + results.serials.length

  return (
    <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }} className="max-w-[1500px] mx-auto px-4 sm:px-6 lg:px-8 py-6 pb-24">
      <div className="mb-6">
        <h1 className="text-3xl font-black text-white tracking-tight">
          {q ? <>Результаты по запросу «{q}»</> : 'Поиск'}
        </h1>
        <p className="text-sm text-ink-400 mt-1">
          {q ? `${total} совпадение(й)` : 'Введите запрос в поле поиска сверху'}
        </p>
      </div>

      {loading ? (
        <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
          {Array.from({ length: 8 }).map((_, i) => (
            <Skeleton key={i} className="aspect-[2/3] w-full rounded-2xl" />
          ))}
        </div>
      ) : !q ? (
        <EmptyState title="Поиск по медиатеке" hint="Ищите фильмы и сериалы по названию или году." icon={<FiSearch size={28} />} />
      ) : total === 0 ? (
        <EmptyState title="Ничего не найдено" hint="Попробуйте изменить запрос." icon={<FiSearch size={28} />} />
      ) : (
        <div className="flex flex-col gap-10">
          {results.films.length > 0 && (
            <div>
              <h2 className="text-lg font-bold text-white mb-4">Фильмы</h2>
              <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
                {results.films.map((f) => (
                  <PosterCard
                    key={f.id}
                    title={f.title}
                    subtitle={f.year ? String(f.year) : undefined}
                    poster={f.poster_url}
                    onClick={() => navigate(`/films/${f.id}`)}
                  />
                ))}
              </div>
            </div>
          )}
          {results.serials.length > 0 && (
            <div>
              <h2 className="text-lg font-bold text-white mb-4">Сериалы</h2>
              <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
                {results.serials.map((s) => (
                  <PosterCard
                    key={s.id}
                    title={s.title}
                    subtitle={s.year ? String(s.year) : undefined}
                    poster={s.poster_url}
                    onClick={() => navigate(`/serials/${s.id}`)}
                  />
                ))}
              </div>
            </div>
          )}
        </div>
      )}
    </motion.div>
  )
}
