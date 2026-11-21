import { useState } from 'react'
import { FiRefreshCw, FiSettings } from 'react-icons/fi'
import { api, ApiError } from '../../services/api'
import { useApi } from '../../hooks/useApi'
import type { MediaVariant } from '../../types'
import { Button, Chip, Modal, ModalFooter, ModalHeader, Spinner } from '../ui'
import { useNavigate } from 'react-router-dom'

type Props = {
  open: boolean
  mediaType: 'film' | 'episode' | 'series'
  mediaId: string
  onClose: () => void
}

const CANDIDATES = [1080, 720, 480, 360]

export default function ConvertModal({ open, mediaType, mediaId, onClose }: Props) {
  const navigate = useNavigate()
  const isSeries = mediaType === 'series'
  const variants = useApi<MediaVariant[]>(
    () => (isSeries ? Promise.resolve([]) : api.get(`/variants/${mediaType}/${mediaId}`)),
    [open, mediaType, mediaId],
  )
  const [target, setTarget] = useState<number | null>(null)
  const [busy, setBusy] = useState(false)
  const [msg, setMsg] = useState('')
  const [err, setErr] = useState('')

  const current = variants.data ?? []
  const have = new Set(current.map((v) => v.height))
  const maxHeight = isSeries ? Number.POSITIVE_INFINITY : Math.max(0, ...current.map((v) => v.height ?? 0))
  const available = CANDIDATES.filter((h) => h < maxHeight && !have.has(h))

  const submit = async () => {
    if (!target) return
    setBusy(true)
    setMsg('')
    setErr('')
    try {
      if (isSeries) {
        const r = await api.post<{ created: number }>(`/variants/series/${mediaId}`, { height: target })
        setMsg(`Запущена конвертация ${r.created} серий в ${target}p. Прогресс — на странице «Задачи».`)
      } else {
        await api.post(`/variants/${mediaType}/${mediaId}`, { height: target })
        setMsg(`Конвертация в ${target}p запущена. Прогресс — на странице «Задачи».`)
        variants.reload()
      }
      setTarget(null)
    } catch (e) {
      setErr(e instanceof ApiError ? e.message : 'Не удалось запустить конвертацию')
    } finally {
      setBusy(false)
    }
  }

  return (
    <Modal open={open} onClose={onClose} size="max-w-lg">
      <ModalHeader
        title={isSeries ? 'Конвертировать сериал в меньшие качества' : 'Конвертировать в меньшие качества'}
        subtitle={isSeries ? 'Создаёт вариант разрешения для каждой серии. Оригиналы не изменяются.' : 'Создаёт дополнительный вариант разрешения в HLS-пакете. Оригинал не изменяется.'}
        onClose={onClose}
      />

      <div className="flex-1 overflow-y-auto p-5 space-y-4">
        {!isSeries && variants.loading ? (
          <div className="flex justify-center py-8"><Spinner /></div>
        ) : (
          <>
            {!isSeries && (
              <div>
                <div className="text-sm font-semibold text-white mb-2">Доступные варианты</div>
                <div className="flex flex-wrap gap-2">
                  {current.length === 0 && <div className="text-xs text-ink-400">Данные о вариантах недоступны.</div>}
                  {current.map((v) => (
                    <Chip key={v.dir} tone={v.is_original ? 'accent' : 'success'}>
                      {v.label} {v.height ? `· ${v.height}p` : ''}
                    </Chip>
                  ))}
                </div>
              </div>
            )}

            {available.length > 0 ? (
              <div>
                <div className="text-sm font-semibold text-white mb-2">
                  {isSeries ? 'Создать вариант для всех серий' : 'Создать вариант'}
                </div>
                <div className="flex flex-wrap gap-2">
                  {available.map((h) => (
                    <button
                      key={h}
                      onClick={() => setTarget(h)}
                      className={`px-4 py-2 rounded-xl text-sm font-medium border transition-all ${
                        target === h ? 'glass-strong text-white border-accent-500/40' : 'text-ink-200 border-white/5 hover:bg-white/5'
                      }`}
                    >
                      {h}p
                    </button>
                  ))}
                </div>
              </div>
            ) : (
              <div className="text-xs text-ink-500">
                Нет разрешений ниже исходного, которые можно было бы создать (либо все уже созданы).
              </div>
            )}
          </>
        )}

        {msg && <div className="text-sm text-emerald-400">{msg}</div>}
        {err && <div className="text-sm text-accent-400">{err}</div>}
      </div>

      <ModalFooter>
        <Button variant="ghost" onClick={() => { variants.reload(); setErr(''); setMsg('') }}>
          <FiRefreshCw size={15} /> Обновить
        </Button>
        <Button variant="ghost" onClick={() => { onClose(); navigate('/tasks') }}>
          <FiSettings size={15} /> К задачам
        </Button>
        <Button variant="primary" onClick={submit} loading={busy} disabled={!target}>
          Запустить
        </Button>
      </ModalFooter>
    </Modal>
  )
}
