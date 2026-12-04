import { useEffect, useRef, useState } from 'react'
import { FiUpload } from 'react-icons/fi'
import { api } from '../../services/api'
import type { ImportJob, ImportPreview } from '../../types'
import { Button, Modal, ModalFooter, ModalHeader, ProgressBar, Spinner } from '../ui'

export default function ImportReviewModal({
  open,
  hash,
  name,
  onClose,
  onImported,
}: {
  open: boolean
  hash: string
  name: string
  onClose: () => void
  onImported: () => void
}) {
  const [preview, setPreview] = useState<ImportPreview | null>(null)
  const [title, setTitle] = useState('')
  const [description, setDescription] = useState('')
  const [kind, setKind] = useState<'auto' | 'film' | 'series'>('auto')
  const [loading, setLoading] = useState(false)
  const [starting, setStarting] = useState(false)
  const [error, setError] = useState('')
  const [posterFile, setPosterFile] = useState<File | null>(null)
  const [posterPreview, setPosterPreview] = useState<string | null>(null)
  // Once started, the job runs on the server; we poll until it is done.
  const [job, setJob] = useState<ImportJob | null>(null)
  const fileRef = useRef<HTMLInputElement>(null)
  // Job id in state, not a ref: React batches the two `set` calls inside
  // `confirm` into one render, so a `starting` flag could never restart the
  // polling effect below — the button spun forever while the job actually
  // ran on the server.
  const [jobId, setJobId] = useState<number | null>(null)

  useEffect(() => {
    if (!open) return
    setPreview(null)
    setLoading(true)
    setError('')
    setKind('auto')
    setDescription('')
    setPosterFile(null)
    setPosterPreview(null)
    setJob(null)
    setJobId(null)
    api
      .get<ImportPreview>(`/downloads/${hash}/preview`)
      .then((p) => {
        setPreview(p)
        setTitle(p.suggested_title)
        setKind(p.suggested_kind)
      })
      .catch((e) => setError(e instanceof Error ? e.message : 'Не удалось подготовить предпросмотр'))
      .finally(() => setLoading(false))
  }, [open, hash])

  // Poll the job while it exists. Keyed on the job id so the first poll
  // starts as soon as the server confirms the job.
  useEffect(() => {
    if (jobId === null) return
    let alive = true
    const finish = async (job: ImportJob) => {
      // Attach the chosen poster to everything the import created, reusing
      // the same endpoint the library editor uses.
      if (posterFile) {
        const ids = [...job.film_ids, ...job.series_ids]
        for (const id of ids) {
          const mediaType = job.film_ids.includes(id) ? 'films' : 'serials'
          const fd = new FormData()
          fd.append('poster', posterFile)
          await api.post(`/${mediaType}/${id}/poster`, fd).catch(() => {})
        }
      }
      if (!alive) return
      onImported()
      onClose()
    }
    const tick = async () => {
      try {
        const j = await api.get<ImportJob>(`/downloads/jobs/${jobId}`)
        if (!alive) return
        setJob(j)
        if (j.status === 'completed') {
          await finish(j)
          return
        }
        if (j.status === 'failed' || j.status === 'cancelled') {
          setError(j.status === 'failed' ? j.error || 'Ошибка импорта' : 'Импорт отменён')
          setJob(null)
          setJobId(null)
          return
        }
        // queued / running / paused: keep polling.
        timer = window.setTimeout(tick, 1000)
      } catch {
        if (!alive) return
        timer = window.setTimeout(tick, 1000)
      }
    }
    let timer = window.setTimeout(tick, 500)
    return () => {
      alive = false
      clearTimeout(timer)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [jobId])

  const onFile = (f: File | undefined) => {
    if (!f) return
    setPosterFile(f)
    setPosterPreview(URL.createObjectURL(f))
  }

  const confirm = async () => {
    setStarting(true)
    setError('')
    try {
      // Send the title only when the user edited it: an untouched suggestion
      // lets the backend derive a proper title per file (movie packs) or from
      // the show folder instead of applying one label to everything.
      const edited = preview != null && title.trim() !== preview.suggested_title.trim()
      const res = await api.post<{ job_id: number }>(`/downloads/${hash}/import`, {
        kind: kind === 'auto' ? undefined : kind,
        title: edited && title.trim() ? title.trim() : undefined,
        description: description.trim() ? description.trim() : undefined,
      })
      // The polling effect is keyed on the job id and starts immediately.
      setJobId(res.job_id)
      setStarting(false)
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Ошибка импорта')
      setStarting(false)
    }
  }

  const running = job?.status === 'running' || job?.status === 'queued'
  const unitLabel = job?.kind === 'series' ? 'серий' : job?.kind === 'film' ? 'фильмов' : 'файлов'
  const phaseTitle =
    job?.phase === 'validating' || job?.phase === 'queued'
      ? 'Проверка файлов…'
      : 'Копирование в библиотеку'

  return (
    <Modal open={open} onClose={onClose} size="max-w-2xl">
      <ModalHeader
        title={running ? 'Импорт идёт…' : 'Проверка импорта'}
        subtitle={name}
        onClose={onClose}
      />
      <div className="p-5 flex flex-col gap-4 min-h-0 flex-1">
        {loading ? (
          <div className="flex justify-center py-14"><Spinner size={28} /></div>
        ) : error && !preview && !running ? (
          <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-3.5 py-2.5">{error}</div>
        ) : running && job ? (
          <>
            <div className="rounded-xl bg-black/20 px-4 py-3.5">
              <div className="flex items-center justify-between text-sm mb-2">
                <span className="font-medium text-white">{phaseTitle}</span>
                <span className="text-ink-400 text-xs">
                  {job.files_done} / {job.total_files} {unitLabel}
                </span>
              </div>
              <ProgressBar value={job.total_files > 0 ? (job.files_done / job.total_files) * 100 : 0} />
              {job.current_file && (
                <div className="mt-2 text-xs text-ink-400 truncate">{job.current_file}</div>
              )}
            </div>
            <p className="text-xs text-ink-500">
              Импорт выполняется на сервере — можно закрыть страницу, он продолжится.
            </p>
          </>
        ) : preview ? (
          <>
            <div className="grid sm:grid-cols-[1fr_10rem] gap-3">
              <div>
                <label className="field-label">Название</label>
                <input className="field" value={title} onChange={(e) => setTitle(e.target.value)} aria-label="Название" />
              </div>
              <div>
                <label className="field-label">Тип</label>
                <select className="field" value={kind} onChange={(e) => setKind(e.target.value as typeof kind)}>
                  <option value="auto">Авто</option>
                  <option value="film">Фильм</option>
                  <option value="series">Сериал</option>
                </select>
              </div>
            </div>

            <div className="grid sm:grid-cols-[6rem_1fr] gap-4">
              <button
                type="button"
                onClick={() => fileRef.current?.click()}
                className="w-24 h-36 rounded-xl overflow-hidden bg-ink-800 border border-white/10 shrink-0 grid place-items-center hover:border-accent-500/40 transition-colors"
              >
                {posterPreview ? (
                  <img src={posterPreview} alt="poster" className="w-full h-full object-cover" />
                ) : (
                  <span className="flex flex-col items-center gap-2 text-ink-400 text-xs">
                    <FiUpload size={18} />
                    Постер
                  </span>
                )}
              </button>
              <input
                ref={fileRef}
                type="file"
                accept="image/*"
                className="hidden"
                onChange={(e) => onFile(e.target.files?.[0])}
              />
              <div>
                <label className="field-label">Описание</label>
                <textarea
                  className="field min-h-[110px] resize-y"
                  value={description}
                  onChange={(e) => setDescription(e.target.value)}
                  placeholder="Описание (необязательно)"
                />
                <p className="text-xs text-ink-500 mt-1.5">
                  Если картинка не выбрана, Zef попробует найти постер в папке загрузки
                  (poster.jpg, cover.jpg, folder.jpg и т.п.).
                </p>
              </div>
            </div>

            <div className="overflow-y-auto rounded-xl bg-black/20 divide-y divide-white/5 max-h-[32vh]">
              {preview.files.map((file) => (
                <div key={file.path} className="px-3.5 py-2.5 text-sm flex items-center gap-3">
                  <span className="text-ink-300 truncate flex-1">{file.path.split(/[\\/]/).pop()}</span>
                  {file.season && (
                    <span className="text-ink-400 text-xs shrink-0">
                      S{file.season} · E{file.episode}
                    </span>
                  )}
                </div>
              ))}
            </div>
          </>
        ) : null}

        {error && preview && !running && (
          <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-3.5 py-2.5">{error}</div>
        )}
      </div>
      <ModalFooter>
        {!running ? (
          <>
            <Button variant="ghost" onClick={onClose}>Отмена</Button>
            <Button variant="primary" onClick={confirm} loading={starting || jobId !== null} disabled={loading || !preview}>
              Начать импорт
            </Button>
          </>
        ) : (
          <Button variant="ghost" onClick={onClose}>Свернуть</Button>
        )}
      </ModalFooter>
    </Modal>
  )
}
