export interface PublicUser {
  id: number
  username: string
  email: string | null
  role: 'admin' | 'user'
  created_at: string
}

/** One in-app notification row (bell history). */
export interface Notification {
  id: number
  kind: 'import_started' | 'import_completed' | 'import_failed' | 'episode_added'
  title: string
  body: string | null
  /** Where the click should navigate (null = stay on the page). */
  ref_type: 'import_job' | 'film' | 'series' | null
  ref_id: string | null
  read: boolean
  created_at: string
}

export interface NotificationPage {
  items: Notification[]
  unread: number
}

export interface AuthStatus {
  authenticated: boolean
  user: PublicUser | null
  csrf: string | null
}

export interface Film {
  id: string
  title: string
  description: string | null
  year: number | null
  duration_seconds: number | null
  container_format: string | null
  poster_url: string | null
  /** Wide backdrop/banner; null when only a poster exists. */
  backdrop_url: string | null
  added_at: string
}

export interface EpisodeL {
  id: string
  number: number
  title: string | null
  duration_seconds: number | null
  container_format: string | null
  /** Poster generated from this episode's own video file. */
  poster_url: string | null
}

export interface Season {
  id: string
  number: number
  episodes: EpisodeL[]
}

export interface SeriesList {
  id: string
  title: string
  year: number | null
  poster_url: string | null
  added_at: string
}

export interface SeriesDetail extends SeriesList {
  description: string | null
  /** Wide backdrop/banner; null when only a poster exists. */
  backdrop_url: string | null
  seasons: Season[]
}

export interface ContinueItem {
  media_type: 'film' | 'episode'
  media_id: string
  title: string
  subtitle: string | null
  poster_url: string | null
  position_seconds: number
  duration_seconds: number | null
  last_watched_at: string
}

export interface QualityOption {
  label: string
  height: number | null
  copy: boolean
  bandwidth: number
}

export interface PlaybackInfo {
  media_type: string
  media_id: string
  duration: number | null
  width: number | null
  height: number | null
  qualities: QualityOption[]
  /** Import-time VOD HLS master playlist ("" when no package exists yet). */
  master_url: string
  /** Progressive delivery of the original file with HTTP Range support. */
  direct_url: string
  /** MIME type of the original file (`<source type>` for progressive play). */
  direct_content_type: string
  /** An import-time HLS package exists and `/player/hls/...` will answer. */
  hls_ready: boolean
  /** The original file is decodable by browsers without transcoding. */
  direct_play: boolean
  /** Server-side stream verdict: `"hls"`, `"file"` or `null` (nothing playable). */
  stream_type: 'hls' | 'file' | null
  /** URL of the selected stream; matches `stream_type`. */
  stream_url: string | null
  /** MIME type of the selected stream. */
  stream_mime: string | null
  transcoding_enabled: boolean
  playback_mode: 'auto' | 'direct_play' | 'transcode'
  /** How the selected stream is produced. */
  playback_engine: 'transcode' | 'prepared_hls' | 'direct' | 'none'
  /** `disabled` | `local` | `remote` | `misconfigured`. */
  transcode_mode: string
  /** The live service answered and a session exists. */
  transcode_available: boolean
  /** Why live transcoding was skipped (null when used or disabled). */
  transcode_error: string | null
  /** Live HLS master playlist (empty unless transcoding). */
  live_url: string
  output_width: number | null
  output_height: number | null
  /** Display title (film title, or series title for an episode). */
  title: string | null
  /** Secondary label, e.g. "S02E05" for an episode. */
  subtitle: string | null
  /** Episode navigation (present only for `episode` media). */
  seasons: Array<{ number: number; episodes: Array<{ id: string; number: number; title: string | null }> }> | null
}

export interface WatchProgress {
  media_type: string
  media_id: string
  position_seconds: number
  duration_seconds: number | null
  completed: boolean
  last_watched_at: string
}

