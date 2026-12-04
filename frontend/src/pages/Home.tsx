import { useMemo, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { motion } from 'motion/react'
import { FiArrowRight, FiDownload, FiFilm, FiFolder } from 'react-icons/fi'
import { api } from '../services/api'
import { useApi } from '../hooks/useApi'
import type { ContinueItem, Download, Film, SeriesDetail, SeriesList } from '../types'
import { Button, Chip, EmptyState, ProgressBar, Skeleton } from '../components/ui'
import { Hero, HeroFallback } from '../components/media/Hero'
import { PosterCard } from '../components/media/PosterCard'
import { MediaRail, MediaGridSection, SectionHeader } from '../components/media/MediaRail'
import { fmtBytes, fmtRate } from '../services/format'

interface LibraryItem {
  mediaType: 'film' | 'series'
  id: string
  title: string
  year: number | null
  description: string | null
  poster_url: string | null
  added_at: string
}

function isActive(d: Download) {
  return d.progress < 99.9 && d.status !== 'error' && d.status !== 'missingFiles'
}

export default function Home() {
  const navigate = useNavigate()
  const films = useApi<Film[]>(() => api.get('/films'), [])
  const serials = useApi<SeriesList[]>(() => api.get('/serials'), [])
  const cont = useApi<ContinueItem[]>(() => api.get('/watch/continue'), [])
  const downloads = useApi<Download[]>(() => api.get('/downloads'), [])

  const loading = films.loading || serials.loading || cont.loading || downloads.loading

  const items = useMemo<LibraryItem[]>(() => {
    const f: LibraryItem[] = (films.data ?? []).map((x) => ({
      mediaType: 'film',
      id: x.id,
      title: x.title,
      year: x.year,
      description: x.description,
      poster_url: x.poster_url,
      added_at: x.added_at,
    }))
    const s: LibraryItem[] = (serials.data ?? []).map((x) => ({
      mediaType: 'series',
      id: x.id,
      title: x.title,
      year: x.year,
      description: null,
      poster_url: x.poster_url,
      added_at: x.added_at,
    }))
    return [...f, ...s].sort((a, b) => b.added_at.localeCompare(a.added_at))
  }, [films.data, serials.data])

  const [heroIdx, setHeroIdx] = useState(0)
  const featured = items[Math.min(heroIdx, Math.max(items.length - 1, 0))]
  const goHero = (dir: 1 | -1) => {
    if (!items.length) return
    setHeroIdx((i) => (i + dir + items.length) % items.length)
  }

  const continueItems = cont.data ?? []
  const recentlyAdded = items.slice(0, 12)
  const activeDownloads = (downloads.data ?? []).filter(isActive)
  const emptyLibrary = !loading && films.data?.length === 0 && serials.data?.length === 0

  if (loading) {
    return (
      <div className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8 py-6 pb-16">
        <HeroFallback />
        <div className="mt-10 grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
          {Array.from({ length: 12 }).map((_, i) => (
            <Skeleton key={i} className="aspect-[2/3] w-full rounded-2xl" />
          ))}
        </div>
      </div>
    )
  }

  return (
    <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }} className="max-w-[1500px] mx-auto px-4 sm:px-6 lg:px-8 py-6 pb-16">
      {emptyLibrary ? (
        <>
          <HeroFallback />
          <div className="mt-10">
            <EmptyState
              title="Ваша медиатека пуста"
              hint="Добавьте magnet-ссылку или torrent-файл, затем импортируйте фильм или сериал."
              icon={<FiFilm size={28} />}
              action={
                <Button variant="primary" size="lg" onClick={() => navigate('/downloads')}>
                  <FiDownload size={18} /> Перейти к загрузкам
                </Button>
              }
            />
          </div>
        </>
      ) : (
        <>
          {featured && (
            <Hero
              hero={{
                id: featured.id,
                title: featured.title,
                year: featured.year,
                description: featured.description,
                poster: featured.poster_url,
                mediaType: featured.mediaType,
                // `/watch/series/{id}` is not a playable media type: the
                // player only knows `film` and `episode`, so a series hero
                // used to open a dead page with a 400. Enter the first
                // episode instead (or the series page when it has none).
                onWatch: () => {
                  if (featured.mediaType === 'film') {
                    navigate(`/watch/film/${featured.id}`)
                    return
                  }
                  api
                    .get<SeriesDetail>(`/serials/${featured.id}`)
                    .then((s) => {
                      const first = s.seasons[0]?.episodes[0]
                      if (first) navigate(`/watch/episode/${first.id}`)
                      else navigate(`/serials/${featured.id}`)
                    })
                    .catch(() => navigate(`/serials/${featured.id}`))
                },
              }}
              showNav={items.length > 1}
              onPrev={() => goHero(-1)}
              onNext={() => goHero(1)}
            />
          )}

          {/* Active downloads */}
          {activeDownloads.length > 0 && (
            <section className="mt-8">
              <SectionHeader title="Активные загрузки" linkTo="/downloads" count={activeDownloads.length} />
              <div className="flex flex-col gap-2.5">
                {activeDownloads.slice(0, 4).map((d) => (
                  <button
                    key={d.id}
                    onClick={() => navigate('/downloads')}
                    className="glass rounded-2xl px-4 py-3.5 flex items-center gap-4 text-left glass-hover"
                  >
                    <div className="w-10 h-10 rounded-xl grid place-items-center bg-white/5 text-ink-300 shrink-0">
                      <FiDownload size={17} />
                    </div>
                    <div className="flex-1 min-w-0">
                      <div className="text-sm font-medium text-white truncate">{d.name}</div>
                      <div className="mt-1.5 max-w-md">
                        <ProgressBar value={d.progress} />
                      </div>
                      <div className="mt-1 flex items-center gap-x-3 gap-y-0.5 flex-wrap text-xs text-ink-400">
                        <span className="text-ink-200 font-medium">{d.progress.toFixed(1)}%</span>
                        {d.download_speed > 0 && <span>↓ {fmtRate(d.download_speed)}</span>}
                        <span>{fmtBytes(d.downloaded_size)} / {fmtBytes(d.total_size)}</span>
                      </div>
                    </div>
                    <FiArrowRight className="text-ink-500 shrink-0" size={17} />
                  </button>
                ))}
              </div>
            </section>
          )}

          {continueItems.length > 0 && (
            <MediaRail title="Продолжить просмотр">
              {continueItems.map((c) => (
                <PosterCard
                  key={`${c.media_type}-${c.media_id}`}
                  title={c.title}
                  subtitle={c.subtitle}
                  poster={c.poster_url}
                  progress={(c.position_seconds / (c.duration_seconds || 1)) * 100}
                  onClick={() => navigate(`/watch/${c.media_type}/${c.media_id}`)}
                />
              ))}
            </MediaRail>
          )}

          {recentlyAdded.length > 0 && (
            <MediaRail title="Последние добавленные">
              {recentlyAdded.map((item) => (
                <PosterCard
                  key={`${item.mediaType}-${item.id}`}
                  title={item.title}
                  subtitle={item.year ? String(item.year) : undefined}
                  poster={item.poster_url}
                  onClick={() => navigate(`/${item.mediaType === 'film' ? 'films' : 'serials'}/${item.id}`)}
                />
              ))}
            </MediaRail>
          )}

          {/* My media library */}
          {items.length > 0 && (
            <MediaGridSection title="Моя медиатека" count={items.length}>
              {items.map((item) => (
                <PosterCard
                  key={`${item.mediaType}-${item.id}`}
                  title={item.title}
                  subtitle={item.year ? String(item.year) : undefined}
                  poster={item.poster_url}
                  onClick={() => navigate(`/${item.mediaType === 'film' ? 'films' : 'serials'}/${item.id}`)}
                />
              ))}
            </MediaGridSection>
          )}

          {/* Quick controls */}
          <section className="mt-10 flex flex-wrap gap-3">
            <Button variant="ghost" size="lg" onClick={() => navigate('/films')}>
              <FiFilm size={17} /> Фильмы
            </Button>
            <Button variant="ghost" size="lg" onClick={() => navigate('/serials')}>
              <FiFolder size={17} /> Сериалы
            </Button>
            <Button variant="ghost" size="lg" onClick={() => navigate('/downloads')}>
              <FiDownload size={17} /> Загрузки
            </Button>
            {items.length > 0 && (
              <Chip tone="neutral">{items.length} позиций в медиатеке</Chip>
            )}
          </section>
        </>
      )}
    </motion.div>
  )
}
