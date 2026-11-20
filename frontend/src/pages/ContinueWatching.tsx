import { useNavigate } from 'react-router-dom'
import { motion } from 'motion/react'
import { FiClock } from 'react-icons/fi'
import { api } from '../services/api'
import { useApi } from '../hooks/useApi'
import type { ContinueItem } from '../types'
import { Button, EmptyState, Skeleton } from '../components/ui'
import { PosterCard } from '../components/media/PosterCard'

export default function ContinueWatching() {
  const navigate = useNavigate()
  const { data, loading } = useApi<ContinueItem[]>(() => api.get('/watch/continue'), [])

  return (
    <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }} className="max-w-[1500px] mx-auto px-4 sm:px-6 lg:px-8 py-6 pb-24">
      <div className="mb-6">
        <h1 className="text-3xl font-black text-white tracking-tight">Продолжить просмотр</h1>
        <p className="text-sm text-ink-400 mt-1">Там, где вы остановились</p>
      </div>

      {loading ? (
        <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
          {Array.from({ length: 8 }).map((_, i) => (
            <Skeleton key={i} className="aspect-[2/3] w-full rounded-2xl" />
          ))}
        </div>
      ) : !data?.length ? (
        <EmptyState
          title="Пока ничего не начато"
          hint="Начните смотреть фильм или сериал — он появится здесь, чтобы вы могли продолжить."
          icon={<FiClock size={28} />}
          action={
            <Button variant="primary" onClick={() => navigate('/films')}>
              Перейти к каталогу
            </Button>
          }
        />
      ) : (
        <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
          {data.map((c) => (
            <PosterCard
              key={`${c.media_type}-${c.media_id}`}
              title={c.title}
              subtitle={c.subtitle}
              poster={c.poster_url}
              progress={(c.position_seconds / (c.duration_seconds || 1)) * 100}
              onClick={() => navigate(`/watch/${c.media_type}/${c.media_id}`)}
            />
          ))}
        </div>
      )}
    </motion.div>
  )
}
