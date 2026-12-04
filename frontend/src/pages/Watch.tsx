import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { motion, AnimatePresence } from 'motion/react'
import {
  FiAlertTriangle,
  FiArrowLeft,
  FiList,
  FiMaximize,
  FiMinimize,
  FiPause,
  FiPlay,
  FiRotateCcw,
  FiRotateCw,
  FiSettings,
  FiSun,
  FiSkipForward,
  FiVolume2,
  FiVolumeX,
} from 'react-icons/fi'
import 'vidstack/player'
import Hls from 'hls.js'
import { api, postKeepalive } from '../services/api'
import type { EpisodeL, PlaybackInfo, WatchProgress } from '../types'
import { Spinner } from '../components/ui'
import { fmtTime, resumeThreshold } from '../services/format'

/* ------------------------------------------------------------------ */
/*  Playback diagnostics                                               */
/* ------------------------------------------------------------------ */

type DiagLevel = 'info' | 'warn' | 'error'

interface DiagEntry {
  level: DiagLevel
  time: string
  message: string
}

const MAX_DIAG = 80
const diagnostics: DiagEntry[] = []
const diagListeners = new Set<() => void>()

/**
 * Structured player log. Every entry goes to the console (the technical log
 * developers read) and into a small ring buffer rendered by the on-screen
 * diagnostics panel, so a failed stream is never silently swallowed.
 *
 * Only technical facts are recorded: stream kind, URL path, HTTP status and
 * the error message. Cookies, CSRF tokens and request headers never appear.
 */
function diag(level: DiagLevel, message: string, detail?: string) {
  const text = detail ? `${message} — ${detail}` : message
  const time = new Date().toTimeString().slice(0, 8)
  diagnostics.push({ level, time, message: text })
  if (diagnostics.length > MAX_DIAG) {
    diagnostics.splice(0, diagnostics.length - MAX_DIAG)
  }
  const line = `[zef:player] ${text}`
  if (level === 'error') console.error(line)
  else if (level === 'warn') console.warn(line)
  else console.info(line)
  diagListeners.forEach((fn) => fn())
}

function describeError(e: unknown): string {
  if (e && typeof e === 'object') {
    const err = e as { message?: string; status?: number }
    if (err.message) {
      return typeof err.status === 'number' && err.status > 0
        ? `${err.message} (HTTP ${err.status})`
        : err.message
    }
  }
  return String(e)
}

/* ------------------------------------------------------------------ */
/*  Bundled hls.js for Vidstack                                        */
/* ------------------------------------------------------------------ */

const HLS_LIB_URL = 'https://cdn.jsdelivr.net/npm/hls.js@^1.5.0/dist/hls.min.js'

/**
 * Vidstack's HLS provider resolves `hls.js` by injecting a `<script src=...>`
 * matching its `library` default (a jsDelivr URL) and then reading
 * `window.Hls`. Zef already bundles hls.js, so:
 *
 *  1. seed `window.Hls` with the bundled constructor;
 *  2. register an inert (`type="text/plain"`) script tag carrying the exact
 *     URL — `loadScript()` short-circuits as soon as it finds a matching tag,
 *     so the CDN is never contacted and playback works offline;
 *  3. a `provider-change` listener additionally swaps the provider's `library`
 *     for the constructor when setup has not started yet.
 */
function ensureHlsRuntime() {
  if (typeof document === 'undefined') return
  const w = window as unknown as Record<string, unknown>
  if (typeof w.Hls !== 'function') w.Hls = Hls
  if (document.querySelector(`script[src="${HLS_LIB_URL}"]`)) return
  const tag = document.createElement('script')
  tag.type = 'text/plain'
  // setAttribute keeps the URL verbatim (`^` must not go through URL parsing).
  tag.setAttribute('src', HLS_LIB_URL)
  tag.setAttribute('data-zef-hls', 'bundled')
  document.head.appendChild(tag)
}
ensureHlsRuntime()

/** Controls row hit area: 44px on touch, compact on pointer devices. */
const CTL =
  'grid place-items-center min-h-11 min-w-11 sm:min-h-0 sm:min-w-0 rounded-lg transition-colors'

/**
 * The `<media-player>` element exposes every media property (`currentTime`,
 * `playbackRate`, `qualities`, …) dynamically, so it is typed as a loose
 * record instead of a bare HTMLElement.
 */
type PlayerEl = HTMLElement & Record<string, any>

