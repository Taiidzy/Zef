import { useEffect, useRef, useState } from 'react'
import { FiCheckCircle, FiChevronDown, FiChevronRight, FiClock, FiPause, FiPlay, FiXCircle } from 'react-icons/fi'
import { api } from '../services/api'
import { useApi } from '../hooks/useApi'
import { Chip, EmptyState, ProgressBar, Spinner } from '../components/ui'
import type { ImportJob, VariantJob } from '../types'

const ACTIVE = ['queued', 'running', 'paused']

function statusTone(status: string): 'danger' | 'success' | 'neutral' | 'accent' {
  if (status === 'failed') return 'danger'
  if (status === 'completed') return 'success'
  if (status === 'cancelled') return 'neutral'
  return 'accent'
}

function fmtEta(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return ''
  const s = Math.round(seconds)
  if (s < 60) return `${s} сек`
  if (s < 3600) return `${Math.floor(s / 60)} мин`
  return `${Math.floor(s / 3600)} ч ${Math.floor((s % 3600) / 60)} мин`
}

function importPct(j: ImportJob): number {
  return j.total_files ? (j.files_done / j.total_files) * 100 : 0
}

type AnyJob = ImportJob | VariantJob

function jobProgress(j: AnyJob, isImport: boolean): number {
  return isImport ? importPct(j as ImportJob) : (j as VariantJob).progress * 100
}

