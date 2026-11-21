import { useEffect, useState } from 'react'
import { api } from '../../services/api'
import type { ImportPreview } from '../../types'
import { Button, Modal, ModalFooter, ModalHeader, Spinner } from '../ui'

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
  const [kind, setKind] = useState<'auto' | 'film' | 'series'>('auto')
  const [loading, setLoading] = useState(false)
  const [importing, setImporting] = useState(false)
  const [error, setError] = useState('')

  useEffect(() => {
    if (!open) return
    setPreview(null)
    setLoading(true)
    setError('')
    setKind('auto')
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

  const confirm = async () => {
    setImporting(true)
    setError('')
    try
      {
      // Send the title only when the user edited it: an untouched suggestion
      // lets the backend derive a proper title per file (movie packs) or from
      // the show folder instead of applying one label to everything.
      const edited = preview != null && title.trim() !== preview.suggested_title.trim()
      await api.post(`/downloads/${hash}/import`, {
        kind: kind === 'auto' ? undefined : kind,
        title: edited && title.trim() ? title.trim() : undefined,
      })
      onImported()
      onClose()
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Ошибка импорта')
    } finally {
      setImporting(false)
    }
  }

  return (
    <Modal open={open} onClose={onClose} size="max-w-2xl">
      <ModalHeader
        title="Проверка импорта"
        subtitle={name}
        onClose={onClose}
      />
      <div className="p-5 flex flex-col gap-4 min-h-0 flex-1">
        {loading ? (
          <div className="flex justify-center py-14"><Spinner size={28} /></div>
        ) : error && !preview ? (
          <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-3.5 py-2.5">{error}</div>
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

            <div className="overflow-y-auto rounded-xl bg-black/20 divide-y divide-white/5 max-h-[40vh]">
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

        {error && preview && (
          <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-3.5 py-2.5">{error}</div>
        )}
      </div>
      <ModalFooter>
        <Button variant="ghost" onClick={onClose}>Отмена</Button>
        <Button variant="primary" onClick={confirm} loading={importing} disabled={loading || !preview}>
          Подтвердить импорт
        </Button>
      </ModalFooter>
    </Modal>
  )
}
