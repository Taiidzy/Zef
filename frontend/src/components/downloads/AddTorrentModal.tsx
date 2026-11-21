import { useRef, useState, type DragEvent, type FormEvent } from 'react'
import { FiLink, FiUpload } from 'react-icons/fi'
import { api } from '../../services/api'
import { Button, Modal, ModalFooter, ModalHeader, Spinner } from '../ui'

export default function AddTorrentModal({
  open,
  onClose,
  onAdded,
}: {
  open: boolean
  onClose: () => void
  onAdded: () => void
}) {
  const [urls, setUrls] = useState('')
  const [adding, setAdding] = useState(false)
  const [error, setError] = useState('')
  const fileRef = useRef<HTMLInputElement>(null)
  const mediaRef = useRef<HTMLInputElement>(null)
  const [uploadProgress, setUploadProgress] = useState<string>('')
  const [mediaFiles, setMediaFiles] = useState<File[]>([])
  const [mediaKind, setMediaKind] = useState<'film' | 'series'>('film')
  const [mediaTitle, setMediaTitle] = useState('')

  const selectMedia = (list: FileList | File[]) => {
    const selected = Array.from(list)
    if (!selected.length) return
    setMediaFiles(selected)
    // A multi-file pick is not silently made into a series: it merely makes
    // the explicit series option convenient to select.
    setMediaKind(selected.length > 1 ? 'series' : 'film')
    setMediaTitle(selected[0]?.name.replace(/\.[^.]+$/, '') || '')
    setError('')
  }

  const dropMedia = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault()
    if (!adding) selectMedia(event.dataTransfer.files)
  }

  const addMagnets = async (e: FormEvent) => {
    e.preventDefault()
    const list = urls
      .split('\n')
      .map((s) => s.trim())
      .filter(Boolean)
    if (!list.length) return
    setError('')
    setAdding(true)
    try {
      await api.post('/downloads', { urls: list })
      setUrls('')
      onAdded()
      onClose()
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Ошибка добавления')
    } finally {
      setAdding(false)
    }
  }

  const uploadFile = async (file: File) => {
    const fd = new FormData()
    fd.append('file', file)
    setError('')
    setAdding(true)
    try {
      await api.post('/downloads/file', fd)
      onAdded()
      onClose()
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Ошибка загрузки файла')
    } finally {
      setAdding(false)
      if (fileRef.current) fileRef.current.value = ''
    }
  }

  const uploadMedia = async (files: File[]) => {
    setError('')
    setAdding(true)
    try {
      for (let n = 0; n < files.length; n++) {
        const file = files[n]
        setUploadProgress(`${file.name}: создание сессии (${n + 1}/${files.length})`)
        const session = await api.post<{ id: string; chunk_size: number; required_bytes: number; available_bytes: number }>('/uploads', {
          filename: file.name,
          total_size: file.size,
          kind: mediaKind,
          title: mediaTitle.trim() || undefined,
        })
        if (session.available_bytes < session.required_bytes) {
          throw new Error('На сервере недостаточно свободного места для безопасной загрузки')
        }
        const chunks = Math.ceil(file.size / session.chunk_size)
        for (let i = 0; i < chunks; i++) {
          const start = i * session.chunk_size
          setUploadProgress(`${file.name}: ${Math.round((start / file.size) * 100)}%`)
          await api.put(`/uploads/${session.id}/chunks/${i}`, file.slice(start, Math.min(start + session.chunk_size, file.size)))
        }
        setUploadProgress(`${file.name}: подготовка импорта`)
        await api.post(`/uploads/${session.id}/complete`)
      }
      onAdded()
      onClose()
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Ошибка загрузки медиа')
    } finally {
      setAdding(false)
      setUploadProgress('')
      if (mediaRef.current) mediaRef.current.value = ''
      setMediaFiles([])
    }
  }

  return (
    <Modal open={open} onClose={onClose} size="max-w-lg">
      <ModalHeader
        title="Добавить загрузку"
        subtitle="Magnet-ссылки или torrent-файлы (по одной на строку)"
        onClose={onClose}
      />
      <form onSubmit={addMagnets} className="flex flex-col gap-4 p-6">
        <textarea
          className="field min-h-[110px] resize-y"
          placeholder="magnet:?xt=urn:btih:…"
          value={urls}
          onChange={(e) => setUrls(e.target.value)}
          aria-label="Magnet-ссылки"
        />
        <div className="flex flex-wrap items-center gap-3">
          <Button type="submit" variant="primary" disabled={adding || !urls.trim()}>
            {adding ? <Spinner size={16} /> : <FiLink size={16} />}
            Добавить
          </Button>
          <Button type="button" variant="ghost" onClick={() => fileRef.current?.click()}>
            <FiUpload size={15} /> Torrent-файл
          </Button>
          <Button type="button" variant="ghost" disabled={adding} onClick={() => mediaRef.current?.click()}>
            <FiUpload size={15} /> Видео с устройства
          </Button>
          <input
            ref={fileRef}
            type="file"
            accept=".torrent"
            className="hidden"
            onChange={(e) => e.target.files?.[0] && uploadFile(e.target.files[0])}
          />
          <input
            ref={mediaRef}
            type="file"
            multiple
            accept="video/*,.mkv,.mp4,.m4v,.avi,.mov,.webm,.ts,.m2ts"
            className="hidden"
            onChange={(e) => e.target.files?.length && selectMedia(e.target.files)}
          />
        </div>
        <div
          role="button"
          tabIndex={0}
          onClick={() => !adding && mediaRef.current?.click()}
          onKeyDown={(e) => { if ((e.key === 'Enter' || e.key === ' ') && !adding) mediaRef.current?.click() }}
          onDragOver={(e) => e.preventDefault()}
          onDrop={dropMedia}
          className="rounded-xl border border-dashed border-white/20 bg-white/[0.025] px-4 py-5 text-center text-sm text-ink-300 cursor-pointer hover:border-accent-400/60"
          aria-label="Перетащите видеофайлы сюда"
        >
          Перетащите видеофайлы сюда или выберите через системный диалог
        </div>
        {mediaFiles.length > 0 && <div className="rounded-xl bg-white/[0.03] p-3 space-y-3">
          <div className="text-xs text-ink-300">Выбрано файлов: {mediaFiles.length}</div>
          <div className="flex gap-2" role="radiogroup" aria-label="Тип импорта">
            <Button type="button" variant={mediaKind === 'film' ? 'primary' : 'ghost'} onClick={() => setMediaKind('film')}>Отдельный фильм</Button>
            <Button type="button" variant={mediaKind === 'series' ? 'primary' : 'ghost'} onClick={() => setMediaKind('series')}>Сериал</Button>
          </div>
          <input className="field w-full" value={mediaTitle} onChange={(e) => setMediaTitle(e.target.value)} placeholder={mediaKind === 'series' ? 'Название сериала' : 'Название фильма'} aria-label="Название медиа" />
          <div className="max-h-24 overflow-auto text-xs text-ink-400 space-y-1">{mediaFiles.map((f) => <div key={`${f.name}-${f.lastModified}`} className="truncate">{f.name} · {(f.size / 1024 / 1024).toFixed(1)} MiB</div>)}</div>
          <Button type="button" variant="primary" disabled={adding} onClick={() => uploadMedia(mediaFiles)}>{adding ? <Spinner size={16} /> : <FiUpload size={16} />} Начать загрузку</Button>
        </div>}
        {uploadProgress && <div className="text-sm text-ink-300">{uploadProgress}</div>}
        {error && (
          <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-3.5 py-2.5">
            {error}
          </div>
        )}
      </form>
      <ModalFooter>
        <Button variant="ghost" onClick={onClose}>Отмена</Button>
      </ModalFooter>
    </Modal>
  )
}
