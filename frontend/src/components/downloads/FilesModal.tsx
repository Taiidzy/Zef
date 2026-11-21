import { useEffect, useMemo, useState } from 'react'
import { api } from '../../services/api'
import type { TorrentFile } from '../../types'
import { Button, Modal, ModalFooter, ModalHeader, Spinner } from '../ui'
import { fmtBytes } from '../../services/format'

export default function FilesModal({
  open,
  hash,
  name,
  onClose,
  onChanged,
}: {
  open: boolean
  hash: string
  name: string
  onClose: () => void
  onChanged: () => void
}) {
  const [files, setFiles] = useState<TorrentFile[]>([])
  const [loaded, setLoaded] = useState(false)
  const [selected, setSelected] = useState<Set<number>>(new Set())
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState('')

  /* eslint-disable react/set-state-in-effect */
  useEffect(() => {
    if (!open) return
    setLoaded(false)
    setError('')
    setSelected(new Set())
    api
      .get<TorrentFile[]>(`/downloads/${hash}/files`)
      .then((f) => {
        setFiles(f)
        setSelected(new Set(f.filter((x) => x.priority !== 0).map((x) => x.index)))
      })
      .catch((e) => setError(e instanceof Error ? e.message : 'Не удалось получить файлы'))
      .finally(() => setLoaded(true))
  }, [open, hash])
  /* eslint-enable react/set-state-in-effect */

  const totalSize = useMemo(() => files.reduce((a, f) => a + f.size, 0), [files])
  const selectedSize = useMemo(
    () => files.filter((f) => selected.has(f.index)).reduce((a, f) => a + f.size, 0),
    [files, selected],
  )

  const toggle = (index: number) => {
    setSelected((prev) => {
      const next = new Set(prev)
      if (next.has(index)) next.delete(index)
      else next.add(index)
      return next
    })
  }

  const toggleAll = (on: boolean) => {
    setSelected(on ? new Set(files.map((f) => f.index)) : new Set())
  }

  const apply = async () => {
    setSaving(true)
    setError('')
    try {
      const excluded = files.filter((f) => !selected.has(f.index)).map((f) => f.index)
      const included = files.filter((f) => selected.has(f.index)).map((f) => f.index)
      if (excluded.length) await api.post(`/downloads/${hash}/files/priority`, { ids: excluded, priority: 0 })
      if (included.length) await api.post(`/downloads/${hash}/files/priority`, { ids: included, priority: 1 })
      onChanged()
      onClose()
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Ошибка применения')
    } finally {
      setSaving(false)
    }
  }

  return (
    <Modal open={open} onClose={onClose} size="max-w-2xl">
      <ModalHeader title="Файлы торрента" subtitle={name} onClose={onClose} />
      <div className="p-5 flex flex-col gap-4 min-h-0 flex-1">
        {!loaded ? (
          <div className="flex justify-center py-14"><Spinner size={28} /></div>
        ) : error ? (
          <div className="text-sm text-accent-400 bg-accent-500/10 border border-accent-500/25 rounded-xl px-3.5 py-2.5">
            {error}
          </div>
        ) : (
          <>
            <div className="flex items-center justify-between gap-3 flex-wrap">
              <div className="text-xs text-ink-400">
                Выбрано {selected.size} из {files.length} файлов · {fmtBytes(selectedSize)} из {fmtBytes(totalSize)}
              </div>
              <div className="flex gap-2">
                <Button size="sm" variant="ghost" onClick={() => toggleAll(true)}>Выбрать все</Button>
                <Button size="sm" variant="ghost" onClick={() => toggleAll(false)}>Отменить все</Button>
              </div>
            </div>

            <div className="overflow-y-auto rounded-xl bg-black/20 divide-y divide-white/5 max-h-[46vh]">
              {files.map((f) => {
                const checked = selected.has(f.index)
                return (
                  <button
                    key={f.index}
                    onClick={() => toggle(f.index)}
                    className="w-full px-3.5 py-2.5 flex items-center gap-3 text-left hover:bg-white/[.03] transition-colors"
                  >
                    <span className={`grid place-items-center h-5 w-5 rounded-md border shrink-0 transition ${checked ? 'bg-accent-500 border-accent-500 text-white' : 'border-white/25'}`}>
                      {checked && (
                        <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3">
                          <path d="M5 13l4 4L19 7" strokeLinecap="round" strokeLinejoin="round" />
                        </svg>
                      )}
                    </span>
                    <div className="flex-1 min-w-0">
                      <div className="text-sm text-ink-100 truncate">{f.name}</div>
                      <div className="text-xs text-ink-400 mt-0.5">
                        {fmtBytes(f.size)} · {Math.round(f.progress * 100)}%
                      </div>
                    </div>
                    {f.priority === 0 && <span className="text-[10px] uppercase tracking-wider text-ink-500">skip</span>}
                  </button>
                )
              })}
            </div>

            <div className="text-xs text-ink-400 leading-relaxed">
              Исключённые файлы не будут скачиваться, но останутся в торренте. Это полезно, чтобы пропустить sample, субтитры или лишние эпизоды.
            </div>
          </>
        )}
      </div>
      <ModalFooter>
        <Button variant="ghost" onClick={onClose}>Отмена</Button>
        <Button variant="primary" onClick={apply} loading={saving} disabled={!loaded || !!error}>
          Применить
        </Button>
      </ModalFooter>
    </Modal>
  )
}
