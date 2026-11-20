export function fmtBytes(n: number) {
  if (!n || n < 0) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let i = 0
  let v = n
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024
    i++
  }
  return `${v.toFixed(v >= 100 ? 0 : 1)} ${units[i]}`
}

export function fmtRate(n: number) {
  return `${fmtBytes(n)}/с`
}

export function fmtEta(seconds: number | null) {
  if (!seconds || seconds < 0 || seconds > 31_536_000) return null
  const h = Math.floor(seconds / 3600)
  const m = Math.ceil((seconds % 3600) / 60)
  return h ? `${h} ч ${m} мин` : `${m} мин`
}

export function fmtDuration(seconds: number | null | undefined) {
  if (!seconds || seconds <= 0) return null
  const h = Math.floor(seconds / 3600)
  const m = Math.floor((seconds % 3600) / 60)
  return h > 0 ? `${h} ч ${m} мин` : `${m} мин`
}

export function fmtTime(t: number) {
  if (!isFinite(t) || t < 0) t = 0
  const h = Math.floor(t / 3600)
  const m = Math.floor((t % 3600) / 60)
  const s = Math.floor(t % 60)
  const mm = String(m).padStart(2, '0')
  const ss = String(s).padStart(2, '0')
  return h > 0 ? `${h}:${mm}:${ss}` : `${m}:${ss}`
}

export function fmtDate(iso: string) {
  if (!iso) return ''
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return ''
  return d.toLocaleDateString('ru-RU', { day: 'numeric', month: 'long', year: 'numeric' })
}

export function ratingFromBandwidth(bw: number | undefined) {
  if (!bw) return null
  if (bw >= 15_000_000) return '4K'
  if (bw >= 8_000_000) return '1080p'
  if (bw >= 4_500_000) return '720p'
  if (bw >= 2_500_000) return '480p'
  return '360p'
}
