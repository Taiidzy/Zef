import { useEffect, useMemo, useRef, useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { motion, AnimatePresence } from 'motion/react'
import {
  FiCheck,
  FiClock,
  FiEdit,
  FiFilm,
  FiPlay,
  FiRefreshCw,
  FiSettings,
  FiTrash2,
} from 'react-icons/fi'
import { useApi } from '../hooks/useApi'
import { api } from '../services/api'
import { useAuth } from '../features/auth/AuthContext'
import type { EpisodeL, SeriesDetail, WatchProgress } from '../types'
import {
  Button,
  Chip,
  ConfirmDialog,
  EmptyState,
  Poster,
  ProgressBar,
  Skeleton,
} from '../components/ui'
import EditMediaModal from '../components/content/EditMediaModal'
import ConvertModal from '../components/media/ConvertModal'
import { resumeThreshold } from '../services/format'

function fmtDuration(sec: number | null | undefined) {
  if (!sec) return ''
  const m = Math.max(1, Math.round(sec / 60))
  return `${m} мин`
}

/** Progress of the background poster batch (`GET .../posters/status`). */
interface PosterBatchStatus {
  running: boolean
  total: number
  done: number
  skipped: number
  failed: string[]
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
  const [regenId, setRegenId] = useState<string | null>(null)
  const [bulkBusy, setBulkBusy] = useState(false)
  // Poster batches keep running on the server after this page unmounts;
  // polling must stop so we do not update state on a dead component.
  const mountedRef = useRef(true)
  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
    }
  }, [])
  const [posterMessage, setPosterMessage] = useState('')

  const s = series.data
  const seasons = useMemo(() => s?.seasons ?? [], [s])
  const activeSeason =
    seasons[Math.min(seasonIdx, Math.max(seasons.length - 1, 0))] || seasons[0]
  const episodes = activeSeason?.episodes || []
  const isAdmin = user?.role === 'admin'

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

  const regenerateOne = async (episode: EpisodeL) => {
    if (!s || regenId) return
    setRegenId(episode.id)
    setPosterMessage('')
    try {
      await api.post(`/serials/${s.id}/episodes/${episode.id}/poster`)
      setPosterMessage(
        `Постер серии ${activeSeason?.number ?? 1}×${episode.number} обновлён`,
      )
      await series.reload()
    } catch (e) {
      setPosterMessage(
        `Не удалось обновить постер: ${e instanceof Error ? e.message : 'ошибка'}`,
      )
    } finally {
      setRegenId(null)
    }
  }

  const regenerateMissing = async () => {
    if (!s || bulkBusy) return
    setBulkBusy(true)
    setPosterMessage('')
    try {
      // One FFmpeg run per episode: doing this inside the request made big
      // shows hold it open until the proxy timed out. The server runs the
      // batch in the background; we only poll its counters here.
      await api.post(`/serials/${s.id}/posters`, { force: false })
      for (;;) {
        const st = await api.get<PosterBatchStatus>(`/serials/${s.id}/posters/status`)
        if (!mountedRef.current) return
        if (st.running) {
          setPosterMessage(`Создано ${st.done} из ${st.total}…`)
          await new Promise((r) => setTimeout(r, 700))
          continue
        }
        const failed = st.failed.length ? `, ошибок: ${st.failed.length}` : ''
        const made = st.total - st.failed.length
        setPosterMessage(
          st.total
            ? `Создано постеров: ${made}${failed}`
            : `Все серии уже имеют постер${failed}`,
        )
        break
      }
      if (mountedRef.current) await series.reload()
    } catch (e) {
      if (mountedRef.current) {
        setPosterMessage(
          `Не удалось создать постеры: ${e instanceof Error ? e.message : 'ошибка'}`,
        )
      }
    } finally {
      if (mountedRef.current) setBulkBusy(false)
    }
  }

  if (series.loading) {
    return (
      <div className="max-w-7xl mx-auto px-4 py-8">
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

              {isAdmin && (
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
          <div className="flex gap-2 mt-8 overflow-x-auto no-scrollbar pb-1">
            {seasons.map((season, i) => (
              <button
                key={season.id}
                onClick={() => setSeasonIdx(i)}
                className={[
                  'px-4 py-2 rounded-xl text-sm font-semibold whitespace-nowrap transition-all border',
                  i === seasonIdx
                    ? 'glass-strong text-white border-accent-500/45 shadow-glow'
                    : 'glass-faint text-ink-300 border-white/[.06] hover:bg-white/[.05]',
                ].join(' ')}
              >
                Сезон {season.number}
                <span className="ml-2 text-[11px] text-ink-400 font-normal">
                  {season.episodes.length}
                </span>
              </button>
            ))}
          </div>
        )}

        {/* Episode cards */}
        <div className="mt-7">
          <div className="flex items-end justify-between gap-3 flex-wrap">
            <div>
              <h2 className="text-lg font-bold text-white tracking-tight">
                {activeSeason ? `Сезон ${activeSeason.number}` : 'Серии'}
              </h2>
              <p className="text-xs text-ink-400 mt-1">
                {episodes.length} {episodes.length === 1 ? 'серия' : 'серий'} · постеры созданы из видео
              </p>
            </div>
            {isAdmin && episodes.length > 0 && (
              <button
                onClick={regenerateMissing}
                disabled={bulkBusy}
                className="btn btn-ghost h-9 px-3 text-[13px] disabled:opacity-60"
                title="Создать отсутствующие постеры серий"
              >
                <FiRefreshCw size={15} className={bulkBusy ? 'animate-spin' : ''} />
                {bulkBusy ? 'Генерация…' : 'Постеры серий'}
              </button>
            )}
          </div>
          {posterMessage && (
            <div className="mt-3 text-xs text-ink-300 glass-faint rounded-lg px-3 py-2">
              {posterMessage}
            </div>
          )}

          <AnimatePresence mode="wait">
            <motion.div
              key={activeSeason?.id || 'none'}
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0 }}
              className="mt-4 grid grid-cols-1 sm:grid-cols-2 xl:grid-cols-3 gap-4"
            >
              {episodes.length ? (
                episodes.map((ep, index) => {
                  const p = progressMap[ep.id]
                  const pct = percentFor(ep)
                  const watched = !!p?.completed
                  const started = pct > 0
                  const busy = regenId === ep.id
                  return (
                    <motion.article
                      key={ep.id}
                      initial={{ opacity: 0, y: 10 }}
                      animate={{ opacity: 1, y: 0 }}
                      transition={{ delay: Math.min(index * 0.035, 0.35) }}
                      className="group relative glass rounded-2xl overflow-hidden transition-all duration-300 border border-white/[.06] hover:border-accent-500/45 hover:shadow-card hover:-translate-y-1"
                    >
                      <button
                        type="button"
                        onClick={() => navigate(`/watch/episode/${ep.id}`)}
                        className="block w-full text-left focus-visible:outline-none"
                        aria-label={`Смотреть серию ${ep.number}${ep.title ? ` — ${ep.title}` : ''}`}
                      >
                        <div className="relative aspect-video overflow-hidden bg-ink-900">
                          {ep.poster_url ? (
                            <img
                              src={ep.poster_url}
                              alt=""
                              loading="lazy"
                              decoding="async"
                              className="h-full w-full object-cover transition-transform duration-500 ease-out group-hover:scale-[1.045]"
                            />
                          ) : (
                            <div className="h-full w-full grid place-items-center bg-gradient-to-br from-ink-700 via-ink-800 to-burgundy-900">
                              <FiFilm size={34} className="text-accent-400/55" />
                            </div>
                          )}
                          <div className="absolute inset-0 bg-gradient-to-t from-black/80 via-black/10 to-transparent" />

                          {/* Episode badge */}
                          <div className="absolute top-2.5 left-2.5 rounded-md bg-black/55 backdrop-blur-sm px-2 py-0.5 text-[11px] font-bold tracking-wide text-white border border-white/10">
                            S{String(activeSeason?.number ?? 1).padStart(2, '0')} · E
                            {String(ep.number).padStart(2, '0')}
                          </div>

                          {/* Play indicator */}
                          <span className="absolute inset-0 grid place-items-center">
                            <span className="grid h-12 w-12 place-items-center rounded-full glass-elevated text-accent-300 shadow-glow opacity-0 scale-90 transition-all duration-300 group-hover:opacity-100 group-hover:scale-100">
                              <FiPlay size={19} className="ml-0.5" />
                            </span>
                          </span>
                          <span className="absolute bottom-2.5 left-2.5 grid h-7 w-7 place-items-center rounded-full bg-black/55 text-white/90 backdrop-blur-sm transition-opacity duration-300 group-hover:opacity-0">
                            <FiPlay size={13} className="ml-0.5" />
                          </span>

                          {watched && (
                            <span className="absolute bottom-2.5 right-2.5 inline-flex items-center gap-1 rounded-md bg-black/60 px-1.5 py-0.5 text-[10px] font-semibold text-emerald-300 backdrop-blur-sm">
                              <FiCheck size={11} /> Просмотрено
                            </span>
                          )}

                          {pct > 0 && (
                            <div className="absolute inset-x-0 bottom-0 px-3 pb-2">
                              <ProgressBar value={pct} trackClassName="bg-white/25 h-1" />
                            </div>
                          )}
                        </div>

                        <div className="p-3.5">
                          <div className="flex items-start justify-between gap-3">
                            <h3 className="min-w-0 font-semibold text-[14px] leading-snug text-white truncate">
                              {ep.title || `Серия ${ep.number}`}
                            </h3>
                            {ep.duration_seconds ? (
                              <span className="flex shrink-0 items-center gap-1 text-[11px] text-ink-400 tabular-nums">
                                <FiClock size={12} />
                                {fmtDuration(ep.duration_seconds)}
                              </span>
                            ) : null}
                          </div>
                          <div className="mt-1.5 flex items-center gap-2 text-[11px] text-ink-400">
                            <span className="truncate">
                              {watched
                                ? 'Просмотрено'
                                : started
                                  ? `Продолжить · ${Math.round(pct)}%`
                                  : 'Не начато'}
                            </span>
                          </div>
                        </div>
                      </button>

                      {isAdmin && (
                        <button
                          type="button"
                          onClick={() => void regenerateOne(ep)}
                          disabled={busy || bulkBusy}
                          title="Сгенерировать постер заново"
                          aria-label={`Обновить постер серии ${ep.number}`}
                          className="absolute top-2.5 right-2.5 z-10 grid h-8 w-8 place-items-center rounded-lg bg-black/50 text-white/80 backdrop-blur-sm border border-white/10 opacity-100 sm:opacity-0 transition-all duration-200 hover:bg-accent-500/80 hover:text-white focus-visible:opacity-100 sm:group-hover:opacity-100 disabled:opacity-60"
                        >
                          <FiRefreshCw size={14} className={busy ? 'animate-spin' : ''} />
                        </button>
                      )}
                    </motion.article>
                  )
                })
              ) : (
                <div className="sm:col-span-2 xl:col-span-3">
                  <EmptyState title="В этом сезоне нет эпизодов" />
                </div>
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
