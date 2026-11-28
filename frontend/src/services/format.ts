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
  const m = Math.ceil((seconds % 3600) / 60)
  if (h > 0) return m > 0 ? `${h} ч ${m} мин` : `${h} ч`
  return `${Math.max(m, 1)} мин`
}

/**
 * Minimum watched position before a title counts as resumable: skip the
 * opening seconds, but keep the rule proportional to the runtime so short
 * files can resume too (30s for a feature film, 10% down to a 5s floor).
 */
export function resumeThreshold(duration?: number | null) {
  return Math.max(5, Math.min(30, duration ? duration * 0.1 : 30))
}

/** "Where you stopped" — seconds under a minute, minutes above it. */
export function fmtResumePos(seconds: number) {
  if (seconds < 60) return `${Math.max(1, Math.floor(seconds))} с`
  return `${Math.floor(seconds / 60)} мин`
}

/**
 * ffprobe `format_name` lists every alias of the container
 * ("mov,mp4,m4a,3gp,3g2,mj2"); collapse it to one short user-facing label.
 */
export function fmtContainer(raw: string | null | undefined): string | null {
  if (!raw) return null
  const s = raw.toLowerCase()
  if (s.includes('matroska')) return 'MKV'
  if (s.includes('webm')) return 'WEBM'
  if (s.includes('mp4')) return 'MP4'
  if (s.includes('avi')) return 'AVI'
  if (s.includes('mpegts') || s.includes('mpeg-ts')) return 'MPEG-TS'
  if (s.includes('mpeg')) return 'MPEG'
  if (s.includes('ogg')) return 'OGG'
  if (s.includes('flac')) return 'FLAC'
  if (s.includes('wav')) return 'WAV'
  const first = raw.split(',')[0].trim()
  return first ? first.toUpperCase() : null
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
