import { useRef, useState } from 'react'
import { FiSave, FiUpload } from 'react-icons/fi'
import { api } from '../../services/api'
import { Button, Modal, ModalFooter, ModalHeader } from '../ui'

export interface EditMediaInit {
  title: string
  description: string
  year: number | null
  posterUrl: string | null
  /** Only used for films; series leave this unset. */
  backdropUrl?: string | null
}

export default function EditMediaModal({
  open,
  mediaType,
  id,
  initial,
  onClose,
  onSaved,
}: {
  open: boolean
  mediaType: 'film' | 'series'
  id: string
  initial: EditMediaInit
  onClose: () => void
  onSaved: () => void
}) {
  const [title, setTitle] = useState(initial.title)
  const [description, setDescription] = useState(initial.description)
  const [year, setYear] = useState(initial.year ? String(initial.year) : '')
  const [poster, setPoster] = useState<string | null>(initial.posterUrl)
  const [posterFile, setPosterFile] = useState<File | null>(null)
  const [backdrop, setBackdrop] = useState<string | null>(initial.backdropUrl ?? null)
  const [backdropFile, setBackdropFile] = useState<File | null>(null)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState('')
  const fileRef = useRef<HTMLInputElement>(null)
  const backdropRef = useRef<HTMLInputElement>(null)

  const save = async () => {
    setError('')
    setSaving(true)
    try {
      await api.patch(`/${mediaType}s/${id}`, {
        title: title.trim() || undefined,
        description: description.trim() || null,
        year: year ? Number(year) : undefined,
      })
      if (posterFile) {
        const fd = new FormData()
        fd.append('poster', posterFile)
        await api.post(`/${mediaType}s/${id}/poster`, fd)
      }
      if (mediaType === 'film' && backdropFile) {
        const fd = new FormData()
        fd.append('backdrop', backdropFile)
        await api.post(`/films/${id}/backdrop`, fd)
      }
      onSaved()
      onClose()
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Ошибка сохранения')
    } finally {
      setSaving(false)
    }
  }

  const onFile = (f: File | undefined) => {
    if (!f) return
    setPosterFile(f)
    setPoster(URL.createObjectURL(f))
  }

  const onBackdropFile = (f: File | undefined) => {
    if (!f) return
    setBackdropFile(f)
    setBackdrop(URL.createObjectURL(f))
  }

  return (
    <Modal open={open} onClose={onClose}>
      <ModalHeader title="Редактировать" onClose={onClose} />
      <div className="flex flex-col gap-5 p-6 overflow-y-auto">
        <div className="flex gap-5">
          <button
            type="button"
            onClick={() => fileRef.current?.click()}
            className="w-28 h-40 rounded-xl overflow-hidden bg-ink-800 border border-white/10 shrink-0 grid place-items-center hover:border-accent-500/40 transition-colors"
          >
            {poster ? (
              <img src={poster} alt="poster" className="w-full h-full object-cover" />
            ) : (
              <span className="flex flex-col items-center gap-2 text-ink-400 text-xs">
                <FiUpload size={20} />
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
          <div className="flex flex-col gap-4 flex-1">
            <div>
              <label className="field-label">Название</label>
              <input className="field" value={title} onChange={(e) => setTitle(e.target.value)} />
            </div>
            <div>
              <label className="field-label">Год</label>
              <input
                className="field"
                type="number"
                placeholder="2025"
                value={year}
                onChange={(e) => setYear(e.target.value)}
              />
            </div>
          </div>
        </div>

        {mediaType === 'film' && (
          <div className="rounded-xl bg-black/20 border border-white/10 p-3">
            <button
              type="button"
              onClick={() => backdropRef.current?.click()}
              className="w-full h-24 rounded-lg overflow-hidden bg-ink-800 border border-white/10 grid place-items-center hover:border-accent-500/40 transition-colors"
            >
              {backdrop ? (
                <img src={backdrop} alt="banner" className="w-full h-full object-cover" />
              ) : (
                <span className="flex items-center gap-2 text-ink-400 text-xs">
                  <FiUpload size={16} />
                  Банер (широкий фон)
                </span>
              )}
            </button>
            <input
              ref={backdropRef}
              type="file"
              accept="image/*"
              className="hidden"
              onChange={(e) => onBackdropFile(e.target.files?.[0])}
            />
            <p className="text-[11px] text-ink-500 mt-2">
              Используется как фон шапки. Не задан — будет показан постер (растянутый).
            </p>
          </div>
        )}

        <div>
          <label className="field-label">Описание</label>
          <textarea className="field min-h-[90px] resize-y" value={description} onChange={(e) => setDescription(e.target.value)} />
        </div>

        {error && (
          <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-3.5 py-2.5">
            {error}
          </div>
        )}
      </div>
      <ModalFooter>
        <Button variant="ghost" onClick={onClose}>Отмена</Button>
        <Button variant="primary" loading={saving} onClick={save}>
          <FiSave size={15} /> Сохранить
        </Button>
      </ModalFooter>
    </Modal>
  )
}