export default function Tasks() {
  const imports = useApi<ImportJob[]>(() => api.get('/tasks'), [])
  const variants = useApi<VariantJob[]>(() => api.get('/variants/jobs'), [])

  // ETA: remember the last (time, progress) sample per running job. We only
  // refresh a baseline when progress actually advances, so a stable window
  // gives a defensible estimate.
  const lastSample = useRef<Record<string, { t: number; p: number }>>({})
  useEffect(() => {
    const now = Date.now()
    const next = { ...lastSample.current }
    const touch = (key: string, p: number, active: boolean) => {
      if (!active) { delete next[key]; return }
      const prev = next[key]
      if (!prev || Math.abs(p - prev.p) > 0.001 || now - prev.t > 5000) {
        next[key] = { t: now, p }
      }
    }
    for (const j of imports.data ?? []) touch('import:' + j.id, importPct(j) / 100, ACTIVE.includes(j.status))
    for (const j of variants.data ?? []) touch('variant:' + j.id, j.progress, ACTIVE.includes(j.status))
    lastSample.current = next
  }, [imports.data, variants.data])

  const etaFor = (kind: 'import' | 'variant', id: number, p: number): string => {
    const prev = lastSample.current[`${kind}:${id}`]
    if (!prev) return ''
    const dt = (Date.now() - prev.t) / 1000
    const dp = p - prev.p
    if (dt < 2 || dp <= 0.001) return ''
    const remaining = (1 - p) / (dp / dt)
    if (!Number.isFinite(remaining) || remaining <= 0 || remaining > 48 * 3600) return ''
    return fmtEta(remaining)
  }

  useEffect(() => {
    const refreshImports = () => { void imports.reload() }
    const events = new EventSource('/api/tasks/events')
    events.addEventListener('task', refreshImports)
    events.addEventListener('resync', refreshImports)
    events.addEventListener('ready', refreshImports)
    const poll = window.setInterval(() => {
      refreshImports()
      void variants.reload()
    }, 5000)
    return () => {
      events.removeEventListener('task', refreshImports)
      events.removeEventListener('resync', refreshImports)
      events.removeEventListener('ready', refreshImports)
      events.close()
      window.clearInterval(poll)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const control = async (kind: 'import' | 'variant', id: number, action: 'pause' | 'resume' | 'cancel') => {
    const base = kind === 'import' ? '/tasks' : '/variants/jobs'
    try { await api.post(`${base}/${id}/${action}`); if (kind === 'import') imports.reload(); else variants.reload() } catch { /* keep last state */ }
  }

  if (imports.loading) return <div className="p-8"><Spinner /></div>
  if (imports.error && !imports.data) return <div className="p-8 text-accent-400">{imports.error}</div>

  const importJobs = imports.data ?? []
  const variantJobs = variants.data ?? []
  const filmVariantJobs = variantJobs.filter((v) => v.media_type === 'film')
  const seriesVariantJobs = variantJobs.filter((v) => v.media_type === 'episode' && v.series_id)

  const seriesGroups = new Map<string, VariantJob[]>()
  for (const v of seriesVariantJobs) {
    const key = v.series_id || 'series'
    const arr = seriesGroups.get(key) ?? []
    arr.push(v)
    seriesGroups.set(key, arr)
  }

  const totalRows = importJobs.length + variantJobs.length

  return (
    <div className="max-w-5xl mx-auto px-4 sm:px-6 lg:px-8 py-6 pb-24">
      <div className="mb-7">
        <h1 className="text-3xl font-black text-white tracking-tight">Задачи</h1>
        <p className="text-sm text-ink-400 mt-1">Импорт, подготовка медиа и конвертация в меньшие качества. Статусы обновляются автоматически.</p>
      </div>

      {totalRows === 0 ? (
        <EmptyState icon={<FiClock />} title="Нет задач" hint="Здесь появятся импорт, обработка медиа и конвертация в меньшие качества." />
      ) : (
        <div className="space-y-4">
          {importJobs.length > 0 && (
            <section>
              <h2 className="text-sm font-semibold text-ink-300 uppercase tracking-widest mb-3">Импорт</h2>
              <div className="space-y-3">
                {importJobs.map((job) => (
                  <JobCard key={`import-${job.id}`} kind="import" job={job} isImport eta={etaFor('import', job.id, importPct(job) / 100)} onControl={control} />
                ))}
              </div>
            </section>
          )}

          {filmVariantJobs.length > 0 && (
            <section>
              <h2 className="text-sm font-semibold text-ink-300 uppercase tracking-widest mb-3">Конвертация · фильмы</h2>
              <div className="space-y-3">
                {filmVariantJobs.map((job) => (
                  <JobCard key={`variant-${job.id}`} kind="variant" job={job} isImport={false} eta={etaFor('variant', job.id, job.progress)} onControl={control} />
                ))}
              </div>
            </section>
          )}

          {seriesGroups.size > 0 && (
            <section>
              <h2 className="text-sm font-semibold text-ink-300 uppercase tracking-widest mb-3">Конвертация · сериалы</h2>
              <div className="space-y-3">
                {Array.from(seriesGroups.entries()).map(([seriesId, jobs]) => (
                  <SeriesGroup key={seriesId} jobs={jobs} etaFor={etaFor} onControl={control} />
                ))}
              </div>
            </section>
          )}
        </div>
      )}
    </div>
  )
}

function JobCard({ kind, job, isImport, eta, onControl }: {
  kind: 'import' | 'variant'
  job: AnyJob
  isImport: boolean
  eta: string
  onControl: (kind: 'import' | 'variant', id: number, action: 'pause' | 'resume' | 'cancel') => void
}) {
  const failed = job.status === 'failed' || job.status === 'cancelled'
  const done = job.status === 'completed'
  const active = ACTIVE.includes(job.status)
  const pct = jobProgress(job, isImport)

  return (
    <div className="glass rounded-2xl p-4">
      <div className="flex gap-3 items-start">
        <div className="mt-0.5">
          {failed ? <FiXCircle className="text-accent-400" /> : done ? <FiCheckCircle className="text-emerald-400" /> : <FiClock className="text-accent-300" />}
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex gap-2 items-center flex-wrap">
            <div className="font-medium text-white truncate">
              {isImport ? (job as ImportJob).download_name : `Конвертация в ${(job as VariantJob).height}p`}
            </div>
            {!isImport && <Chip tone="accent">конвертация</Chip>}
            <Chip tone={statusTone(job.status)}>{job.status}</Chip>
          </div>
          <div className="text-xs text-ink-400 mt-1">
            {isImport ? (job as ImportJob).phase || 'ожидание' : (job as VariantJob).phase || 'ожидание'}
            {isImport && (job as ImportJob).current_file ? ` · ${(job as ImportJob).current_file}` : ''}
          </div>
          {!failed && !done && (
            <div className="mt-3">
              <ProgressBar value={pct} />
              <div className="mt-1 text-[11px] text-ink-400 flex gap-3 flex-wrap">
                <span>{Math.round(pct)}%</span>
                {isImport && (
                  <span>{(job as ImportJob).files_done} из {(job as ImportJob).total_files || '…'} файлов</span>
                )}
                {eta && job.status === 'running' && <span>ETA ~ {eta}</span>}
              </div>
            </div>
          )}
          {job.error && <div className="mt-2 text-xs text-accent-400">{job.error}</div>}
        </div>
      </div>
      <div className="mt-3 flex gap-2">
        {job.status === 'running' && (
          <button className="btn btn-ghost text-xs" onClick={() => onControl(kind, job.id, 'pause')}><FiPause /> Пауза</button>
        )}
        {job.status === 'paused' && (
          <button className="btn btn-ghost text-xs" onClick={() => onControl(kind, job.id, 'resume')}><FiPlay /> Продолжить</button>
        )}
        {active && (
          <button className="btn btn-ghost text-xs text-accent-300" onClick={() => onControl(kind, job.id, 'cancel')}><FiXCircle /> Отменить</button>
        )}
      </div>
    </div>
  )
}

function SeriesGroup({ jobs, etaFor, onControl }: {
  jobs: VariantJob[]
  etaFor: (kind: 'variant', id: number, p: number) => string
  onControl: (kind: 'import' | 'variant', id: number, action: 'pause' | 'resume' | 'cancel') => void
}) {
  const [open, setOpen] = useState(false)

  const title = jobs.find((j) => j.series_title)?.series_title || 'Сериал'
  const totalWeight = jobs.reduce((a, j) => a + (j.duration_seconds ?? 1), 0)
  const weighted = jobs.reduce((a, j) => a + (j.duration_seconds ?? 1) * j.progress, 0)
  const overall = totalWeight > 0 ? (weighted / totalWeight) * 100 : 0
  const pending = jobs.filter((j) => ACTIVE.includes(j.status)).length

  const seasons = new Map<number, VariantJob[]>()
  for (const j of jobs) {
    const s = j.season_number ?? 1
    const arr = seasons.get(s) ?? []
    arr.push(j)
    seasons.set(s, arr)
  }
  const seasonKeys = Array.from(seasons.keys()).sort((a, b) => a - b)

  return (
    <div className="glass rounded-2xl p-4">
      <button className="w-full flex items-center gap-3 text-left" onClick={() => setOpen((o) => !o)}>
        {open ? <FiChevronDown className="text-accent-300 shrink-0" /> : <FiChevronRight className="text-ink-400 shrink-0" />}
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2 flex-wrap">
            <span className="font-medium text-white truncate">{title}</span>
            <Chip tone="accent">конвертация</Chip>
            <span className="text-xs text-ink-400">{jobs.length} серий</span>
          </div>
          <div className="mt-2">
            <ProgressBar value={overall} />
            <div className="mt-1 text-[11px] text-ink-400 flex gap-3 flex-wrap">
              <span>{Math.round(overall)}%</span>
              {pending > 0 && <span>активно: {pending}</span>}
            </div>
          </div>
        </div>
      </button>

      {open && (
        <div className="mt-4 space-y-2 border-t border-white/5 pt-3">
          {seasonKeys.map((season) => (
            <div key={season}>
              <div className="px-2.5 py-1 text-[10px] uppercase tracking-widest text-ink-400">Сезон {season}</div>
              <div className="space-y-2">
                {seasons.get(season)!.map((job) => (
                  <div key={job.id} className="rounded-xl bg-white/[0.03] px-3 py-2.5">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="text-[13px] text-white font-medium">
                        S{String(season).padStart(2, '0')}E{String(job.episode_number ?? 1).padStart(2, '0')}
                      </span>
                      <span className="text-xs text-ink-400">{job.height}p</span>
                      <Chip tone={statusTone(job.status)}>{job.status}</Chip>
                      <span className="ml-auto flex gap-1.5">
                        {job.status === 'running' && (
                          <button className="btn btn-ghost text-[11px] !h-7 !px-2" onClick={() => onControl('variant', job.id, 'pause')}><FiPause /></button>
                        )}
                        {job.status === 'paused' && (
                          <button className="btn btn-ghost text-[11px] !h-7 !px-2" onClick={() => onControl('variant', job.id, 'resume')}><FiPlay /></button>
                        )}
                        {ACTIVE.includes(job.status) && (
                          <button className="btn btn-ghost text-[11px] !h-7 !px-2 text-accent-300" onClick={() => onControl('variant', job.id, 'cancel')}><FiXCircle /></button>
                        )}
                      </span>
                    </div>
                    {!['completed', 'failed', 'cancelled'].includes(job.status) && (
                      <div className="mt-2">
                        <ProgressBar value={job.progress * 100} />
                        <div className="mt-1 text-[11px] text-ink-400 flex gap-3 flex-wrap">
                          <span>{Math.round(job.progress * 100)}%</span>
                          {etaFor('variant', job.id, job.progress) && job.status === 'running' && (
                            <span>ETA ~ {etaFor('variant', job.id, job.progress)}</span>
                          )}
                        </div>
                      </div>
                    )}
                    {job.error && <div className="mt-1.5 text-xs text-accent-400">{job.error}</div>}
                  </div>
                ))}
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  )
}
