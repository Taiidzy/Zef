import { useCallback, useRef, useState } from 'react'
import { FiFile, FiUpload, FiX } from 'react-icons/fi'
import { api, ApiError, getCsrf } from '../../services/api'
import { Button, Chip, Modal, ModalFooter, ModalHeader, ProgressBar } from '../ui'
import { fmtBytes } from '../../services/format'

type FileOpts = {
  kind: 'auto' | 'film' | 'series'
  title: string
  season: string
  episode: string
}

type UploadItem = {
  file: File
  opts: FileOpts
  status: 'pending' | 'uploading' | 'assembling' | 'done' | 'error'
  progress: number // 0..1 for the transfer stage
  error?: string
}

type UploadFilesProps = {
  open: boolean
  onClose: () => void
  onUploaded: () => void
}

/** Per-file active upload session (returned by the backend `create`). */
type CreatedSession = {
  id: string
  chunk_size: number
  chunks_total: number
}

export default function UploadModal({ open, onClose, onUploaded }: UploadFilesProps) {
  const [items, setItems] = useState<UploadItem[]>([])
  const [busy, setBusy] = useState(false)
  const [dragOver, setDragOver] = useState(false)
  const [globalError, setGlobalError] = useState('')
  const inputRef = useRef<HTMLInputElement>(null)
  const runningRef = useRef(false)

  const reset = () => {
    setItems([])
    setBusy(false)
    setGlobalError('')
  }

  const close = () => {
    if (busy) return
    reset()
    onClose()
  }

  const addFiles = useCallback((list: FileList | null, { merge = false } = {}) => {
    if (!list || !list.length) return
    const fresh = Array.from(list).map<UploadItem>((file) => ({
      file,
      opts: { kind: 'auto', title: '', season: '', episode: '' },
      status: 'pending',
      progress: 0,
    }))
    setItems((prev) => (merge ? [...prev, ...fresh] : fresh))
    setGlobalError('')
  }, [])

  const updateOpts = (i: number, patch: Partial<FileOpts>) => {
    setItems((prev) => prev.map((it, idx) => (idx === i ? { ...it, opts: { ...it.opts, ...patch } } : it)))
  }

  const removeItem = (i: number) => {
    if (busy) return
    setItems((prev) => prev.filter((_, idx) => idx !== i))
  }

  /** Build the server-side filename. For series with explicit season/episode
   *  the SxxEyy token is embedded so the existing importer groups it into the
   *  right season/episode without any new backend logic. */
  const resolveFilename = (it: UploadItem) => {
    const { opts, file } = it
    const ext = file.name.lastIndexOf('.') >= 0 ? file.name.slice(file.name.lastIndexOf('.')) : ''
    if (opts.kind === 'series') {
      const base = (opts.title.trim() || file.name.replace(/\.\w+$/, '')).trim()
      const se = opts.season ? `S${String(opts.season).padStart(2, '0')}` : ''
      const ep = opts.episode ? `E${String(opts.episode).padStart(2, '0')}` : ''
      const marker = [se, ep].filter(Boolean).join('')
      if (marker) return `${base} ${marker}${ext}`
    }
    return file.name
  }

  const uploadOne = async (it: UploadItem, index: number): Promise<void> => {
    const filename = resolveFilename(it)
    let created: CreatedSession
    try {
      created = await api.post<CreatedSession>('/uploads', {
        filename,
        total_size: it.file.size,
        kind: it.opts.kind === 'auto' ? undefined : it.opts.kind,
        title: it.opts.title.trim() || undefined,
      })
    } catch (e) {
      throw new Error(e instanceof ApiError ? e.message : 'Не удалось начать загрузку')
    }

    const { id, chunk_size } = created
    const n = Math.max(1, Math.ceil(it.file.size / chunk_size))
    for (let i = 0; i < n; i++) {
      const start = i * chunk_size
      const end = Math.min(it.file.size, start + chunk_size)
      const blob = it.file.slice(start, end)
      setItems((prev) => prev.map((p, idx) => (idx === index ? { ...p, progress: (i + 1) / n } : p)))
      const res = await fetch(`/api/uploads/${id}/chunks/${i}`, {
        method: 'PUT',
        headers: { 'X-CSRF-Token': getCsrf() },
        body: blob,
        credentials: 'same-origin',
      })
      if (!res.ok) {
        let msg = `Ошибка передачи чанка ${i + 1}/${n}`
        try {
          const j = await res.json()
          if (j && j.error) msg = String(j.error)
        } catch { /* ignore */ }
        throw new Error(msg)
      }
    }

    setItems((prev) => prev.map((p, idx) => (idx === index ? { ...p, status: 'assembling' } : p)))
    try {
      await api.post(`/uploads/${id}/complete`)
    } catch (e) {
      throw new Error(e instanceof ApiError ? e.message : 'Не удалось завершить загрузку')
    }
  }

  const start = async () => {
    const pending = items.filter((it) => it.status === 'pending')
    if (!pending.length || runningRef.current) return
    runningRef.current = true
    setBusy(true)
    setGlobalError('')
    try {
      // Counted locally: `items` in this closure is the pre-loop snapshot,
      // so re-reading state here would always report "0 done" and show a
      // false "some files failed" error after a fully successful upload.
      let ok = 0
      let failed = 0
      for (let i = 0; i < items.length; i++) {
        const it = items[i]
        if (it.status !== 'pending') continue
        setItems((prev) => prev.map((p, idx) => (idx === i ? { ...p, status: 'uploading', error: undefined } : p)))
        try {
          await uploadOne(it, i)
          ok++
          setItems((prev) => prev.map((p, idx) => (idx === i ? { ...p, status: 'done', progress: 1 } : p)))
        } catch (e) {
          failed++
          setItems((prev) => prev.map((p, idx) => (idx === i ? { ...p, status: 'error', error: e instanceof Error ? e.message : 'Ошибка загрузки' } : p)))
        }
      }
      setGlobalError(failed > 0 ? `Не удалось загрузить: ${failed} из ${ok + failed}` : '')
      if (ok > 0) onUploaded()
    } finally {
      runningRef.current = false
      setBusy(false)
    }
  }

  const hasPending = items.some((it) => it.status === 'pending')
  const allDone = items.length > 0 && items.every((it) => it.status === 'done')

  return (
    <Modal open={open} onClose={close} size="max-w-2xl">
      <ModalHeader
        title="Загрузка с устройства"
        subtitle="Файлы загружаются напрямую на сервер, минуя торрент. После загрузки они уходят в общий пайплайн подготовки HLS."
        onClose={close}
      />

      <div className="flex-1 overflow-y-auto p-5 flex flex-col gap-4">
        {/* Drop zone + file picker */}
        <div
          onDragOver={(e) => { e.preventDefault(); setDragOver(true) }}
          onDragLeave={() => setDragOver(false)}
          onDrop={(e) => { e.preventDefault(); setDragOver(false); addFiles(e.dataTransfer.files, { merge: true }) }}
          onClick={() => inputRef.current?.click()}
          className={`cursor-pointer rounded-2xl border-2 border-dashed px-6 py-8 text-center transition-colors ${dragOver ? 'border-accent-400 bg-accent-500/10' : 'border-white/10 hover:border-white/20 hover:bg-white/[0.02]'}`}
        >
          <input
            ref={inputRef}
            type="file"
            multiple
            className="hidden"
            onChange={(e) => { addFiles(e.target.files); e.target.value = '' }}
          />
          <div className="w-12 h-12 mx-auto rounded-2xl bg-accent-500/15 text-accent-300 grid place-items-center mb-3">
            <FiUpload size={22} />
          </div>
          <div className="text-sm font-medium text-white">Перетащите файлы сюда</div>
          <div className="text-xs text-ink-400 mt-1">или нажмите, чтобы выбрать. Поддерживается несколько файлов.</div>
        </div>

        {globalError && <div className="text-xs text-accent-400">{globalError}</div>}

        {items.length === 0 && !busy && (
          <div className="text-xs text-ink-500 text-center py-2">
            Видеофайлы (MP4, MKV, AVI, и др.) — фильмы или сериалы. Сериалы импортируются в структуру «сезон → серия».
          </div>
        )}

        {/* File list */}
        {items.length > 0 && (
          <ul className="flex flex-col gap-3">
            {items.map((it, i) => (
              <li key={`${it.file.name}-${it.file.size}-${i}`} className="glass rounded-2xl p-3.5">
                <div className="flex items-start gap-3">
                  <div className={`w-9 h-9 rounded-lg grid place-items-center shrink-0 ${it.status === 'error' ? 'bg-accent-500/15 text-accent-400' : it.status === 'done' ? 'bg-emerald-500/15 text-emerald-400' : 'bg-white/5 text-ink-300'}`}>
                    {it.status === 'done' ? <FiUpload size={16} /> : <FiFile size={16} />}
                  </div>
                  <div className="flex-1 min-w-0">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="text-sm font-medium text-white truncate">{it.file.name}</span>
                      <span className="text-xs text-ink-500">{fmtBytes(it.file.size)}</span>
                      {it.status === 'error' && <Chip tone="danger">ошибка</Chip>}
                      {it.status === 'done' && <Chip tone="success">отправлен</Chip>}
                      {it.status === 'assembling' && <Chip tone="accent">обработка</Chip>}
                    </div>

                    {it.status === 'uploading' && (
                      <div className="mt-2">
                        <ProgressBar value={it.progress * 100} />
                        <div className="mt-1 text-[11px] text-ink-400">{Math.round(it.progress * 100)}%</div>
                      </div>
                    )}

                    {it.status === 'error' && it.error && (
                      <div className="mt-1.5 text-xs text-accent-400">{it.error}</div>
                    )}

                    {it.status === 'pending' && (
                      <div className="mt-2.5 grid grid-cols-2 sm:grid-cols-4 gap-2">
                        <label className="flex flex-col gap-1">
                          <span className="text-[10px] uppercase tracking-widest text-ink-500">Тип</span>
                          <select
                            className="field !h-8 text-xs !py-0"
                            value={it.opts.kind}
                            onChange={(e) => updateOpts(i, { kind: e.target.value as FileOpts['kind'] })}
                          >
                            <option value="auto">Авто</option>
                            <option value="film">Фильм</option>
                            <option value="series">Сериал</option>
                          </select>
                        </label>
                        <label className="flex flex-col gap-1">
                          <span className="text-[10px] uppercase tracking-widest text-ink-500">Название</span>
                          <input
                            className="field !h-8 text-xs !py-0"
                            value={it.opts.title}
                            placeholder="Опционально"
                            onChange={(e) => updateOpts(i, { title: e.target.value })}
                          />
                        </label>
                        <label className="flex flex-col gap-1">
                          <span className="text-[10px] uppercase tracking-widest text-ink-500">Сезон</span>
                          <input
                            className="field !h-8 text-xs !py-0"
                            type="number"
                            min={1}
                            value={it.opts.season}
                            disabled={it.opts.kind === 'film'}
                            placeholder="1"
                            onChange={(e) => updateOpts(i, { season: e.target.value })}
                          />
                        </label>
                        <label className="flex flex-col gap-1">
                          <span className="text-[10px] uppercase tracking-widest text-ink-500">Серия</span>
                          <input
                            className="field !h-8 text-xs !py-0"
                            type="number"
                            min={1}
                            value={it.opts.episode}
                            disabled={it.opts.kind === 'film'}
                            placeholder="1"
                            onChange={(e) => updateOpts(i, { episode: e.target.value })}
                          />
                        </label>
                      </div>
                    )}
                  </div>
                  {!busy && it.status === 'pending' && (
                    <button onClick={() => removeItem(i)} className="text-ink-500 hover:text-white transition-colors shrink-0" aria-label="Убрать файл">
                      <FiX size={17} />
                    </button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>

      <ModalFooter>
        <Button variant="ghost" onClick={close} disabled={busy}>Отмена</Button>
        <Button variant="primary" onClick={start} loading={busy} disabled={!hasPending && !allDone}>
          {busy ? 'Загрузка…' : allDone ? 'Готово' : 'Загрузить'}
        </Button>
      </ModalFooter>
    </Modal>
  )
}
