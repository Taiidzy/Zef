import { useEffect, useRef, useState } from 'react'
import { FiUpload } from 'react-icons/fi'
import { api } from '../../services/api'
import type { ImportOutcome, ImportPreview } from '../../types'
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
  const [description, setDescription] = useState('')
  const [kind, setKind] = useState<'auto' | 'film' | 'series'>('auto')
  const [loading, setLoading] = useState(false)
  const [importing, setImporting] = useState(false)
  const [error, setError] = useState('')
  const [posterFile, setPosterFile] = useState<File | null>(null)
  const [posterPreview, setPosterPreview] = useState<string | null>(null)
  const fileRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    if (!open) return
    setPreview(null)
    setLoading(true)
    setError('')
    setKind('auto')
    setDescription('')
    setPosterFile(null)
    setPosterPreview(null)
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

  const onFile = (f: File | undefined) => {
    if (!f) return
    setPosterFile(f)
    setPosterPreview(URL.createObjectURL(f))
  }

  const confirm = async () => {
    setImporting(true)
    setError('')
    try {
      // Send the title only when the user edited it: an untouched suggestion
      // lets the backend derive a proper title per file (movie packs) or from
      // the show folder instead of applying one label to everything.
      const edited = preview != null && title.trim() !== preview.suggested_title.trim()
      const outcome = await api.post<ImportOutcome>(`/downloads/${hash}/import`, {
        kind: kind === 'auto' ? undefined : kind,
        title: edited && title.trim() ? title.trim() : undefined,
        description: description.trim() ? description.trim() : undefined,
      })

      // Attach the chosen poster to everything that was just imported, reusing
      // the same endpoint the library editor uses.
      if (posterFile) {
        const ids = [...outcome.film_ids, ...outcome.series_ids]
        for (const id of ids) {
          const mediaType = outcome.film_ids.includes(id) ? 'films' : 'serials'
          const fd = new FormData()
          fd.append('poster', posterFile)
          await api.post(`/${mediaType}/${id}/poster`, fd)
        }
      }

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