export default function Watch() {
  const { type = '', id = '' } = useParams()
  const navigate = useNavigate()

  const containerRef = useRef<HTMLDivElement>(null)
  // The player box is sized by JS to the media's real aspect ratio, so a
  // 2.39:1 film, a 4:3 transfer and a portrait clip all fill the available
  // stage instead of sitting inside an oversized 16:9 black box.
  const stageRef = useRef<HTMLDivElement>(null)
  const [stage, setStage] = useState({ width: 0, height: 0 })
  const [mediaAspect, setMediaAspect] = useState(16 / 9)
  // Kept as state (not just a ref) so effects that need the element re-run
  // once it exists — it is rendered only after playback info has loaded.
  const [playerEl, setPlayerEl] = useState<PlayerEl | null>(null)
  const infoRef = useRef<PlaybackInfo | null>(null)

  const [info, setInfo] = useState<PlaybackInfo | null>(null)
  const [nextEp, setNextEp] = useState<EpisodeL | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState('')
  const [attempt, setAttempt] = useState(0)

  // Source currently attached to <media-provider>.
  const [src, setSrc] = useState('')
  const [srcType, setSrcType] = useState('')
  const fallbackStage = useRef<0 | 1 | 2>(0)

  const [playerError, setPlayerError] = useState('')
  const [showDiag, setShowDiag] = useState(false)

  const [paused, setPaused] = useState(true)
  const [currentTime, setCurrentTime] = useState(0)
  const [duration, setDuration] = useState(0)
  const [volume, setVolume] = useState(1)
  const [muted, setMuted] = useState(false)
  const [full, setFull] = useState(false)
  const [rate, setRate] = useState(1)
  const [showSettings, setShowSettings] = useState(false)
  const [ambient, setAmbient] = useState(false)
  const [showEps, setShowEps] = useState(false)
  const [ended, setEnded] = useState(false)
  const [controlsVisible, setControlsVisible] = useState(true)
  // Media is not usable until vidstack has loaded it; touching play()/seek/
  // volume before that throws "[vidstack] media not ready".
  const [ready, setReady] = useState(false)
  // Saved position, restored once the media is seekable.
  const [resumeAt, setResumeAt] = useState(0)
  // HLS alternative audio / subtitle tracks exposed by the player.
  const [audioTracks, setAudioTracks] = useState<
    Array<{ id: string; label: string; language: string; track: any }>
  >([])
  const [currentAudio, setCurrentAudio] = useState(-1)
  const [subs, setSubs] = useState<
    Array<{ id: string; label: string; language: string; track: any }>
  >([])
  const [activeSub, setActiveSub] = useState(-1)
  const [qualities, setQualities] = useState<
    Array<{ id: string; height: number; bitrate: number }>
  >([])
  const [currentQuality, setCurrentQuality] = useState(-1)
  const [qualityAuto, setQualityAuto] = useState(true)

  const resumeApplied = useRef(false)
  const readyRef = useRef(false)
  const hideTimer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const showSettingsRef = useRef(false)
  const progressWarned = useRef(false)

  infoRef.current = info
  showSettingsRef.current = showSettings

  // Stage measurement (available area between the header and the viewport).
  useEffect(() => {
    const el = stageRef.current
    if (!el) return
    const measure = () =>
      setStage({
        width: el.clientWidth,
        height: el.clientHeight,
      })
    measure()
    const ro = new ResizeObserver(measure)
    ro.observe(el)
    return () => ro.disconnect()
  }, [loading, error, info])

  // Reset the aspect while switching media; the player reports the real size
  // as soon as metadata (or the first HLS segment) arrives.
  useEffect(() => {
    setMediaAspect(16 / 9)
  }, [type, id])

  // Re-render when the shared diagnostics buffer changes.
  const [, setDiagTick] = useState(0)
  useEffect(() => {
    const fn = () => setDiagTick((t) => t + 1)
    diagListeners.add(fn)
    return () => {
      diagListeners.delete(fn)
    }
  }, [])

  /* ---------------------------------------------------------------- */
  /*  Load: playback info is mandatory                                 */
  /* ---------------------------------------------------------------- */
  useEffect(() => {
    let alive = true
    setLoading(true)
    setError('')
    setInfo(null)
    infoRef.current = null
    diag('info', 'loading playback info', `/player/${type}/${id}/playback`)
    ;(async () => {
      try {
        const p = await api.get<PlaybackInfo>(`/player/${type}/${id}/playback`)
        if (!alive) return
        infoRef.current = p
        setInfo(p)
        // Progressive MP4 can report `duration-change` before the listener
        // effect is attached; seed the UI from the server-side probe.
        if (p.duration && p.duration > 0) setDuration(p.duration)
        diag(
          'info',
          'playback info received',
          `engine=${p.playback_engine} mode=${p.playback_mode} transcode=${p.transcode_mode}/${p.transcode_available} hls=${p.hls_ready} direct=${p.direct_play} stream=${p.stream_type ?? 'none'}`,
        )
        if (p.transcode_error) {
          diag('warn', 'live transcoding unavailable', p.transcode_error)
        }
      } catch (e) {
        if (!alive) return
        const msg = describeError(e)
        diag('error', 'playback info request failed', msg)
        setError(msg)
      } finally {
        if (alive) setLoading(false)
      }
    })()
    return () => {
      alive = false
    }
  }, [type, id, attempt])

  /* ---------------------------------------------------------------- */
  /*  Saved position: independent, never blocks playback              */
  /* ---------------------------------------------------------------- */
  useEffect(() => {
    let alive = true
    setResumeAt(0)
    resumeApplied.current = false
    api.get<WatchProgress | null>(`/watch/progress/${type}/${id}`)
      .then((pg) => {
        if (!alive) return
        const threshold = resumeThreshold(pg?.duration_seconds)
        if (pg && !pg.completed && pg.position_seconds > threshold) {
          setResumeAt(pg.position_seconds)
          diag('info', 'resume position found', `${Math.floor(pg.position_seconds)}s`)
        } else {
          diag('info', 'no resume position')
        }
      })
      .catch((e) => {
        // A history failure must never stop the video: it is logged and dropped.
        if (alive) diag('warn', 'watch progress request failed (non-blocking)', describeError(e))
      })
    return () => {
      alive = false
    }
  }, [type, id, attempt])

  /* ---------------------------------------------------------------- */
  /*  Next episode: independent as well                               */
  /* ---------------------------------------------------------------- */
  useEffect(() => {
    if (type !== 'episode') return
    let alive = true
    api.get<EpisodeL | null>(`/watch/${id}/next`)
      .then((n) => {
        if (alive) setNextEp(n)
      })
      .catch((e) => diag('warn', 'next-episode lookup failed (non-blocking)', describeError(e)))
    return () => {
      alive = false
    }
  }, [type, id])

  /* ---------------------------------------------------------------- */
  /*  Stream selection                                                 */
  /* ---------------------------------------------------------------- */
  useEffect(() => {
    const p = infoRef.current
    if (!p) {
      setSrc('')
      setSrcType('')
      return
    }
    fallbackStage.current = 0
    setSrc(p.stream_url ?? '')
    setSrcType(p.stream_mime ?? 'video/mp4')
    diag(
      'info',
      'attaching source',
      `${p.playback_engine} ${p.stream_type ?? 'none'} ${p.stream_url ?? ''}`,
    )
  }, [info, attempt])

  /* ---------------------------------------------------------------- */
  /*  Progress persistence                                            */
  /* ---------------------------------------------------------------- */
  const saveProgress = useCallback(
    (pos: number, dur: number, completed = false) => {
      if (!pos && !dur) return
      api
        .post('/watch/progress', {
          media_type: type,
          media_id: id,
          position_seconds: Math.floor(pos),
          duration_seconds: Math.floor(dur) || null,
          completed,
        })
        .catch((e) => {
          if (progressWarned.current) return
          progressWarned.current = true
          diag('warn', 'progress save failed (further failures suppressed)', describeError(e))
        })
    },
    [type, id],
  )

  // Read the track inventory off the player. Both audio and subtitle groups
  // come from the master playlist; they are stable for the current media and
  // are refreshed on change events.
  const readTracks = useCallback((el: any) => {
    if (!el) return
    const audio = (el.audioTracks?.toArray?.() ?? []) as any[]
    if (audio.length) {
      setAudioTracks(
        audio.map((a) => ({
          id: a.id || '',
          label: a.label || '',
          language: a.language || '',
          track: a,
        })),
      )
      const sel = el.audioTracks?.selected
      const idx = sel ? audio.findIndex((a) => a === sel) : -1
      setCurrentAudio(idx)
    }
    const text = (el.textTracks?.toArray?.() ?? []) as any[]
    const subtitleList = text.filter((t) => t.kind === 'subtitles' || t.kind === 'captions')
    if (subtitleList.length) {
      setSubs(
        subtitleList.map((t) => ({
          id: t.id || '',
          label: t.label || '',
          language: t.language || '',
          track: t,
        })),
      )
      const showing = subtitleList.findIndex((t) => t.mode === 'showing')
      setActiveSub(showing)
    }
    const quals = (el.qualities?.toArray?.() ?? []) as any[]
    if (quals.length) {
      setQualities(quals.map((q) => ({ id: q.id || '', height: q.height || 0, bitrate: q.bitrate || 0 })))
      const sel = el.qualities?.selected
      const qi = sel ? quals.findIndex((q) => q === sel) : -1
      setCurrentQuality(qi)
      try {
        setQualityAuto(!!el.qualities?.auto)
      } catch {
        /* list not ready */
      }
    }
  }, [])

  // Restore saved audio/subtitle preferences once the manifest tracks are
  // available. Applies once per media (type/id), so an explicit in-session
  // choice is never overridden while the user keeps watching.
  const prefApplied = useRef(false)
  const prevMedia = useRef('')
  useEffect(() => {
    const key = `${type}:${id}:${attempt}`
    if (prevMedia.current !== key) {
      prevMedia.current = key
      prefApplied.current = false
    }
    if (!ready || prefApplied.current) return
    if (!audioTracks.length && !subs.length && !qualities.length) return
    try {
      const lang = localStorage.getItem('zef_audio_lang')
      if (lang) {
        const i = audioTracks.findIndex(
          (a) => a.language === lang || a.label?.toLowerCase().includes(lang),
        )
        if (i >= 0) playerEl?.remoteControl?.changeAudioTrack(i)
      }
      const subOn = localStorage.getItem('zef_sub_on')
      if (subOn === '1') {
        const subLang = localStorage.getItem('zef_sub_lang')
        const target =
          subs.find((s) => s.language === subLang) ?? subs.find((s) => s.track?.default) ?? subs[0]
        if (target) target.track.setMode('showing')
      }
      const qHeight = localStorage.getItem('zef_quality_height')
      if (qHeight) {
        const target = parseInt(qHeight, 10)
        const qi = qualities.findIndex((q) => q.height === target)
        if (qi >= 0 && currentQuality !== qi) playerEl?.remoteControl?.changeQuality(qi)
      }
    } catch {
      /* preferences are best effort */
    }
    prefApplied.current = true
  }, [ready, audioTracks, subs, qualities, currentQuality, playerEl, type, id, attempt])

  const selectAudio = (i: number) => {
    if (!playerEl) return
    try {
      playerEl.remoteControl?.changeAudioTrack(i)
      setCurrentAudio(i)
      const tr = audioTracks[i]
      if (tr) {
        try {
          localStorage.setItem('zef_audio_lang', tr.language || '')
        } catch {
          /* storage unavailable */
        }
      }
    } catch (e) {
      diag('warn', 'audio track switch failed', describeError(e))
    }
  }

  const selectSub = (i: number) => {
    if (!playerEl) return
    try {
      if (i < 0) {
        subs.forEach((s) => {
          s.track.mode = 'disabled'
        })
        setActiveSub(-1)
        try {
          localStorage.removeItem('zef_sub_on')
          localStorage.removeItem('zef_sub_lang')
        } catch {
          /* storage unavailable */
        }
      } else {
        subs.forEach((s, idx) => {
          s.track.mode = idx === i ? 'showing' : 'disabled'
        })
        setActiveSub(i)
        try {
          localStorage.setItem('zef_sub_lang', subs[i].language || '')
          localStorage.setItem('zef_sub_on', '1')
        } catch {
          /* storage unavailable */
        }
      }
    } catch (e) {
      diag('warn', 'subtitle switch failed', describeError(e))
    }
  }

  const selectQuality = (i: number) => {
    if (!playerEl) return
    try {
      if (i < 0) {
        playerEl.remoteControl?.changeQuality(-1)
        setQualityAuto(true)
        try {
          localStorage.removeItem('zef_quality_height')
        } catch {
          /* storage unavailable */
        }
      } else {
        playerEl.remoteControl?.changeQuality(i)
        setCurrentQuality(i)
        setQualityAuto(false)
        const q = qualities[i]
        if (q) {
          try {
            localStorage.setItem('zef_quality_height', String(q.height))
          } catch {
            /* storage unavailable */
          }
        }
      }
    } catch (e) {
      diag('warn', 'quality switch failed', describeError(e))
    }
  }

  /* ---------------------------------------------------------------- */
  /*  Player event wiring                                             */
  /* ---------------------------------------------------------------- */
  useEffect(() => {
    const el = playerEl
    if (!el) return

    resumeApplied.current = false
    readyRef.current = false
    setReady(false)
    setPaused(true)
    setCurrentTime(0)
    setDuration(0)
    setEnded(false)
    setPlayerError('')
    setAudioTracks([])
    setSubs([])
    setQualities([])
    setCurrentAudio(-1)
    setActiveSub(-1)
    setCurrentQuality(-1)
    setQualityAuto(true)
    diag('info', 'player element attached')

    // Vidstack's `library` default points at a CDN. Hand it our bundled
    // constructor when we win the race against provider setup.
    const onProviderChange = (ev: Event) => {
      const provider = (ev as CustomEvent).detail as { library?: unknown } | null
      // Only the HLS provider exposes `library`, and only while it still
      // points at the CDN default.
      if (provider && typeof provider.library === 'string') {
        provider.library = Hls
        diag('info', 'hls.js provider bound to bundled library')
      }
    }

    const markReady = () => {
      if (!readyRef.current) {
        readyRef.current = true
        setReady(true)
        diag('info', 'media ready')
      }
      const video = el.querySelector('video') as HTMLVideoElement | null
      if (video?.videoWidth && video.videoHeight) {
        setMediaAspect(video.videoWidth / video.videoHeight)
      }
      if ((el.duration || 0) > 0) setDuration(el.duration)
      else if (infoRef.current?.duration) setDuration(infoRef.current.duration)
      readTracks(el)
    }

    let lastSaved = 0
    const onTime = () => {
      const t = el.currentTime || 0
      setCurrentTime(t)
      // Direct Play (MP4) sometimes has its duration available only after
      // the first time update; keep the seek bar honest.
      if ((el.duration || 0) > 0) setDuration(el.duration)
      if (t - lastSaved > 9) {
        saveProgress(t, el.duration || 0)
        lastSaved = t
      }
    }
    const onPause = () => setPaused(true)
    const onPlay = () => {
      setPaused(false)
      setEnded(false)
    }
    const onEnded = () => {
      setEnded(true)
      setPaused(true)
      diag('info', 'media ended')
      saveProgress(el.duration || 0, el.duration || 0, true)
    }
    const onDur = () => setDuration(el.duration || 0)
    const onVol = () => {
      setVolume(el.volume || 0)
      setMuted(!!el.muted)
    }
    const onRate = () => setRate(el.playbackRate || 1)
    const onError = (ev: Event) => {
      const detail = (ev as CustomEvent<{ message?: string; code?: number }>).detail
      const message = detail?.message || 'Неизвестная ошибка плеера'
      diag('error', `player error (code ${detail?.code ?? '?'})`, message)

      // Degrade in a defined order instead of giving up on the video:
      //   live transcode -> prepared HLS package -> progressive original.
      // A dead remote transcoder therefore looks like a slightly longer
      // startup, never like a broken film.
      const p = infoRef.current
      if (fallbackStage.current === 0) {
        if (p?.playback_engine === 'transcode' && p.master_url) {
          fallbackStage.current = 1
          diag('warn', 'live transcode failed, falling back to prepared HLS', p.master_url)
          setReady(false)
          readyRef.current = false
          setSrc(p.master_url)
          setSrcType('application/vnd.apple.mpegurl')
          return
        }
        if (p?.playback_engine !== 'direct' && p?.direct_play && p.direct_url) {
          fallbackStage.current = 2
          diag('warn', 'hls failed, falling back to progressive file', p.direct_url)
          setReady(false)
          readyRef.current = false
          setSrc(p.direct_url)
          setSrcType(p.direct_content_type || 'video/mp4')
          return
        }
      }
      if (fallbackStage.current === 1 && p?.direct_play && p.direct_url) {
        fallbackStage.current = 2
        diag('warn', 'prepared HLS failed, falling back to progressive file', p.direct_url)
        setReady(false)
        readyRef.current = false
        setSrc(p.direct_url)
        setSrcType(p.direct_content_type || 'video/mp4')
        return
      }
      setPlayerError(message)
      setPaused(true)
    }

    const refreshTracks = () => readTracks(el)

    el.addEventListener('provider-change', onProviderChange)
    el.addEventListener('time-update', onTime)
    el.addEventListener('pause', onPause)
    el.addEventListener('play', onPlay)
    el.addEventListener('playing', onPlay)
    el.addEventListener('ended', onEnded)
    el.addEventListener('duration-change', onDur)
    el.addEventListener('volume-change', onVol)
    el.addEventListener('rate-change', onRate)
    el.addEventListener('error', onError)
    el.addEventListener('loaded-metadata', markReady)
    el.addEventListener('can-play', markReady)
    el.addEventListener('audio-tracks-change', refreshTracks)
    el.addEventListener('text-tracks-change', refreshTracks)
    el.addEventListener('audio-track-change', refreshTracks)
    el.addEventListener('text-track-change', refreshTracks)
    el.addEventListener('qualities-change', refreshTracks)
    el.addEventListener('quality-change', refreshTracks)

    // Both spellings are honoured by Vidstack; make inline playback on iOS
    // explicit regardless of how React chose to pass the attribute.
    el.setAttribute('playsinline', '')
    try {
      ;(el as any).playsInline = true
    } catch {
      /* read-only in this build */
    }

    return () => {
      el.removeEventListener('provider-change', onProviderChange)
      el.removeEventListener('time-update', onTime)
      el.removeEventListener('pause', onPause)
      el.removeEventListener('play', onPlay)
      el.removeEventListener('playing', onPlay)
      el.removeEventListener('ended', onEnded)
      el.removeEventListener('duration-change', onDur)
      el.removeEventListener('volume-change', onVol)
      el.removeEventListener('rate-change', onRate)
      el.removeEventListener('error', onError)
      el.removeEventListener('loaded-metadata', markReady)
      el.removeEventListener('can-play', markReady)
      el.removeEventListener('audio-tracks-change', refreshTracks)
      el.removeEventListener('text-tracks-change', refreshTracks)
      el.removeEventListener('audio-track-change', refreshTracks)
      el.removeEventListener('text-track-change', refreshTracks)
      el.removeEventListener('qualities-change', refreshTracks)
      el.removeEventListener('quality-change', refreshTracks)
    }
  }, [playerEl, saveProgress, readTracks, attempt])

  // Apply the saved position once the media is actually seekable. The
  // progress request is allowed to answer late — it must never delay the
  // video, and it must not be lost either.
  useEffect(() => {
    if (!ready || resumeApplied.current || resumeAt <= 0) return
    const el = playerEl
    if (!el) return
    try {
      el.currentTime = resumeAt
      resumeApplied.current = true
      diag('info', 'resume applied', `${Math.floor(resumeAt)}s`)
    } catch {
      diag('warn', 'resume seek rejected; starting from the beginning')
      resumeApplied.current = true
    }
  }, [ready, resumeAt, playerEl])

  // Save on unmount / page leave. `navigator.sendBeacon` cannot carry the
  // CSRF header, so a keepalive fetch is used instead.
  useEffect(() => {
    const flush = () => {
      const el = playerEl
      if (el && (el.currentTime || 0) > 5) {
        postKeepalive('/watch/progress', {
          media_type: type,
          media_id: id,
          position_seconds: Math.floor(el.currentTime),
          duration_seconds: Math.floor(el.duration || 0) || null,
          completed: false,
        })
      }
    }
    window.addEventListener('beforeunload', flush)
    window.addEventListener('pagehide', flush)
    return () => {
      window.removeEventListener('beforeunload', flush)
      window.removeEventListener('pagehide', flush)
      flush()
    }
  }, [type, id, playerEl])

  // Auto-hide controls on idle
  const pokeControls = () => {
    setControlsVisible(true)
    if (hideTimer.current) clearTimeout(hideTimer.current)
    hideTimer.current = setTimeout(() => {
      if (playerEl && !playerEl.paused && !showSettingsRef.current) setControlsVisible(false)
    }, 3200)
  }

  useEffect(() => {
    pokeControls()
    return () => {
      if (hideTimer.current) clearTimeout(hideTimer.current)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [playerEl])

  // Keyboard shortcuts
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = playerEl
      if (!el || !ready || loading) return
      const target = e.target
      if (
        target instanceof HTMLElement &&
        ['INPUT', 'SELECT', 'TEXTAREA', 'BUTTON'].includes(target.tagName)
      )
        return
      // Some environments (embedded webviews, automation) leave `e.code`
      // empty, so fall back to `e.key` for every shortcut.
      const k = e.key
      const isSpace = e.code === 'Space' || k === ' ' || k === 'Spacebar'
      const isMute = e.code === 'KeyM' || k === 'm' || k === 'M'
      const isNext = e.code === 'ArrowRight' || k === 'ArrowRight' || k === 'Right'
      const isPrev = e.code === 'ArrowLeft' || k === 'ArrowLeft' || k === 'Left'
      const isFs = e.code === 'KeyF' || k === 'f' || k === 'F'
      if (isSpace) {
        e.preventDefault()
        if (el.paused) void el.play().catch(() => {})
        else el.pause()
      } else if (isMute) {
        try {
          el.muted = !el.muted
        } catch {
          /* not ready */
        }
      } else if (isNext) {
        e.preventDefault()
        try {
          el.currentTime = Math.min(
            (el.currentTime || 0) + 10,
            el.duration || (el.currentTime || 0) || 0,
          )
        } catch {
          /* not ready */
        }
      } else if (isPrev) {
        e.preventDefault()
        try {
          el.currentTime = Math.max((el.currentTime || 0) - 10, 0)
        } catch {
          /* not ready */
        }
      } else if (isFs) {
        toggleFullscreen()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [playerEl, loading, ready])

  // Fullscreen listener (covers the video element's own fullscreen too)
  useEffect(() => {
    const onFs = () => setFull(!!document.fullscreenElement)
    document.addEventListener('fullscreenchange', onFs)
    document.addEventListener(
      'webkitfullscreenchange' as 'fullscreenchange',
      onFs as EventListener,
    )
    return () => {
      document.removeEventListener('fullscreenchange', onFs)
      document.removeEventListener('webkitfullscreenchange' as 'fullscreenchange', onFs as EventListener)
    }
  }, [])

  // Apply volume when the source changes
  useEffect(() => {
    if (loading || error || !ready) return
    if (playerEl) {
      try {
        playerEl.volume = volume
      } catch {
        /* not ready */
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ready])

  // No canvas, timer, connection or request exists while Ambient Light is
  // disabled. The controller only receives a compact, smoothed RGB sample.
  useEffect(() => {
    if (!ambient || paused || ended) return
    const video = playerEl?.querySelector('video') as HTMLVideoElement | null
    if (!video || !video.videoWidth || !video.videoHeight) return
    const canvas = document.createElement('canvas')
    canvas.width = 24
    canvas.height = 14
    const ctx = canvas.getContext('2d', { willReadFrequently: true })
    if (!ctx) return
    let last: [number, number, number] | null = null
    let sending = false
    const tick = () => {
      if (sending || video.paused || video.ended) return
      try {
        ctx.drawImage(video, 0, 0, canvas.width, canvas.height)
        const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height).data
        let r = 0
        let g = 0
        let b = 0
        let n = 0
        // Ignore the very edge, where letterboxing/subtitle bars dominate.
        for (let y = 2; y < canvas.height - 2; y++)
          for (let x = 1; x < canvas.width - 1; x++) {
            const i = (y * canvas.width + x) * 4
            r += pixels[i]
            g += pixels[i + 1]
            b += pixels[i + 2]
            n++
          }
        const raw: [number, number, number] = [Math.round(r / n), Math.round(g / n), Math.round(b / n)]
        const next: [number, number, number] = last
          ? ([0, 1, 2].map((i) => Math.round(last![i] * 0.72 + raw[i] * 0.28)) as [
              number,
              number,
              number,
            ])
          : raw
        if (
          last &&
          Math.abs(next[0] - last[0]) + Math.abs(next[1] - last[1]) + Math.abs(next[2] - last[2]) <
            10
        )
          return
        last = next
        sending = true
        api
          .post('/ambient/color', { r: next[0], g: next[1], b: next[2] })
          .catch(() => {})
          .finally(() => {
            sending = false
          })
      } catch {
        /* protected/cross-origin frame or unavailable controller */
      }
    }
    const timer = window.setInterval(tick, 500)
    tick()
    return () => window.clearInterval(timer)
  }, [ambient, paused, ended, ready, playerEl])

  /* ---------------------------------------------------------------- */
  /*  Controls                                                         */
  /* ---------------------------------------------------------------- */
  const togglePlay = () => {
    if (!playerEl || !ready) return
    if (playerEl.paused) void playerEl.play().catch(() => {})
    else playerEl.pause()
  }

  const seek = (t: number) => {
    if (!playerEl || !ready) return
    try {
      playerEl.currentTime = t
    } catch {
      diag('warn', 'seek rejected')
    }
    setCurrentTime(t)
  }

  const seekBy = (d: number) => {
    if (!playerEl || !ready) return
    const target = Math.max(0, Math.min(playerEl.duration || 0, (playerEl.currentTime || 0) + d))
    try {
      playerEl.currentTime = target
    } catch {
      diag('warn', 'seek rejected')
    }
    setCurrentTime(target)
  }

  const setVol = (v: number) => {
    if (!playerEl || !ready) return
    try {
      playerEl.volume = v
    } catch {
      diag('warn', 'volume change rejected')
    }
  }

  const toggleMute = () => {
    if (!playerEl || !ready) return
    try {
      playerEl.muted = !playerEl.muted
    } catch {
      diag('warn', 'mute change rejected')
    }
  }

  const setSpeed = (r: number) => {
    if (!playerEl || !ready) return
    try {
      playerEl.playbackRate = r
    } catch {
      diag('warn', 'playback rate change rejected')
    }
    setRate(r)
  }

  const toggleFullscreen = () => {
    const el = containerRef.current as any
    if (!el) return
    const doc = document as any
    if (!document.fullscreenElement && !doc.webkitFullscreenElement) {
      const req = el.requestFullscreen || el.webkitRequestFullscreen
      if (req) void Promise.resolve(req.call(el)).catch(() => {})
    } else {
      const exit = document.exitFullscreen || doc.webkitExitFullscreen
      if (exit) void Promise.resolve(exit.call(document)).catch(() => {})
    }
  }

  const goToNext = () => {
    if (nextEp) navigate(`/watch/episode/${nextEp.id}`)
  }

  const goToEpisode = (epId: string) => {
    setShowEps(false)
    navigate(`/watch/episode/${epId}`)
  }

  const retryStream = () => {
    diag('info', 'retrying stream from the primary source')
    setPlayerError('')
    setShowDiag(false)
    setAttempt((a) => a + 1)
  }

  // Fit the media's aspect ratio into the measured stage (never above its
  // width), leaving bars only when the viewport itself is the constraint.
  const fitted = useMemo(() => {
    if (full || !stage.width || !stage.height) return undefined
    const aspect = mediaAspect > 0.1 ? mediaAspect : 16 / 9
    const maxWidth = Math.min(stage.width, 1600)
    let width = maxWidth
    let height = width / aspect
    if (height > stage.height) {
      height = stage.height
      width = height * aspect
    }
    return { width: Math.max(1, Math.round(width)), height: Math.max(1, Math.round(height)) }
  }, [full, stage, mediaAspect])

  /* ---------------------------------------------------------------- */
  /*  Render states                                                    */
  /* ---------------------------------------------------------------- */
  if (loading) {
    return (
      <div className="min-h-screen app-bg flex items-center justify-center">
        <Spinner size={36} />
      </div>
    )
  }

  if (error || !info) {
    return (
      <div className="min-h-screen app-bg flex items-center justify-center p-6">
        <div className="glass-strong rounded-2xl p-8 text-center max-w-md">
          <div className="text-accent-400 font-semibold mb-2">
            Не удалось запустить воспроизведение
          </div>
          <div className="text-sm text-ink-400 mb-4">{error || 'Нет данных о воспроизведении'}</div>
          <DiagnosticsPanel />
          <div className="flex gap-2 justify-center mt-5">
            <button onClick={() => navigate(-1)} className="btn btn-ghost px-4 h-10">
              Назад
            </button>
            <button onClick={() => setAttempt((a) => a + 1)} className="btn btn-primary px-4 h-10">
              Повторить
            </button>
          </div>
        </div>
      </div>
    )
  }

  if (!info.stream_url) {
    // The server refused to offer any stream. Explain exactly why instead of
    // showing an empty player.
    const reason = info.direct_play
      ? 'Файл совместим с Direct Play, но пакет HLS ещё не подготовлен. Дождитесь окончания импорта или переимпортируйте медиа.'
      : `Файл несовместим с Direct Play (${info.direct_content_type || 'неизвестный контейнер'}) и пакет HLS недоступен.`
    return (
      <div className="min-h-screen app-bg flex items-center justify-center p-6">
        <div className="glass-strong rounded-2xl p-8 text-center max-w-md">
          <div className="w-12 h-12 mx-auto rounded-2xl bg-accent-500/15 text-accent-400 grid place-items-center mb-4">
            <FiAlertTriangle size={24} />
          </div>
          <div className="text-accent-400 font-semibold mb-2">Нет доступного потока</div>
          <p className="text-sm text-ink-400 mb-4 leading-relaxed">{reason}</p>
          <p className="text-xs text-ink-500 mb-4">
            Режим: {info.playback_mode === 'transcode' ? 'предпочитать транскодирование' : 'автоматически'}
            {' · '}
            транскодирование {info.transcoding_enabled ? 'включено' : 'выключено'}
          </p>
          <DiagnosticsPanel />
          <div className="flex gap-2 justify-center mt-5">
            <button onClick={() => navigate(-1)} className="btn btn-ghost px-4 h-10">
              Назад
            </button>
            <button onClick={() => navigate('/settings')} className="btn btn-primary px-4 h-10">
              Настройки
            </button>
          </div>
        </div>
      </div>
    )
  }

  const showQuality = info.stream_type === 'hls' && qualities.length > 0

  return (
    <div className="app-bg min-h-screen flex flex-col">
      {/* Top bar */}
      <div className="relative flex items-center gap-3 px-3 sm:px-5 h-16 shrink-0 text-ink-300 safe-top">
        <button
          onClick={() => navigate(-1)}
          className={`${CTL} shrink-0 hover:bg-white/5`}
          aria-label="Назад"
        >
          <FiArrowLeft size={20} />
        </button>
        <div className="min-w-0 flex-1">
          <div className="text-sm font-medium text-white truncate">
            {info.title || (info.media_type === 'episode' ? 'Эпизод' : 'Фильм')}
          </div>
          {info.subtitle && <div className="text-[11px] text-ink-400 truncate">{info.subtitle}</div>}
        </div>

        <button
          onClick={() => setShowDiag((v) => !v)}
          className={`${CTL} shrink-0 text-ink-400 hover:text-white`}
          aria-label="Диагностика плеера"
          title="Диагностика плеера"
        >
          <FiAlertTriangle size={17} className={showDiag ? 'text-accent-400' : ''} />
        </button>

        {/* Season/episode switcher (episodes only) */}
        {info.media_type === 'episode' && info.seasons && info.seasons.length > 0 && (
          <div className="relative shrink-0">
            <button
              onClick={() => setShowEps((s) => !s)}
              className={`${CTL} gap-1.5 px-2 sm:px-3 text-sm text-ink-200 hover:bg-white/5`}
              aria-label="Выбрать серию"
            >
              <FiList size={17} />
              <span className="hidden sm:inline">Серии</span>
            </button>
            <AnimatePresence>
              {showEps && (
                <motion.div
                  initial={{ opacity: 0, y: 6 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0, y: 6 }}
                  className="absolute right-0 top-12 w-64 max-h-[70vh] overflow-y-auto glass-strong rounded-xl p-2 shadow-xl z-20"
                >
                  {info.seasons.map((season) => (
                    <div key={season.number} className="mb-1">
                      <div className="px-2.5 py-1 text-[10px] uppercase tracking-widest text-ink-400">
                        Сезон {season.number}
                      </div>
                      {season.episodes.map((ep) => {
                        const active = ep.id === id
                        return (
                          <button
                            key={ep.id}
                            onClick={() => goToEpisode(ep.id)}
                            className={`w-full text-left px-2.5 py-2 rounded-lg text-[13px] transition-colors ${
                              active ? 'bg-accent-500/20 text-accent-300' : 'text-ink-200 hover:bg-white/5'
                            }`}
                          >
                            <span className="inline-block w-8 text-ink-400">{ep.number}</span>
                            <span className="truncate">{ep.title || `Серия ${ep.number}`}</span>
                          </button>
                        )
                      })}
                    </div>
                  ))}
                </motion.div>
              )}
            </AnimatePresence>
          </div>
        )}
      </div>

      {showDiag && (
        <div className="px-3 sm:px-5 pb-2 shrink-0">
          <DiagnosticsPanel />
        </div>
      )}

      {/* Player */}
      <div className="flex-1 min-h-0 flex items-start sm:items-center justify-center px-3 pb-4 sm:px-4 sm:pb-6">
        <div ref={stageRef} className="w-full h-full flex items-start sm:items-center justify-center">
        <div
          ref={containerRef}
          onMouseMove={pokeControls}
          onMouseLeave={() => setControlsVisible(false)}
          onPointerDown={pokeControls}
          style={fitted}
          className={`relative overflow-hidden bg-black shadow-card ${
            full
              ? 'w-screen h-screen max-h-none max-w-none rounded-none'
              : 'max-h-full max-w-full rounded-2xl'
          }`}
        >
          <media-player
            key={`${type}:${id}:${attempt}:${src}`}
            ref={(el) => setPlayerEl(el as PlayerEl | null)}
            src={src}
            className="w-full h-full"
            log-level="error"
          >
            <media-provider>
              {src && <source src={src} type={srcType} />}
            </media-provider>
          </media-player>

          {/* Center play overlay */}
          <AnimatePresence>
            {paused && !ended && !playerError && (
              <motion.button
                initial={{ opacity: 0, scale: 0.9 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.9 }}
                onClick={togglePlay}
                className="absolute inset-0 grid place-items-center bg-black/20"
                aria-label="Воспроизвести"
              >
                <span className="w-20 h-20 rounded-full glass-strong grid place-items-center text-accent-400 shadow-card">
                  <FiPlay size={30} />
                </span>
              </motion.button>
            )}
          </AnimatePresence>

          {/* Ended overlay */}
          <AnimatePresence>
            {ended && !playerError && (
              <motion.div
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                className="absolute inset-0 grid place-items-center bg-black/75"
              >
                <div className="glass-strong rounded-2xl p-8 text-center max-w-sm mx-4">
                  <div className="text-lg font-bold text-white mb-1">Воспроизведение завершено</div>
                  {type === 'episode' && nextEp && (
                    <button onClick={goToNext} className="btn btn-primary w-full justify-center h-11 mt-4">
                      <FiSkipForward size={18} />
                      Следующий эпизод
                    </button>
                  )}
                  <button onClick={togglePlay} className="btn btn-ghost w-full justify-center h-11 mt-2">
                    <FiRotateCcw size={16} />
                    Повторить
                  </button>
                </div>
              </motion.div>
            )}
          </AnimatePresence>

          {/* Fatal error overlay */}
          <AnimatePresence>
            {playerError && (
              <motion.div
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                className="absolute inset-0 grid place-items-center bg-black/85 p-4"
              >
                <div className="glass-strong rounded-2xl p-6 text-center max-w-md w-full">
                  <div className="w-11 h-11 mx-auto rounded-2xl bg-accent-500/15 text-accent-400 grid place-items-center mb-3">
                    <FiAlertTriangle size={22} />
                  </div>
                  <div className="text-base font-bold text-white mb-1.5">
                    Воспроизведение прервано
                  </div>
                  <p className="text-sm text-ink-400 mb-3 leading-relaxed">{playerError}</p>
                  <DiagnosticsPanel />
                  <div className="flex gap-2 justify-center mt-4">
                    <button onClick={retryStream} className="btn btn-primary px-4 h-10">
                      Повторить
                    </button>
                    <button onClick={() => navigate(-1)} className="btn btn-ghost px-4 h-10">
                      Назад
                    </button>
                  </div>
                </div>
              </motion.div>
            )}
          </AnimatePresence>

          {/* Controls */}
          <div
            className={`absolute inset-x-0 bottom-0 p-3 sm:p-4 bg-gradient-to-t from-black/90 via-black/50 to-transparent transition-opacity duration-300 ${
              controlsVisible ? 'opacity-100' : 'opacity-0 pointer-events-none'
            }`}
          >
            {/* seek */}
            <input
              type="range"
              min={0}
              max={Math.max(duration, 1)}
              step={0.5}
              value={currentTime}
              onChange={(e) => seek(Number(e.target.value))}
              aria-label="Позиция воспроизведения"
              className="w-full h-2 touch-none appearance-none rounded-full bg-white/20 accent-accent-400 cursor-pointer"
            />
            <div className="flex items-center gap-1 sm:gap-4 mt-2 sm:mt-3">
              <button onClick={() => seekBy(-10)} className={`${CTL} text-white/80 hover:text-white`} aria-label="Назад 10 сек">
                <FiRotateCcw size={19} />
              </button>
              <button onClick={togglePlay} className={`${CTL} text-white hover:text-accent-300`} aria-label="Play/Pause">
                {paused ? <FiPlay size={26} /> : <FiPause size={26} />}
              </button>
              <button onClick={() => seekBy(10)} className={`${CTL} text-white/80 hover:text-white`} aria-label="Вперёд 10 сек">
                <FiRotateCw size={19} />
              </button>

              <div className="flex items-center gap-1">
                <button onClick={toggleMute} className={`${CTL} text-white/80 hover:text-white`} aria-label={muted ? 'Включить звук' : 'Выключить звук'}>
                  {muted || volume === 0 ? <FiVolumeX size={19} /> : <FiVolume2 size={19} />}
                </button>
                <input
                  type="range"
                  min={0}
                  max={1}
                  step={0.01}
                  value={muted ? 0 : volume}
                  onChange={(e) => setVol(Number(e.target.value))}
                  aria-label="Громкость"
                  className="hidden sm:block w-20 h-1.5 touch-none appearance-none rounded-full bg-white/20 accent-accent-400"
                />
              </div>

              <span className="text-xs text-white/70 ml-1 tabular-nums hidden sm:inline">
                {fmtTime(currentTime)} / {fmtTime(duration)}
              </span>

              <div className="flex-1" />

              {/* settings menu */}
              <div className="relative">
                <button
                  onClick={() => setShowSettings((s) => !s)}
                  className={`${CTL} gap-1.5 text-white/80 hover:text-white text-xs`}
                  aria-label="Настройки воспроизведения"
                >
                  <FiSettings size={17} />
                </button>
                <AnimatePresence>
                  {showSettings && (
                    <motion.div
                      initial={{ opacity: 0, y: 6 }}
                      animate={{ opacity: 1, y: 0 }}
                      exit={{ opacity: 0, y: 6 }}
                      className="absolute bottom-12 right-0 glass-strong rounded-xl p-1.5 min-w-[210px] max-h-[70vh] overflow-y-auto shadow-xl z-10"
                    >
                      <MenuLabel>Скорость</MenuLabel>
                      {[0.5, 1, 1.25, 1.5, 2].map((r) => (
                        <MenuRow key={r} active={rate === r} onClick={() => setSpeed(r)}>
                          {r}×
                        </MenuRow>
                      ))}
                      {audioTracks.length > 0 && (
                        <>
                          <MenuLabel>Аудио</MenuLabel>
                          {audioTracks.map((t, i) => (
                            <MenuRow key={t.id || i} active={currentAudio === i} onClick={() => selectAudio(i)}>
                              <span className="inline-flex items-center gap-2 min-w-0">
                                <span className="truncate">{t.label || `Дорожка ${i + 1}`}</span>
                                {t.language && (
                                  <span className="text-ink-400 text-[11px] uppercase shrink-0">
                                    {t.language}
                                  </span>
                                )}
                              </span>
                            </MenuRow>
                          ))}
                        </>
                      )}
                      {subs.length > 0 && (
                        <>
                          <MenuLabel>Субтитры</MenuLabel>
                          <MenuRow active={activeSub === -1} onClick={() => selectSub(-1)}>
                            <span className="text-ink-300">Выкл</span>
                          </MenuRow>
                          {subs.map((t, i) => (
                            <MenuRow key={t.id || i} active={activeSub === i} onClick={() => selectSub(i)}>
                              <span className="inline-flex items-center gap-2 min-w-0">
                                <span className="truncate">{t.label || `Субтитры ${i + 1}`}</span>
                                {t.language && (
                                  <span className="text-ink-400 text-[11px] uppercase shrink-0">
                                    {t.language}
                                  </span>
                                )}
                              </span>
                            </MenuRow>
                          ))}
                        </>
                      )}
                      {showQuality && (
                        <>
                          <MenuLabel>Качество</MenuLabel>
                          <MenuRow active={qualityAuto} onClick={() => selectQuality(-1)}>
                            <span className="text-ink-300">Авто</span>
                          </MenuRow>
                          {qualities.map((q, i) => (
                            <MenuRow
                              key={q.id || i}
                              active={!qualityAuto && currentQuality === i}
                              onClick={() => selectQuality(i)}
                            >
                              {q.height ? `${q.height}p` : `Вариант ${i + 1}`}
                            </MenuRow>
                          ))}
                        </>
                      )}
                      <MenuLabel>Подсветка</MenuLabel>
                      <MenuRow active={ambient} onClick={() => setAmbient((v) => !v)}>
                        <span className="inline-flex items-center gap-2">
                          <FiSun size={14} /> {ambient ? 'Включена' : 'Выключена'}
                        </span>
                      </MenuRow>
                    </motion.div>
                  )}
                </AnimatePresence>
              </div>

              <button onClick={toggleFullscreen} className={`${CTL} text-white/80 hover:text-white`} aria-label="Полный экран">
                {full ? <FiMinimize size={19} /> : <FiMaximize size={19} />}
              </button>
            </div>
          </div>
        </div>
        </div>
      </div>
    </div>
  )
}

function DiagnosticsPanel() {
  if (!diagnostics.length) return null
  return (
    <details className="text-left mt-3 rounded-xl bg-black/40 border border-white/10 px-3 py-2">
      <summary className="cursor-pointer text-[11px] uppercase tracking-widest text-ink-400 select-none">
        Техническая диагностика
      </summary>
      <div className="mt-2 max-h-40 overflow-y-auto space-y-0.5 font-mono text-[11px] leading-relaxed">
        {diagnostics.map((d, i) => (
          <div
            key={i}
            className={
              d.level === 'error'
                ? 'text-accent-300'
                : d.level === 'warn'
                  ? 'text-amber-300/80'
                  : 'text-ink-400'
            }
          >
            <span className="text-ink-500">{d.time}</span> {d.message}
          </div>
        ))}
      </div>
    </details>
  )
}

function MenuLabel({ children }: { children: ReactNode }) {
  return (
    <div className="px-3 py-1 text-[10px] uppercase tracking-widest text-ink-400">{children}</div>
  )
}

function MenuRow({ children, onClick, active }: { children: ReactNode; onClick: () => void; active: boolean }) {
  return (
    <button
      onClick={onClick}
      className={`w-full text-left px-3 py-2 rounded-lg text-[13px] transition-colors ${
        active ? 'bg-accent-500/20 text-accent-300' : 'text-ink-200 hover:bg-white/5'
      }`}
    >
      {children}
    </button>
  )
}
