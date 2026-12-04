import { useEffect, useMemo, useState, type ReactNode } from 'react'
import { motion } from 'motion/react'
import {
  FiCheckCircle,
  FiDownload,
  FiFile,
  FiFolder,
  FiPause,
  FiPlay,
  FiPlus,
  FiRefreshCw,
  FiSearch,
  FiTrash2,
  FiUpload,
} from 'react-icons/fi'
import { api } from '../services/api'
import { useApi } from '../hooks/useApi'
import type { Download, ImportJob } from '../types'
import { Button, Chip, ConfirmDialog, EmptyState, ProgressBar, Spinner } from '../components/ui'
import { fmtBytes, fmtEta, fmtRate } from '../services/format'
import AddTorrentModal from '../components/downloads/AddTorrentModal'
import FilesModal from '../components/downloads/FilesModal'
import ImportReviewModal from '../components/downloads/ImportReviewModal'
import UploadModal from '../components/downloads/UploadModal'

type Filter = 'all' | 'downloading' | 'seeding' | 'paused' | 'completed' | 'error'
type SortKey = 'recent' | 'progress' | 'size' | 'speed'

function groupFor(d: Download): Filter {
  if (d.status === 'removed') return 'completed'
  if (d.progress >= 99.9) return 'completed'
  const s = d.status
  if (s === 'error' || s === 'missingFiles') return 'error'
  if (s.includes('UP')) return 'seeding'
  if (s.includes('paused')) return 'paused'
  if (s.includes('DL') || s === 'metaDL' || s === 'allocating' || s === 'stalledDL' || s === 'forcedDL') return 'downloading'
  if (s.includes('checking') || s === 'moving') return 'downloading'
  if (s === 'pausedDL') return 'paused'
  return 'downloading'
}

const FILTER_LABEL: Record<Filter, string> = {
  all: 'Все',
  downloading: 'Скачивание',
  seeding: 'Раздача',
  paused: 'Пауза',
  completed: 'Завершены',
  error: 'Ошибки',
}

const STATUS_LABEL: Record<string, string> = {
  downloading: 'Скачивание',
  stalledDL: 'Ожидание',
  pausedDL: 'Пауза',
  queuedDL: 'В очереди',
  forcedDL: 'Скачивание',
  metaDL: 'Метаданные',
  allocating: 'Подготовка',
  checkingDL: 'Проверка',
  uploading: 'Раздача',
  stalledUP: 'Раздача',
  pausedUP: 'Пауза',
  queuedUP: 'В очереди',
  forcedUP: 'Раздача',
  checkingUP: 'Проверка',
  checking: 'Проверка',
  moving: 'Перемещение',
  error: 'Ошибка',
  missingFiles: 'Нет файлов',
  removed: 'Удалено',
}

/** `cleanup_after` comes from SQLite as UTC "YYYY-MM-DD HH:MM:SS". */
function cleanupDate(value: string): string {
  const normalized = value.includes('T') ? value : `${value.replace(' ', 'T')}Z`
  const t = Date.parse(normalized)
  return Number.isNaN(t) ? value : new Date(t).toLocaleDateString('ru-RU')
}

