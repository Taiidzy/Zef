import { useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { motion } from 'motion/react'
import { FiEdit, FiPlay, FiSettings, FiTrash2 } from 'react-icons/fi'
import { useApi } from '../hooks/useApi'
import { api } from '../services/api'
import { useAuth } from '../features/auth/AuthContext'
import type { Film, WatchProgress } from '../types'
import { Button, Chip, ConfirmDialog, Poster, Skeleton } from '../components/ui'
import EditMediaModal from '../components/content/EditMediaModal'
import ConvertModal from '../components/media/ConvertModal'

function fmtDuration(sec: number | null | undefined) {
  if (!sec) return ''
  const h = Math.floor(sec / 3600)
  const m = Math.floor((sec % 3600) / 60)
  return h > 0 ? `${h} ч ${m} мин` : `${m} мин`
}

export default function FilmDetail() {
  const { id = '' } = useParams()
  const navigate = useNavigate()
  const { user } = useAuth()
  const [editOpen, setEditOpen] = useState(false)
  const [convertOpen, setConvertOpen] = useState(false)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const [deleting, setDeleting] = useState(false)

  const film = useApi<Film>(() => api.get(`/films/${id}`), [id])
  const progress = useApi<WatchProgress | null>(() => api.get(`/watch/progress/film/${id}`), [id])

  const f = film.data
  const p = progress.data

  if (film.loading) {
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

  if (!f) {
    return (
      <div className="max-w-6xl mx-auto px-4 py-16 text-center text-ink-400">
        Фильм не найден
      </div>
    )
  }

  const resumePos = p && !p.completed && p.position_seconds > 30 ? p.position_seconds : 0

  const handleDelete = async () => {
    setDeleting(true)
    try {
      await api.del(`/films/${f.id}`)
      navigate('/films')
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
          {f.backdrop_url ? (
            <img src={f.backdrop_url} alt="" className="w-full h-full object-cover object-top" />
          ) : f.poster_url ? (
            // No separate backdrop: fall back to the stretched poster.
            <img src={f.poster_url} alt="" className="w-full h-full object-cover object-top" />
          ) : (
            <div className="w-full h-full bg-gradient-to-br from-ink-700 via-ink-850 to-burgundy-900/70" />
          )}
          <div className="absolute inset-0 bg-gradient-to-b from-black/70 via-black/40 to-ink-900" />
        </div>

        <div className="relative max-w-7xl mx-auto px-4 sm:px-6 lg:px-8 pt-10 pb-8">
          <div className="flex flex-col sm:flex-row gap-8">
            <div className="mx-auto sm:mx-0 w-52 sm:w-56 shrink-0">
              <Poster poster={f.poster_url} title={f.title} className="rounded-2xl shadow-card w-full" />
            </div>

            <div className="flex-1 min-w-0 self-center">
              <div className="flex items-center gap-2 mb-3 flex-wrap">
                {f.year && <Chip tone="accent">{f.year}</Chip>}
                {f.container_format && (
                  <Chip tone="neutral">{f.container_format}</Chip>
                )}
                {f.duration_seconds && (
                  <span className="text-sm text-ink-300">{fmtDuration(f.duration_seconds)}</span>
                )}
              </div>
              <h1 className="text-4xl sm:text-5xl font-black text-white tracking-tight leading-tight">{f.title}</h1>
              {f.description && (
                <p className="mt-4 text-ink-300 leading-relaxed text-[15px] max-w-2xl">{f.description}</p>
              )}

              <div className="flex items-center gap-3 mt-7 flex-wrap">
                <Button variant="primary" size="lg" onClick={() => navigate(`/watch/film/${f.id}`)}>
                  <FiPlay size={19} />
                  {resumePos ? 'Продолжить' : 'Смотреть'}
                </Button>
                <Button variant="outline" size="lg" onClick={() => setConvertOpen(true)}>
                  <FiSettings size={18} /> Конвертировать
                </Button>
              </div>
              {resumePos > 0 && (
                <p className="mt-3 text-xs text-ink-400">
                  Вы остановились на {Math.floor(resumePos / 60)} мин
                </p>
              )}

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

      <EditMediaModal
        open={editOpen}
        mediaType="film"
        id={f.id}
        initial={{ title: f.title, description: f.description || '', year: f.year, posterUrl: f.poster_url, backdropUrl: f.backdrop_url }}
        onClose={() => setEditOpen(false)}
        onSaved={() => film.reload()}
      />

      <ConvertModal
        open={convertOpen}
        mediaType="film"
        mediaId={f.id}
        onClose={() => setConvertOpen(false)}
      />

      <ConfirmDialog
        open={confirmDelete}
        title="Удалить фильм"
        message={`Удалить «${f.title}» из медиатеки? Файл в хранилище будет удалён.`}
        loading={deleting}
        onConfirm={handleDelete}
        onClose={() => setConfirmDelete(false)}
      />
    </motion.div>
  )
}
