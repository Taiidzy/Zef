import { useRef, useState, type FormEvent } from 'react'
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
          <input
            ref={fileRef}
            type="file"
            accept=".torrent"
            className="hidden"
            onChange={(e) => e.target.files?.[0] && uploadFile(e.target.files[0])}
          />
        </div>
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
