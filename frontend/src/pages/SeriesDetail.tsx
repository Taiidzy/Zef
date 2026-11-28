import { useEffect, useMemo, useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { motion, AnimatePresence } from 'motion/react'
import { FiClock, FiEdit, FiPlay, FiSettings, FiTrash2 } from 'react-icons/fi'
import { useApi } from '../hooks/useApi'
import { api } from '../services/api'
import { useAuth } from '../features/auth/AuthContext'
import type { EpisodeL, SeriesDetail, WatchProgress } from '../types'
import { Button, Chip, ConfirmDialog, EmptyState, Poster, ProgressBar, Skeleton } from '../components/ui'
import EditMediaModal from '../components/content/EditMediaModal'
import ConvertModal from '../components/media/ConvertModal'
import { resumeThreshold } from '../services/format'

function fmtDuration(sec: number | null | undefined) {
  if (!sec) return ''
  const m = Math.max(1, Math.round(sec / 60))
  return `${m} мин`
}

export default function SeriesDetailPage() {
  const { id = '' } = useParams()
  const navigate = useNavigate()
  const { user } = useAuth()
  const series = useApi<SeriesDetail>(() => api.get(`/serials/${id}`), [id])

  const [seasonIdx, setSeasonIdx] = useState(0)
  const [editOpen, setEditOpen] = useState(false)
  const [convertOpen, setConvertOpen] = useState(false)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const [progressMap, setProgressMap] = useState<Record<string, WatchProgress | null>>({})

  const s = series.data
  const seasons = useMemo(() => s?.seasons ?? [], [s])
  const activeSeason = seasons[Math.min(seasonIdx, Math.max(seasons.length - 1, 0))] || seasons[0]
  const episodes = activeSeason?.episodes || []

  // Fetch per-episode progress for the active season.
  useEffect(() => {
    let alive = true
    if (!episodes.length) return
    const prev = Object.fromEntries(episodes.map((e) => [e.id, null]))
    setProgressMap(prev)
    Promise.allSettled(
      episodes.map((e) => api.get<WatchProgress | null>(`/watch/progress/episode/${e.id}`)),
    ).then((res) => {
      if (!alive) return
      const next: Record<string, WatchProgress | null> = { ...prev }
      res.forEach((r, i) => {
        if (r.status === 'fulfilled') next[episodes[i].id] = r.value
      })
      setProgressMap(next)
    })
    return () => {
      alive = false
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeSeason?.id])

  const percentFor = (ep: EpisodeL) => {
    const p = progressMap[ep.id]
    if (!p || p.completed || !p.duration_seconds) return 0
    return (p.position_seconds / p.duration_seconds) * 100
  }

  // Find most recent partially-watched episode across the series.
  const continueEpisode = useMemo(() => {
    let best: { ep: EpisodeL; last?: string } | null = null
    for (const season of seasons) {
      for (const ep of season.episodes) {
        const p = progressMap[ep.id]
        if (p && !p.completed && p.position_seconds > resumeThreshold(p.duration_seconds)) {
          if (!best || (p.last_watched_at || '') > (best.last || '')) {
            best = { ep, last: p.last_watched_at }
          }
        }
      }
    }
    return best?.ep ?? null
  }, [seasons, progressMap])

  if (series.loading) {
    return (
      <div className="max-w-6xl mx-auto px-4 py-8">
        <Skeleton className="aspect-[21/9] w-full rounded-3xl" />
        <div className="mt-8 flex gap-8">
          <Skeleton className="w-48 aspect-[2/3] rounded-2xl" />
          <div className="flex-1 space-y-3">
            <Skeleton className="h-10 w-72" />
            <Skeleton className="h-4 w-48" />
            <Skeleton className="h-20 w-full" />
          </div>
        </div>
      </div>
    )
  }

  if (!s) {
    return (
      <div className="max-w-6xl mx-auto px-4 py-16 text-center text-ink-400">
        Сериал не найден
      </div>
    )
  }

  const handleDelete = async () => {
    setDeleting(true)
    try {
      await api.del(`/serials/${s.id}`)
      navigate('/serials')
    } catch {
      /* ignore */
    } finally {
      setDeleting(false)
      setConfirmDelete(false)
    }
  }

  return (
    <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }} className="pb-24">
      {/* Backdrop */}
      <div className="relative">
        <div className="absolute inset-0">
          {s.backdrop_url ? (
            <img src={s.backdrop_url} alt="" className="w-full h-full object-cover object-top" />
          ) : s.poster_url ? (
            // No separate backdrop: fall back to the stretched poster.
            <img src={s.poster_url} alt="" className="w-full h-full object-cover object-top" />
          ) : (
            <div className="w-full h-full bg-gradient-to-br from-ink-700 via-ink-850 to-burgundy-900/70" />
          )}
          <div className="absolute inset-0 bg-gradient-to-b from-black/70 via-black/40 to-ink-900" />
        </div>

        <div className="relative max-w-7xl mx-auto px-4 sm:px-6 lg:px-8 pt-10 pb-8">
          <div className="flex flex-col sm:flex-row gap-8">
            <div className="mx-auto sm:mx-0 w-52 sm:w-56 shrink-0">
              <Poster poster={s.poster_url} title={s.title} className="rounded-2xl shadow-card w-full" />
            </div>

            <div className="flex-1 min-w-0 self-center">
              <div className="flex items-center gap-2 mb-3 flex-wrap">
                {s.year && <Chip tone="accent">{s.year}</Chip>}
                <Chip tone="neutral">
                  {seasons.length} сезон{seasons.length !== 1 ? 'а' : ''}
                </Chip>
              </div>
              <h1 className="text-4xl sm:text-5xl font-black text-white tracking-tight leading-tight">{s.title}</h1>
              {s.description && (
                <p className="mt-4 text-ink-300 leading-relaxed text-[15px] max-w-2xl">{s.description}</p>
              )}

              <div className="flex items-center gap-3 mt-7 flex-wrap">
                {continueEpisode ? (
                  <Button variant="primary" size="lg" onClick={() => navigate(`/watch/episode/${continueEpisode.id}`)}>
                    <FiPlay size={19} /> Продолжить просмотр
                  </Button>
                ) : (
                  <Button
                    variant="primary"
                    size="lg"
                    onClick={() => {
                      const first = seasons[0]?.episodes[0]
                      if (first) navigate(`/watch/episode/${first.id}`)
                    }}
                  >
                    <FiPlay size={19} /> Смотреть
                  </Button>
                )}
                <Button variant="outline" size="lg" onClick={() => setConvertOpen(true)}>
                  <FiSettings size={18} /> Конвертировать
                </Button>
              </div>

              {user?.role === 'admin' && (
                <div className="flex items-center gap-2 mt-6">
                  <Button variant="ghost" onClick={() => setEditOpen(true)}>
                    <FiEdit size={16} /> Редактировать
                  </Button>
                  <Button variant="danger" onClick={() => setConfirmDelete(true)}>
                    <FiTrash2 size={16} /> Удалить
                  </Button>
                </div>
              )}
            </div>
          </div>
        </div>
      </div>

      <div className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
        {/* Season tabs */}
        {seasons.length > 1 && (
          <div className="flex gap-2 mt-8 flex-wrap">
            {seasons.map((season, i) => (
              <button
                key={season.id}
                onClick={() => setSeasonIdx(i)}
                className={[
                  'px-4 py-2 rounded-lg text-sm font-medium transition-all border',
                  i === seasonIdx
                    ? 'glass-strong text-white border-accent-500/40'
                    : 'text-ink-300 border-white/5 hover:bg-white/5',
                ].join(' ')}
              >
                Сезон {season.number}
              </button>
            ))}
          </div>
        )}

        {/* Episodes */}
        <div className="mt-6">
          <AnimatePresence mode="wait">
            <motion.div
              key={activeSeason?.id || 'none'}
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0 }}
              className="flex flex-col gap-2.5"
            >
              {episodes.length ? (
                episodes.map((ep) => {
                  const pct = percentFor(ep)
                  return (
                    <motion.button
                      key={ep.id}
                      whileTap={{ scale: 0.99 }}
                      onClick={() => navigate(`/watch/episode/${ep.id}`)}
                      className="glass rounded-xl px-4 py-3.5 flex items-center gap-4 text-left glass-hover"
                    >
                      <div className="w-10 h-10 rounded-lg bg-gradient-to-br from-ink-600 to-ink-800 grid place-items-center text-accent-400 shrink-0">
                        <FiPlay size={16} />
                      </div>
                      <div className="flex-1 min-w-0">
                        <div className="font-medium text-white truncate">
                          Эпизод {ep.number}
                          {ep.title ? <span className="text-ink-300 font-normal"> · {ep.title}</span> : null}
                        </div>
                        {pct > 0 && (
                          <div className="mt-1.5 max-w-xs">
                            <ProgressBar value={pct} />
                          </div>
                        )}
                      </div>
                      {ep.duration_seconds ? (
                        <span className="flex items-center gap-1.5 text-xs text-ink-400 shrink-0">
                          <FiClock size={13} />
                          {fmtDuration(ep.duration_seconds)}
                        </span>
                      ) : null}
                    </motion.button>
                  )
                })
              ) : (
                <EmptyState title="В этом сезоне нет эпизодов" />
              )}
            </motion.div>
          </AnimatePresence>
        </div>
      </div>

      <EditMediaModal
        open={editOpen}
        mediaType="series"
        id={s.id}
        initial={{ title: s.title, description: s.description || '', year: s.year, posterUrl: s.poster_url, backdropUrl: s.backdrop_url }}
        onClose={() => setEditOpen(false)}
        onSaved={() => series.reload()}
      />

      <ConvertModal
        open={convertOpen}
        mediaType="series"
        mediaId={s.id}
        onClose={() => setConvertOpen(false)}
      />

      <ConfirmDialog
        open={confirmDelete}
        title="Удалить сериал"
        message={`Удалить «${s.title}» и все его сезоны?`}
        loading={deleting}
        onConfirm={handleDelete}
        onClose={() => setConfirmDelete(false)}
      />
    </motion.div>
  )
}
