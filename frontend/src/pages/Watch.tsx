import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { motion, AnimatePresence } from 'motion/react'
import {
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
import { api } from '../services/api'
import type { EpisodeL, PlaybackInfo, WatchProgress } from '../types'
import { Spinner } from '../components/ui'
import { fmtTime } from '../services/format'

// Provide hls.js for Vidstack's HLS provider.
if (typeof window !== 'undefined') {
  ;(window as unknown as Record<string, unknown>).Hls = Hls
}

type Mode = 'hls' | 'video'

export default function Watch() {
  const { type = '', id = '' } = useParams()
  const navigate = useNavigate()

  const playerRef = useRef<HTMLElement & any>(null)
  const containerRef = useRef<HTMLDivElement>(null)
  const [info, setInfo] = useState<PlaybackInfo | null>(null)
  const [nextEp, setNextEp] = useState<EpisodeL | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState('')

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
  // HLS alternative audio / subtitle tracks exposed by the player. They are
  // populated once the master manifest is parsed; menus stay hidden until then.
  const [audioTracks, setAudioTracks] = useState<Array<{ id: string; label: string; language: string; track: any }>>([])
  const [currentAudio, setCurrentAudio] = useState(-1)
  const [subs, setSubs] = useState<Array<{ id: string; label: string; language: string; track: any }>>([])
  const [activeSub, setActiveSub] = useState(-1)
  const [qualities, setQualities] = useState<Array<{ id: string; height: number; bitrate: number }>>([])
  const [currentQuality, setCurrentQuality] = useState(-1)
  const [qualityAuto, setQualityAuto] = useState(true)

  const startPos = useRef(0)
  const lastSaved = useRef(0)
  const resumeApplied = useRef(false)
  const hideTimer = useRef<ReturnType<typeof setTimeout> | null>(null)

  // Load playback info + progress
  useEffect(() => {
    let alive = true
    setLoading(true)
    ;(async () => {
      try {
        const [p, pg] = await Promise.all([
          api.get<PlaybackInfo>(`/player/${type}/${id}/playback`),
          api.get<WatchProgress | null>(`/watch/progress/${type}/${id}`),
        ])
        if (!alive) return
        setInfo(p)
        if (pg && !pg.completed && pg.position_seconds > 30) {
          startPos.current = pg.position_seconds
        }
        if (type === 'episode') {
          api
            .get<EpisodeL | null>(`/watch/${id}/next`)
            .then((n) => alive && setNextEp(n))
            .catch(() => {})
        }
      } catch (e) {
        if (alive) setError(e instanceof Error ? e.message : 'Ошибка загрузки')
      } finally {
        if (alive) setLoading(false)
      }
    })()
    return () => {
      alive = false
    }
  }, [type, id])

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
        .catch(() => {})
    },
    [type, id],
  )

  // Read the HLS track inventory off the player. Both audio and subtitle
  // groups come from the master playlist; they are stable for the current
  // media and are refreshed on change events.
  const readTracks = useCallback((el: any) => {
    if (!el) return
    const audio = (el.audioTracks?.toArray?.() ?? []) as any[]
    if (audio.length) {
      setAudioTracks(audio.map((a) => ({ id: a.id || '', label: a.label || '', language: a.language || '', track: a })))
      const sel = el.audioTracks?.selected
      const idx = sel ? audio.findIndex((a) => a === sel) : -1
      setCurrentAudio(idx)
    }
    const text = (el.textTracks?.toArray?.() ?? []) as any[]
    const subtitleList = text.filter((t) => t.kind === 'subtitles' || t.kind === 'captions')
    if (subtitleList.length) {
      setSubs(subtitleList.map((t) => ({ id: t.id || '', label: t.label || '', language: t.language || '', track: t })))
      const showing = subtitleList.findIndex((t) => t.mode === 'showing')
      setActiveSub(showing)
    }
    const quals = (el.qualities?.toArray?.() ?? []) as any[]
    if (quals.length) {
      setQualities(quals.map((q) => ({ id: q.id || '', height: q.height || 0, bitrate: q.bitrate || 0 })))
      const sel = el.qualities?.selected
      const qi = sel ? quals.findIndex((q) => q === sel) : -1
      setCurrentQuality(qi)
      try { setQualityAuto(!!el.qualities?.auto) } catch { /* ignore */ }
    }
  }, [])

  // Restore saved audio/subtitle preferences once the manifest tracks are
  // available. Applies once per media (type/id), so an explicit in-session
  // choice is never overridden while the user keeps watching.
  const prefApplied = useRef(false)
  const prevMedia = useRef('')
  useEffect(() => {
    const key = `${type}:${id}`
    if (prevMedia.current !== key) {
      prevMedia.current = key
      prefApplied.current = false
    }
    if (!ready || prefApplied.current) return
    if (!audioTracks.length && !subs.length && !qualities.length) return
    try {
      const lang = localStorage.getItem('zef_audio_lang')
      if (lang) {
        const i = audioTracks.findIndex((a) => a.language === lang || a.label?.toLowerCase().includes(lang))
        if (i >= 0) playerRef.current?.remoteControl?.changeAudioTrack(i)
      }
      const subOn = localStorage.getItem('zef_sub_on')
      if (subOn === '1') {
        const subLang = localStorage.getItem('zef_sub_lang')
        const target = subs.find((s) => s.language === subLang) ?? subs.find((s) => s.track?.default) ?? subs[0]
        if (target) target.track.setMode('showing')
      }
      const qHeight = localStorage.getItem('zef_quality_height')
      if (qHeight) {
        const target = parseInt(qHeight, 10)
        const qi = qualities.findIndex((q) => q.height === target)
        if (qi >= 0 && currentQuality !== qi) playerRef.current?.remoteControl?.changeQuality(qi)
      }
    } catch { /* ignore */ }
    prefApplied.current = true
  }, [ready, audioTracks, subs, qualities, currentQuality, type, id])

  const selectAudio = (i: number) => {
    const el = playerRef.current
    if (!el) return
    try {
      el.remoteControl?.changeAudioTrack(i)
      setCurrentAudio(i)
      const tr = audioTracks[i]
      if (tr) { try { localStorage.setItem('zef_audio_lang', tr.language || '') } catch { /* ignore */ } }
    } catch { /* ignore */ }
  }

  const selectSub = (i: number) => {
    const el = playerRef.current
    if (!el) return
    try {
      if (i < 0) {
        subs.forEach((s) => { s.track.mode = 'disabled' })
        setActiveSub(-1)
        try { localStorage.removeItem('zef_sub_on'); localStorage.removeItem('zef_sub_lang') } catch { /* ignore */ }
      } else {
        subs.forEach((s, idx) => { s.track.mode = idx === i ? 'showing' : 'disabled' })
        setActiveSub(i)
        try { localStorage.setItem('zef_sub_lang', subs[i].language || ''); localStorage.setItem('zef_sub_on', '1') } catch { /* ignore */ }
      }
    } catch { /* ignore */ }
  }

  const selectQuality = (i: number) => {
    const el = playerRef.current
    if (!el) return
    try {
      if (i < 0) {
        el.remoteControl?.changeQuality(-1)
        setQualityAuto(true)
        try { localStorage.removeItem('zef_quality_height') } catch { /* ignore */ }
      } else {
        el.remoteControl?.changeQuality(i)
        setCurrentQuality(i)
        setQualityAuto(false)
        const q = qualities[i]
        if (q) { try { localStorage.setItem('zef_quality_height', String(q.height)) } catch { /* ignore */ } }
      }
    } catch { /* ignore */ }
  }

  // Attach player event listeners
  useEffect(() => {
    const el = playerRef.current
    if (!el) return

    resumeApplied.current = false
    setReady(false)
    const onLoaded = () => {
      setReady(true)
      readTracks(el)
      if (!resumeApplied.current && startPos.current > 30) {
        try {
          el.currentTime = startPos.current
        } catch {
          /* not ready yet */
        }
        resumeApplied.current = true
      }
    }

    const onTime = () => {
      const t = el.currentTime || 0
      setCurrentTime(t)
      if (t - lastSaved.current > 9) {
        saveProgress(t, el.duration || 0)
        lastSaved.current = t
      }
    }
    const onPause = () => setPaused(true)
    const onPlay = () => {
      setPaused(false)
      setEnded(false)
    }
    const onEnded = () => {
      setEnded(true)
      saveProgress(el.duration || 0, el.duration || 0, true)
    }
    const onDur = () => setDuration(el.duration || 0)
    const onVol = () => {
      setVolume(el.volume || 0)
      setMuted(!!el.muted)
    }

    el.addEventListener('time-update', onTime)
    el.addEventListener('paused-change', onPause)
    el.addEventListener('playing-change', onPlay)
    el.addEventListener('ended', onEnded)
    el.addEventListener('duration-change', onDur)
    el.addEventListener('volume-change', onVol)
    el.addEventListener('loaded-metadata', onLoaded)
    el.addEventListener('can-play', onLoaded)
    const refreshTracks = () => readTracks(el)
    el.addEventListener('audio-tracks-change', refreshTracks)
    el.addEventListener('text-tracks-change', refreshTracks)
    el.addEventListener('audio-track-change', refreshTracks)
    el.addEventListener('text-track-change', refreshTracks)
    el.addEventListener('qualities-change', refreshTracks)
    el.addEventListener('quality-change', refreshTracks)

    return () => {
      el.removeEventListener('time-update', onTime)
      el.removeEventListener('paused-change', onPause)
      el.removeEventListener('playing-change', onPlay)
      el.removeEventListener('ended', onEnded)
      el.removeEventListener('duration-change', onDur)
      el.removeEventListener('volume-change', onVol)
      el.removeEventListener('loaded-metadata', onLoaded)
      el.removeEventListener('can-play', onLoaded)
      el.removeEventListener('audio-tracks-change', refreshTracks)
      el.removeEventListener('text-tracks-change', refreshTracks)
      el.removeEventListener('audio-track-change', refreshTracks)
      el.removeEventListener('text-track-change', refreshTracks)
      el.removeEventListener('qualities-change', refreshTracks)
      el.removeEventListener('quality-change', refreshTracks)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  // Save on unmount / page leave
  useEffect(() => {
    const onLeave = () => {
      const el = playerRef.current
      if (el && (el.currentTime || 0) > 5) {
        if (typeof navigator.sendBeacon === 'function') {
          const blob = new Blob(
            [
              JSON.stringify({
                media_type: type,
                media_id: id,
                position_seconds: Math.floor(el.currentTime),
                duration_seconds: Math.floor(el.duration || 0) || null,
                completed: false,
              }),
            ],
            { type: 'application/json' },
          )
          navigator.sendBeacon('/api/watch/progress', blob)
        } else {
          saveProgress(el.currentTime, el.duration || 0)
        }
      }
    }
    window.addEventListener('beforeunload', onLeave)
    return () => {
      window.removeEventListener('beforeunload', onLeave)
      onLeave()
    }
  }, [type, id, saveProgress])

  // Auto-hide controls on idle
  const pokeControls = useCallback(() => {
    setControlsVisible(true)
    if (hideTimer.current) clearTimeout(hideTimer.current)
    hideTimer.current = setTimeout(() => {
      const el = playerRef.current
      if (el && !el.paused) setControlsVisible(false)
    }, 3200)
  }, [])

  useEffect(() => {
    pokeControls()
    return () => {
      if (hideTimer.current) clearTimeout(hideTimer.current)
    }
  }, [pokeControls])

  // Keyboard shortcuts
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = playerRef.current
      if (!el || !ready || loading) return
      if (e.target instanceof HTMLElement && (e.target.tagName === 'INPUT' || e.target.tagName === 'SELECT' || e.target.tagName === 'TEXTAREA')) return
      switch (e.code) {
        case 'Space':
          e.preventDefault()
          if (el.paused) void el.play().catch(() => {})
          else el.pause()
          break
        case 'KeyM':
          try { el.muted = !el.muted } catch { /* not ready */ }
          break
        case 'ArrowRight':
          if (el.currentTime !== undefined) {
            try { el.currentTime = Math.min((el.currentTime || 0) + 10, el.duration || el.currentTime || 0) } catch { /* not ready */ }
          }
          break
        case 'ArrowLeft':
          if (el.currentTime !== undefined) {
            try { el.currentTime = Math.max((el.currentTime || 0) - 10, 0) } catch { /* not ready */ }
          }
          break
        case 'KeyF':
          toggleFullscreen()
          break
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loading, ready])

  // Fullscreen listener
  useEffect(() => {
    const onFs = () => setFull(!!document.fullscreenElement)
    document.addEventListener('fullscreenchange', onFs)
    return () => document.removeEventListener('fullscreenchange', onFs)
  }, [])

  // Apply volume when the source changes
  useEffect(() => {
    if (loading || error || !ready) return
    const el = playerRef.current
    if (el) {
      try {
        el.volume = volume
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
    const host = playerRef.current
    const video = host?.querySelector('video') as HTMLVideoElement | null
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
        let r = 0; let g = 0; let b = 0; let n = 0
        // Ignore the very edge, where letterboxing/subtitle bars dominate.
        for (let y = 2; y < canvas.height - 2; y++) for (let x = 1; x < canvas.width - 1; x++) {
          const i = (y * canvas.width + x) * 4
          r += pixels[i]; g += pixels[i + 1]; b += pixels[i + 2]; n++
        }
        const raw: [number, number, number] = [Math.round(r / n), Math.round(g / n), Math.round(b / n)]
        const next: [number, number, number] = last
          ? [0, 1, 2].map(i => Math.round(last![i] * 0.72 + raw[i] * 0.28)) as [number, number, number]
          : raw
        if (last && Math.abs(next[0] - last[0]) + Math.abs(next[1] - last[1]) + Math.abs(next[2] - last[2]) < 10) return
        last = next; sending = true
        api.post('/ambient/color', { r: next[0], g: next[1], b: next[2] }).catch(() => {}).finally(() => { sending = false })
      } catch { /* protected/cross-origin frame or unavailable controller */ }
    }
    const timer = window.setInterval(tick, 500)
    tick()
    return () => window.clearInterval(timer)
  }, [ambient, paused, ended, ready, type, id])

  // Import finalises VOD HLS before the item is published. Playback merely
  // reads these files; it never asks the server to start FFmpeg.
  const { mode: currentMode, src: currentSrc } = {
    mode: 'hls' as Mode,
    src: info?.master_url || '',
  }

  if (!info?.direct_play) {
    return (
      <div className="min-h-screen app-bg flex items-center justify-center p-6">
        <div className="glass-strong rounded-2xl p-8 text-center max-w-md">
          <div className="text-accent-400 font-semibold mb-2">Файл несовместим с Direct Play</div>
          <p className="text-sm text-ink-400 mb-5">Переимпортируйте медиа — файлы должны быть в формате MP4 (H.264 + AAC).</p>
          <button onClick={() => navigate(-1)} className="btn btn-ghost px-4 h-10">Назад</button>
        </div>
      </div>
    )
  }

  const togglePlay = () => {
    const el = playerRef.current
    if (!el || !ready) return
    if (el.paused) void el.play().catch(() => {})
    else el.pause()
  }

  const seek = (t: number) => {
    const el = playerRef.current
    if (!el || !ready) return
    try {
      el.currentTime = t
    } catch {
      /* not ready */
    }
    setCurrentTime(t)
  }

  const seekBy = (d: number) => {
    const el = playerRef.current
    if (!el || !ready) return
    const target = Math.max(0, Math.min(el.duration || 0, (el.currentTime || 0) + d))
    try {
      el.currentTime = target
    } catch {
      /* not ready */
    }
    setCurrentTime(target)
  }

  const setVol = (v: number) => {
    const el = playerRef.current
    if (!el || !ready) return
    try {
      el.volume = v
    } catch {
      /* not ready */
    }
  }

  const toggleMute = () => {
    const el = playerRef.current
    if (!el || !ready) return
    try {
      el.muted = !el.muted
    } catch {
      /* not ready */
    }
  }

  const setSpeed = (r: number) => {
    const el = playerRef.current
    if (!el || !ready) return
    try {
      el.playbackRate = r
    } catch {
      /* not ready */
    }
    setRate(r)
  }

  const toggleFullscreen = () => {
    const el = containerRef.current
    if (!el) return
    if (!document.fullscreenElement) void el.requestFullscreen().catch(() => {})
    else void document.exitFullscreen()
  }

  const goToNext = () => {
    if (nextEp) navigate(`/watch/episode/${nextEp.id}`)
  }

  const goToEpisode = (epId: string) => {
    setShowEps(false)
    navigate(`/watch/episode/${epId}`)
  }

  if (loading) {
    return (
      <div className="min-h-screen app-bg flex items-center justify-center">
        <Spinner size={36} />
      </div>
    )
  }

  if (error) {
    return (
      <div className="min-h-screen app-bg flex items-center justify-center p-6">
        <div className="glass-strong rounded-2xl p-8 text-center max-w-sm">
          <div className="text-accent-400 font-semibold mb-2">Не удалось запустить воспроизведение</div>
          <div className="text-sm text-ink-400 mb-5">{error}</div>
          <button onClick={() => navigate(-1)} className="btn btn-ghost px-4 h-10">Назад</button>
        </div>
      </div>
    )
  }

  return (
    <div className="app-bg min-h-screen flex flex-col">
      {/* Top bar */}
      <div className="relative flex items-center gap-3 px-5 h-16 text-ink-300 safe-top">
        <button onClick={() => navigate(-1)} className="p-2 rounded-lg hover:bg-white/5 transition-colors">
          <FiArrowLeft size={20} />
        </button>
        <div className="min-w-0 flex-1">
          <div className="text-sm font-medium text-white truncate">
            {info?.title || (info?.media_type === 'episode' ? 'Эпизод' : 'Фильм')}
          </div>
          {info?.subtitle && (
            <div className="text-[11px] text-ink-400 truncate">{info.subtitle}</div>
          )}
        </div>

        {/* Season/episode switcher (episodes only) */}
        {info?.media_type === 'episode' && info.seasons && info.seasons.length > 0 && (
          <div className="relative">
            <button
              onClick={() => setShowEps((s) => !s)}
              className="flex items-center gap-1.5 px-3 h-9 rounded-lg hover:bg-white/5 text-sm text-ink-200 transition-colors"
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
                            className={`w-full text-left px-2.5 py-1.5 rounded-lg text-[13px] transition-colors ${active ? 'bg-accent-500/20 text-accent-300' : 'text-ink-200 hover:bg-white/5'}`}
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

      {/* Player */}
      <div className="flex-1 flex items-center justify-center px-4 pb-6">
        <div
          ref={containerRef}
          onMouseMove={pokeControls}
          onMouseLeave={() => setControlsVisible(false)}
          className="w-full max-w-6xl aspect-video rounded-2xl overflow-hidden bg-black shadow-card relative group"
        >
          <media-player ref={playerRef} className="w-full h-full" playsinline="">
            {currentMode === 'hls' ? (
              <hls src={currentSrc} />
            ) : (
              <video src={currentSrc} playsInline />
            )}
          </media-player>

          {/* Center play overlay */}
          <AnimatePresence>
            {paused && !ended && (
              <motion.button
                initial={{ opacity: 0, scale: 0.9 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.9 }}
                onClick={togglePlay}
                className="absolute inset-0 grid place-items-center bg-black/20"
              >
                <span className="w-20 h-20 rounded-full glass-strong grid place-items-center text-accent-400 shadow-card">
                  <FiPlay size={30} />
                </span>
              </motion.button>
            )}
          </AnimatePresence>

          {/* Ended overlay */}
          <AnimatePresence>
            {ended && (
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

          {/* Controls */}
          <div className={`absolute inset-x-0 bottom-0 p-4 bg-gradient-to-t from-black/90 via-black/50 to-transparent transition-opacity duration-300 ${controlsVisible ? 'opacity-100' : 'opacity-0 pointer-events-none'}`}>
            {/* seek */}
            <input
              type="range"
              min={0}
              max={Math.max(duration, 1)}
              step={0.5}
              value={currentTime}
              onChange={(e) => seek(Number(e.target.value))}
              className="w-full h-1.5 appearance-none rounded-full bg-white/20 accent-accent-400 cursor-pointer"
            />
            <div className="flex items-center gap-2 sm:gap-4 mt-3">
              <button onClick={() => seekBy(-10)} className="text-white/80 hover:text-white transition-colors" aria-label="Назад 10 сек">
                <FiRotateCcw size={19} />
              </button>
              <button onClick={togglePlay} className="text-white hover:text-accent-300 transition-colors" aria-label="Play/Pause">
                {paused ? <FiPlay size={26} /> : <FiPause size={26} />}
              </button>
              <button onClick={() => seekBy(10)} className="text-white/80 hover:text-white transition-colors" aria-label="Вперёд 10 сек">
                <FiRotateCw size={19} />
              </button>

              <div className="flex items-center gap-2">
                <button onClick={toggleMute} className="text-white/80 hover:text-white">
                  {muted || volume === 0 ? <FiVolumeX size={19} /> : <FiVolume2 size={19} />}
                </button>
                <input
                  type="range"
                  min={0}
                  max={1}
                  step={0.01}
                  value={muted ? 0 : volume}
                  onChange={(e) => setVol(Number(e.target.value))}
                  className="w-16 sm:w-20 h-1 appearance-none rounded-full bg-white/20 accent-accent-400"
                />
              </div>

              <span className="text-xs text-white/70 ml-1 tabular-nums hidden sm:inline">
                {fmtTime(currentTime)} / {fmtTime(duration)}
              </span>

              <div className="flex-1" />

              {/* settings menu (speed only; quality is not selectable) */}
              <div className="relative">
                <button
                  onClick={() => setShowSettings((s) => !s)}
                  className="flex items-center gap-1.5 text-white/80 hover:text-white text-xs"
                >
                  <FiSettings size={17} />
                </button>
                <AnimatePresence>
                  {showSettings && (
                    <motion.div
                      initial={{ opacity: 0, y: 6 }}
                      animate={{ opacity: 1, y: 0 }}
                      exit={{ opacity: 0, y: 6 }}
                      className="absolute bottom-10 right-0 glass-strong rounded-xl p-1.5 min-w-[210px] max-h-[70vh] overflow-y-auto shadow-xl"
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
                                {t.language && <span className="text-ink-400 text-[11px] uppercase shrink-0">{t.language}</span>}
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
                                {t.language && <span className="text-ink-400 text-[11px] uppercase shrink-0">{t.language}</span>}
                              </span>
                            </MenuRow>
                          ))}
                        </>
                      )}
                      {qualities.length > 0 && (
                        <>
                          <MenuLabel>Качество</MenuLabel>
                          <MenuRow active={qualityAuto} onClick={() => selectQuality(-1)}>
                            <span className="text-ink-300">Авто</span>
                          </MenuRow>
                          {qualities.map((q, i) => (
                            <MenuRow key={q.id || i} active={!qualityAuto && currentQuality === i} onClick={() => selectQuality(i)}>
                              {q.height ? `${q.height}p` : `Вариант ${i + 1}`}
                            </MenuRow>
                          ))}
                        </>
                      )}
                      <MenuLabel>Подсветка</MenuLabel>
                      <MenuRow active={ambient} onClick={() => setAmbient(v => !v)}>
                        <span className="inline-flex items-center gap-2"><FiSun size={14} /> {ambient ? 'Включена' : 'Выключена'}</span>
                      </MenuRow>
                    </motion.div>
                  )}
                </AnimatePresence>
              </div>

              <button onClick={toggleFullscreen} className="text-white/80 hover:text-white" aria-label="Полный экран">
                {full ? <FiMinimize size={19} /> : <FiMaximize size={19} />}
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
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
      className={`w-full text-left px-3 py-1.5 rounded-lg text-[13px] transition-colors ${active ? 'bg-accent-500/20 text-accent-300' : 'text-ink-200 hover:bg-white/5'}`}
    >
      {children}
    </button>
  )
}