export interface Download {
  id: number
  hash: string | null
  name: string
  status: string
  progress: number
  downloaded_size: number
  total_size: number
  download_speed: number
  upload_speed: number
  ratio: number
  eta_seconds: number | null
  seeds: number
  leeches: number
  category: string | null
  imported: boolean
  import_state: string | null
  /** Added through Zef (tagged `zef` in qBittorrent) — eligible for cleanup. */
  zef_added: boolean
  /** When the torrent + source files may be removed from qBittorrent. */
  cleanup_after: string | null
  /** NULL while pending, 'deleted' once removed from qBittorrent. */
  cleanup_state: string | null
  added_at: string
  updated_at: string
}

export interface ImportPreview {
  suggested_kind: 'film' | 'series'
  suggested_title: string
  files: Array<{ path: string; season: number | null; episode: number | null }>
}

/** A single file within a torrent (qBittorrent `torrents/files`). */
export interface TorrentFile {
  index: number
  name: string
  size: number
  progress: number
  priority: number
}

export interface SystemStatus {
  qbittorrent: { reachable: boolean; version?: string; error?: string }
  ffmpeg_available: boolean
  ffprobe_available: boolean
  data_dir: string
  data_dir_exists: boolean
  counts: { films: number; series: number; episodes: number; users: number }
}

export interface Settings {
  storage_path: string
  qb_url: string
  qb_username: string
  qb_has_password: boolean
  /** `FROM=TO` path mapping between the qBittorrent filesystem and Zef's. */
  qb_path_map: string
  /** Days to keep an imported Zef download in qBittorrent (0 = forever). */
  import_cleanup_days: number
  transcode_max_concurrent: number
  transcoding_enabled: boolean
  transcode_max_resolution: number
  playback_mode: 'auto' | 'direct_play' | 'transcode'
  ffmpeg_threads: number | null
  ffmpeg_preset: string
  ffmpeg_crf: string
  /** RGB Controller base URL for Ambient Light (empty = not configured). */
  rgb_url: string
  rgb_has_token: boolean
}

export interface FavoriteItem {
  media_type: 'film' | 'series'
  media_id: string
  title: string
  year: number | null
  poster_url: string | null
  added_at: string
}

export interface ImportOutcome {
  films_imported: number
  series_imported: number
  /** Library ids created by a film import (one per video). */
  film_ids: string[]
  /** Library id created by a series import. */
  series_ids: string[]
  import_state: string
}

/** A background import job (see GET /downloads/jobs). */
export interface ImportJob {
  id: number
  download_id: number
  hash: string | null
  download_name: string
  status: 'queued' | 'running' | 'paused' | 'completed' | 'failed' | 'cancelled'
  phase: string | null
  /** 'film' | 'series' once the importer has decided. */
  kind: 'film' | 'series' | null
  total_files: number
  files_done: number
  current_file: string | null
  /** Library ids created by the import (empty until it finishes). */
  film_ids: string[]
  series_ids: string[]
  error: string | null
  created_at: string
  updated_at: string
}

/** A rendition inside a prepared HLS package (original + lower variants). */
export interface MediaVariant {
  dir: string
  label: string
  height: number | null
  width: number | null
  bandwidth: number
  is_original: boolean
}

/** A "convert to smaller quality" background job. */
export interface VariantJob {
  id: number
  media_type: 'film' | 'episode'
  media_id: string
  height: number
  status: 'queued' | 'running' | 'paused' | 'completed' | 'failed' | 'cancelled'
  phase: string | null
  progress: number
  error: string | null
  created_at: string
  updated_at: string
  /** For episode jobs: the owning series (null for films). */
  series_id: string | null
  series_title: string | null
  season_number: number | null
  episode_number: number | null
  duration_seconds: number | null
}

/** Live transcoder service status (admin). */
export interface TranscoderSession {
  job_id: string
  media_key: string
  max_height: number
  resolution: string
  audio_tracks: number
  subtitle_tracks: number
  idle_seconds: number
}

export interface TranscoderStatus {
  enabled: boolean
  mode: 'disabled' | 'local' | 'remote' | 'misconfigured'
  local: boolean
  server: string | null
  base_url: string | null
  healthy: boolean
  health_detail: string
  active_jobs: number
  max_jobs: number
  sessions: TranscoderSession[]
  source_base_url: string
}