export default function Downloads() {
  // `loading` — first page load only; `refreshing` — background polling,
  // the list stays on screen while it runs.
  const { data, loading, refreshing, error, reload } = useApi<Download[]>(() => api.get('/downloads'), [])
  // Running background imports: composite on this page and polled with the same
  // refresh tick, so progress survives navigating away and back.
  const jobs = useApi<ImportJob[]>(() => api.get('/downloads/jobs'), [])
  const [filter, setFilter] = useState<Filter>('all')
  const [query, setQuery] = useState('')
  const [sort, setSort] = useState<SortKey>('recent')
  const [addOpen, setAddOpen] = useState(false)
  const [uploadOpen, setUploadOpen] = useState(false)
  const [filesFor, setFilesFor] = useState<Download | null>(null)
  const [importFor, setImportFor] = useState<Download | null>(null)
  const [deleteFor, setDeleteFor] = useState<Download | null>(null)
  const [deleteFiles, setDeleteFiles] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const [cleanupFor, setCleanupFor] = useState<Download | null>(null)
  const [cleaningUp, setCleaningUp] = useState(false)

  useEffect(() => {
    const t = setInterval(() => {
      reload()
      // Import progress lives in its own list: without its own tick the
      // job cards froze at the values they had when the page mounted.
      jobs.reload()
    }, 5000)
    return () => clearInterval(t)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reload])

  const list = useMemo(() => {
    let arr = data ?? []
    arr = arr.filter((d) => filter === 'all' || groupFor(d) === filter)
    const q = query.trim().toLowerCase()
    if (q) arr = arr.filter((d) => d.name.toLowerCase().includes(q))
    switch (sort) {
      case 'progress':
        arr = [...arr].sort((a, b) => b.progress - a.progress)
        break
      case 'size':
        arr = [...arr].sort((a, b) => b.total_size - a.total_size)
        break
      case 'speed':
        arr = [...arr].sort((a, b) => b.download_speed - a.download_speed)
        break
      default:
        arr = [...arr].sort((a, b) => b.added_at.localeCompare(a.added_at))
    }
    return arr
  }, [data, filter, query, sort])

  const stats = useMemo(() => {
    const all = data ?? []
    const active = all.filter((d) => groupFor(d) === 'downloading')
    const dl = active.reduce((a, d) => a + d.download_speed, 0)
    const ul = all.reduce((a, d) => a + d.upload_speed, 0)
    const downloading = active.length
    const seeding = all.filter((d) => groupFor(d) === 'seeding').length
    return { downloading, seeding, dl, ul }
  }, [data])

  const action = async (hash: string, kind: 'pause' | 'resume' | 'delete', files?: boolean) => {
    try {
      if (kind === 'pause') await api.post(`/downloads/${hash}/pause`)
      else if (kind === 'resume') await api.post(`/downloads/${hash}/resume`)
      // The backend reads `delete_files` from the query string — a JSON body
      // on DELETE was silently ignored, so "remove the files too" never did.
      else await api.del(`/downloads/${hash}?delete_files=${files ? 'true' : 'false'}`)
      reload()
    } catch {
      /* ignore */
    }
  }

  const confirmDelete = async () => {
    if (!deleteFor?.hash) return
    setDeleting(true)
    await action(deleteFor.hash, 'delete', deleteFiles)
    setDeleting(false)
    setDeleteFor(null)
  }

  // Remove the torrent and its files from qBittorrent right away. The
  // library keeps its own copy, so nothing in Zef is lost.
  const confirmCleanup = async () => {
    if (!cleanupFor?.hash) return
    setCleaningUp(true)
    try {
      await api.post(`/downloads/${cleanupFor.hash}/cleanup`)
      reload()
    } catch {
      /* the row keeps its state; the next refresh shows the real status */
    }
    setCleaningUp(false)
    setCleanupFor(null)
  }

  return (
    <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }} className="max-w-6xl mx-auto px-4 sm:px-6 lg:px-8 py-6 pb-24">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-4 mb-6">
        <div>
          <h1 className="text-3xl font-black text-white tracking-tight">Загрузки</h1>
          <p className="text-sm text-ink-400 mt-1">Управление торрентами через qBittorrent</p>
        </div>
        <div className="flex items-center gap-2">
          <Button variant="ghost" onClick={reload}>
            <FiRefreshCw className={refreshing ? 'animate-spin' : ''} size={15} />
            Обновить
          </Button>
          <Button variant="outline" onClick={() => setUploadOpen(true)}>
            <FiUpload size={17} /> С устройства
          </Button>
          <Button variant="primary" onClick={() => setAddOpen(true)}>
            <FiPlus size={17} /> Добавить
          </Button>
        </div>
      </div>

      {/* Stats */}
      <div className="grid grid-cols-2 md:grid-cols-4 gap-3 mb-6">
        <StatCard label="Скачивается" value={String(stats.downloading)} icon={<FiDownload />} />
        <StatCard label="Раздаётся" value={String(stats.seeding)} icon={<FiUpload />} />
        <StatCard label="Скорость ↓" value={fmtRate(stats.dl)} icon={<FiDownload />} accent />
        <StatCard label="Скорость ↑" value={fmtRate(stats.ul)} icon={<FiUpload />} />
      </div>

      {/* Filters / search / sort */}
      <div className="flex flex-wrap items-center gap-3 mb-6">
        <div className="flex gap-1.5 flex-wrap">
          {(Object.keys(FILTER_LABEL) as Filter[]).map((f) => (
            <button
              key={f}
              onClick={() => setFilter(f)}
              className={`px-3.5 py-1.5 rounded-lg text-sm font-medium border transition-all ${filter === f ? 'glass-strong text-white border-accent-500/40' : 'text-ink-300 border-white/5 hover:bg-white/5'}`}
            >
              {FILTER_LABEL[f]}
            </button>
          ))}
        </div>
        <div className="ml-auto flex items-center gap-2">
          <div className="flex items-center gap-2 rounded-xl border border-white/[.08] bg-black/20 px-3.5 py-2 focus-within:border-white/[.18]">
            <FiSearch className="text-ink-400 shrink-0" size={15} />
            <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Поиск…" className="w-32 bg-transparent text-sm outline-none placeholder:text-ink-500" />
          </div>
          <select value={sort} onChange={(e) => setSort(e.target.value as SortKey)} className="field !w-auto h-10 !py-0 text-sm">
            <option value="recent">Сначала новые</option>
            <option value="progress">По прогрессу</option>
            <option value="size">По размеру</option>
            <option value="speed">По скорости</option>
          </select>
        </div>
      </div>

      {/* A failed background refresh keeps the current cards: only a banner is
          added, the last known progress/speed values stay on screen. */}
      {error && data && !loading && (
        <div className="mb-4 text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-4 py-3">
          Не удалось обновить список: {error}. Показаны последние данные.
        </div>
      )}

      {/* Background imports in progress. These continue even if the page is
          closed; this section reappears from the job list. */}
      {jobs.data && jobs.data.length > 0 && (
        <div className="mb-5 flex flex-col gap-3">
          <div className="flex items-center gap-2 text-sm font-medium text-white">
            <Spinner size={15} /> Импорт идёт…
          </div>
          {jobs.data.map((j) => {
            const unit = j.kind === 'series' ? 'серий' : j.kind === 'film' ? 'фильмов' : 'файлов'
            const phase = j.phase === 'validating' ? 'Проверка файлов…' : 'Копирование в библиотеку'
            return (
              <div key={j.id} className="glass rounded-2xl px-4 py-3.5">
                <div className="flex items-center justify-between gap-3 text-sm mb-2">
                  <span className="font-medium text-white truncate">{j.download_name}</span>
                  <span className="text-ink-400 text-xs shrink-0">
                    {j.files_done} / {j.total_files} {unit}
                  </span>
                </div>
                <ProgressBar value={j.total_files > 0 ? (j.files_done / j.total_files) * 100 : 0} />
                <div className="mt-2 text-xs text-ink-400 truncate">
                  {j.phase === 'validating' ? phase : j.current_file || phase}
                </div>
              </div>
            )
          })}
        </div>
      )}

      {/* `loading` is true only for the very first page load; polling every few
          seconds never hides or replaces the list below. */}
      {loading ? (
        <div className="flex justify-center py-16"><Spinner size={30} /></div>
      ) : error && !data ? (
        <div className="flex flex-col items-center gap-3 py-14 text-center">
          <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-4 py-3">
            Не удалось загрузить список загрузок: {error}
          </div>
          <Button variant="ghost" onClick={reload}>
            <FiRefreshCw size={15} /> Повторить
          </Button>
        </div>
      ) : list.length === 0 ? (
        <EmptyState
          title={filter !== 'all' || query ? 'Ничего не найдено' : 'Нет загрузок'}
          hint={filter !== 'all' || query ? 'Измените фильтр или запрос' : 'Добавьте magnet-ссылку или torrent-файл'}
          action={
            filter === 'all' && !query ? (
              <Button variant="primary" onClick={() => setAddOpen(true)}>
                <FiPlus size={17} /> Добавить загрузку
              </Button>
            ) : undefined
          }
        />
      ) : (
        <div className="flex flex-col gap-3">
          {list.map((d) => {
            const g = groupFor(d)
            const isPaused = d.status.startsWith('paused')
            const completed = g === 'completed'
            const ok = g === 'seeding' || g === 'completed'
            const err = g === 'error'
            return (
              <motion.div key={d.id} layout className="glass rounded-2xl p-4 sm:p-5">
                <div className="flex items-start gap-4">
                  <div className={`w-11 h-11 rounded-xl grid place-items-center text-lg shrink-0 ${ok ? 'bg-emerald-500/15 text-emerald-400' : err ? 'bg-accent-500/15 text-accent-400' : 'bg-white/5 text-ink-300'}`}>
                    {ok ? <FiCheckCircle /> : err ? <FiUpload /> : <FiDownload />}
                  </div>

                  <div className="flex-1 min-w-0">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="font-medium text-white truncate flex-1 min-w-0">{d.name}</span>
                      <Chip tone={ok ? 'success' : err ? 'danger' : 'neutral'}>
                        {STATUS_LABEL[d.status] || d.status}
                      </Chip>
                    </div>

                    <div className="mt-2.5">
                      <ProgressBar value={d.progress} />
                    </div>

                    <div className="mt-2 flex items-center gap-x-4 gap-y-1 flex-wrap text-xs text-ink-400">
                      <span className="text-ink-200 font-medium">{d.progress.toFixed(1)}%</span>
                      <span>{fmtBytes(d.downloaded_size)} / {fmtBytes(d.total_size)}</span>
                      {d.download_speed > 0 && <span>↓ {fmtRate(d.download_speed)}</span>}
                      {d.upload_speed > 0 && <span>↑ {fmtRate(d.upload_speed)}</span>}
                      {fmtEta(d.eta_seconds) && <span>ETA {fmtEta(d.eta_seconds)}</span>}
                      <span>сиды {d.seeds} · пиры {d.leeches}</span>
                      <span>ratio {d.ratio.toFixed(2)}</span>
                    </div>
                  </div>

                  <div className="flex flex-col gap-2 shrink-0 items-end">
                    {d.status !== 'removed' && (
                    <div className="flex gap-1.5">
                      <Button variant="ghost" size="icon" onClick={() => d.hash && setFilesFor(d)} title="Файлы и выборочное скачивание">
                        <FiFolder size={15} />
                      </Button>
                      {isPaused ? (
                        <Button variant="ghost" size="icon" onClick={() => d.hash && action(d.hash, 'resume')} title="Возобновить">
                          <FiPlay size={15} />
                        </Button>
                      ) : (
                        <Button variant="ghost" size="icon" onClick={() => d.hash && action(d.hash, 'pause')} title="Пауза">
                          <FiPause size={15} />
                        </Button>
                      )}
                      {/* Only torrents added through Zef are deletable from
                          here — hand-added ones (an ISO, a seedbox sync)
                          stay untouchable in any deletion scenario. */}
                      {d.zef_added && (
                        <Button variant="danger" size="icon" onClick={() => setDeleteFor(d)} title="Удалить">
                          <FiTrash2 size={15} />
                        </Button>
                      )}
                    </div>
                    )}

                    {completed && !d.imported && (
                      <Button variant="primary" size="sm" onClick={() => d.hash && setImportFor(d)} disabled={!d.hash}>
                        <FiFile size={13} /> Импорт
                      </Button>
                    )}
                    {d.imported && (
                      <Chip tone="success"><FiCheckCircle size={11} /> импортировано</Chip>
                    )}
                    {!d.imported && d.import_state && (
                      <Chip tone="danger">{d.import_state}</Chip>
                    )}
                    {d.cleanup_state === 'deleted' && (
                      <Chip tone="neutral">источник удалён из qBittorrent</Chip>
                    )}
                    {d.cleanup_state !== 'deleted' && d.cleanup_after && (
                      <Chip tone="neutral">удалится {cleanupDate(d.cleanup_after)}</Chip>
                    )}
                    {d.zef_added && d.imported && d.cleanup_state !== 'deleted' && (
                      <Button variant="danger" size="sm" onClick={() => setCleanupFor(d)} title="Удалить торрент и скачанные файлы из qBittorrent">
                        <FiTrash2 size={13} /> Удалить с диска
                      </Button>
                    )}
                  </div>
                </div>
              </motion.div>
            )
          })}
        </div>
      )}

      <AddTorrentModal open={addOpen} onClose={() => setAddOpen(false)} onAdded={reload} />

      <UploadModal open={uploadOpen} onClose={() => setUploadOpen(false)} onUploaded={reload} />

      {filesFor?.hash && (
        <FilesModal
          open
          hash={filesFor.hash}
          name={filesFor.name}
          onClose={() => setFilesFor(null)}
          onChanged={reload}
        />
      )}

      {importFor?.hash && (
        <ImportReviewModal
          open
          hash={importFor.hash}
          name={importFor.name}
          onClose={() => setImportFor(null)}
          onImported={reload}
        />
      )}

      <ConfirmDialog
        open={!!deleteFor}
        title="Удалить загрузку"
        message={
          <div className="flex flex-col gap-3">
            <span>Удалить «{deleteFor?.name}» из очереди qBittorrent?</span>
            <label className="flex items-center gap-2.5 text-sm text-ink-300 cursor-pointer">
              <input type="checkbox" checked={deleteFiles} onChange={(e) => setDeleteFiles(e.target.checked)} className="accent-accent-400" />
              Также удалить скачанные файлы с диска
            </label>
          </div>
        }
        loading={deleting}
        onConfirm={confirmDelete}
        onClose={() => setDeleteFor(null)}
      />

      <ConfirmDialog
        open={!!cleanupFor}
        title="Удалить загрузку с диска"
        message={
          <span>
            Удалить «{cleanupFor?.name}» из qBittorrent вместе со скачанными файлами? В библиотеке
            Zef остаётся копия, раздача торрента прекратится.
          </span>
        }
        loading={cleaningUp}
        onConfirm={confirmCleanup}
        onClose={() => setCleanupFor(null)}
      />
    </motion.div>
  )
}

function StatCard({ label, value, icon, accent }: { label: string; value: string; icon: ReactNode; accent?: boolean }) {
  return (
    <div className={`glass rounded-2xl p-4 flex items-center gap-3 ${accent ? 'ring-1 ring-accent-500/20' : ''}`}>
      <div className={`w-10 h-10 rounded-xl grid place-items-center shrink-0 ${accent ? 'bg-accent-500/15 text-accent-300' : 'bg-white/5 text-ink-300'}`}>
        {icon}
      </div>
      <div className="min-w-0">
        <div className="text-lg font-bold text-white leading-none truncate">{value}</div>
        <div className="text-[11px] text-ink-400 mt-1">{label}</div>
      </div>
    </div>
  )
}
