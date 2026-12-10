//! Import of completed torrents into the media library.
//!
//! Files are detected as either movies or series episodes using filename
//! heuristics (regex + structural checks). Because heuristics are unreliable,
//! callers may force a kind via [ForceKind]. Original download files are left
//! untouched (hardlink when possible, else copy) so qBittorrent can keep
//! seeding them.
//!
//! # Locating the download on disk
//!
//! `save_path`/`content_path` come from qBittorrent and describe the
//! filesystem **as qBittorrent sees it**. In Docker that is frequently a
//! different namespace from Zef's, so the reported path may not exist here.
//! Resolution therefore tries an ordered list of candidates and every check is
//! logged:
//!
//! 1. `content_path` exactly as reported (a video file for a single-file
//!    torrent, a folder for a multi-file one);
//! 2. the same path rewritten through the admin-configured path mapping
//!    (Settings → qBittorrent, `QBITTORRENT_PATH_MAP`);
//! 3. `save_path` + torrent name — builds the path on qBittorrent builds that
//!    do not report `content_path`;
//! 4. the documented `DATA_DIR/downloads` layout (same relative location
//!    below Zef's download folder).
//!
//! Nothing is guessed beyond these candidates: when none of them exists the
//! import fails with an error listing every path that was checked.

use crate::error::{ApiError, ApiResult};
use crate::models::download::Download;
use crate::services::ffprobe;
use crate::services::paths::PathMap;
use crate::services::settings;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ForceKind {
    Film,
    Series,
}

#[derive(Debug)]
pub struct ImportOutcome {
    pub films_imported: usize,
    pub series_imported: usize,
    /// Library ids created by a film import (one per imported video).
    pub film_ids: Vec<String>,
    /// Library id created by a series import (at most one).
    pub series_ids: Vec<String>,
}

/// A point-in-time progress snapshot for a running import.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ProgressUpdate {
    pub phase: String,
    pub total: usize,
    pub done: usize,
    pub current: Option<String>,
    /// `film`/`series` — set on the first report; `None` later means "keep".
    pub kind: Option<String>,
}

/// Writes progress into an `import_jobs` row. Cheap enough to call after
/// every file; failures are swallowed (the import must not fail on progress).
#[derive(Clone)]
pub struct ProgressHandle {
    pub pool: SqlitePool,
    pub job_id: i64,
    pub events: Option<crate::services::import_jobs::TaskEvents>,
    pub control: Option<std::sync::Arc<crate::services::import_jobs::TaskControl>>,
}

impl ProgressHandle {
    pub async fn report(&self, u: &ProgressUpdate) {
        let _ = sqlx::query(
            "UPDATE import_jobs
             SET phase = COALESCE(?1, phase), total_files = ?2, files_done = ?3,
                 current_file = ?4, kind = COALESCE(?5, kind), updated_at = datetime('now')
             WHERE id = ?6",
        )
        .bind(&u.phase)
        .bind(u.total as i64)
        .bind(u.done as i64)
        .bind(&u.current)
        .bind(&u.kind)
        .bind(self.job_id)
        .execute(&self.pool)
        .await;
        if let Some(events) = &self.events {
            crate::services::import_jobs::emit(&self.pool, events, self.job_id).await;
        }
    }
}

#[derive(Debug, serde::Serialize)]
pub struct ImportPreview {
    pub suggested_kind: String,
    pub suggested_title: String,
    pub files: Vec<PreviewFile>,
}

#[derive(Debug, serde::Serialize)]
pub struct PreviewFile {
    pub path: String,
    pub season: Option<i64>,
    pub episode: Option<i64>,
}

/// Containers commonly produced by rips and recorders.
const VIDEO_EXTS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "webm", "mov", "qt", "flv", "f4v", "ogv", "ogm",
    "ts", "m2ts", "mts", "m2t", "tp", "trp",
    "mpg", "mpeg", "mpe", "m2v", "vob", "vro",
    "wmv", "asf", "divx", "rm", "rmvb", "mxf", "3gp", "3g2",
];
const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp"];

/// Service files that must never reach the library: previews, samples,
/// subtitle-only folders and release-group extras.
const JUNK_TOKENS: &[&str] = &[
    "sample", "samples", "trailer", "trailers", "extra", "extras",
    "behind", "interview", "interviews", "proof",
    "subs", "sub", "subtitle", "subtitles",
];

/// Directory names that carry no information about the media title.
const GENERIC_DIR_NAMES: &[&str] = &[
    "downloads", "download", "torrents", "torrent", "qbittorrent",
    "incoming", "complete", "completed", "finished", "incomplete",
    "data", "media", "video", "videos", "movies", "movie", "films", "film",
    "tv", "series", "serials", "shared", "share", "public", "temp", "tmp", "new",
];

/// How far to look for a `Season 1`-style folder above a file.
const MAX_PARENT_DEPTH: usize = 3;
/// Guard against pathological symlink/directory trees.
const MAX_SCAN_DEPTH: usize = 12;

static RE_SXE: LazyLock<regex::Regex> = LazyLock::new(|| {
    // S01E02, plus multi-episode spans: "S01E01E02", "S01E01-E02",
    // "S01E01 E02". A title or a resolution after the number never
    // continues the span (the optional group fails its word boundary).
    regex::Regex::new(r"(?i)\bS(\d{1,2})[ ._-]*E(\d{1,3})(?:[ ._-]*E?[ ._-]*(\d{1,3}))?\b")
        .unwrap()
});
static RE_NXN: LazyLock<regex::Regex> = LazyLock::new(|| {
    // 1x02 and its multi-episode form 1x01x02 / 1x01-02. Never matches a
    // resolution: 1920x1080 has four digits and no word boundary before x.
    regex::Regex::new(r"(?i)\b(\d{1,2})x(\d{1,3})(?:[ ._-]*x?[ ._-]*(\d{1,3}))?\b").unwrap()
});
static RE_SEASON_WORD: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)\b(?:season|сезон\w*)[ ._-]*(\d{1,2})\b").unwrap()
});
static RE_S_DIR: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\bS(\d{1,2})\b").unwrap());
static RE_PLAIN_SEASON_DIR: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^\d{1,2}$").unwrap());
static RE_EPISODE_TOKEN: LazyLock<regex::Regex> = LazyLock::new(|| {
    // "E02", "Episode 2", "Серия 2", plus a second number for
    // "E01E02" / "E01-E02" style multi-episode names.
    regex::Regex::new(r"(?i)\b(?:episode|ep|e|серия|эпизод)[ ._-]*(\d{1,3})(?:[ ._-]*E?[ ._-]*(\d{1,3}))?\b")
        .unwrap()
});
/// CJK episode markers: `第02話`, `第02话`, `第2集`, spans `第01-02話`.
static RE_CJK_EPISODE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"第\s*(\d{1,3})\s*(?:[-–~]\s*(\d{1,3})\s*)?[話话集]").unwrap()
});
/// CJK season folders: `第2季`, `第2部`.
static RE_CJK_SEASON: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"第\s*(\d{1,2})\s*[季部]").unwrap());
static RE_NUM_LEADING: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^(\d{1,3})\b").unwrap());
static RE_NUM_TRAILING: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"[ ._-](\d{1,3})$").unwrap());
/// Dash-delimited episode numbers in the file name itself, used only when
/// no season folder says otherwise: "Show - 02", "02 - Show",
/// "Show - 02 - Title". The leading form is capped at 99 so movie titles
/// like "300 - Rise of an Empire" stay films.
static RE_DASH_EP_TRAILING: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|[\s._])-[\s._]*(\d{1,3})$").unwrap());
static RE_DASH_EP_LEADING: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)^(\d{1,3})[\s._]*-[\s._]*\S").unwrap());
static RE_DASH_EP_MIDDLE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)[\s._]-[\s._]*(\d{1,3})[\s._]+-[\s._]+\S").unwrap()
});
static RE_WEAK_STEM: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)^(?:cd|disc|dvd|part|pt)[ ._-]*\d{1,2}$").unwrap());

#[allow(clippy::too_many_arguments)]
pub async fn import_download(
    pool: &SqlitePool,
    data_dir: &Path,
    prep_cfg: &crate::services::prep::PrepConfig<'_>,
    download_id: i64,
    force: Option<ForceKind>,
    title_override: Option<String>,
    description_override: Option<String>,
    progress: Option<&ProgressHandle>,
) -> ApiResult<ImportOutcome> {
    let dl: Option<Download> =
        sqlx::query_as("SELECT * FROM downloads WHERE id = ?1")
            .bind(download_id)
            .fetch_optional(pool)
            .await?;
    let Some(dl) = dl else {
        return Err(ApiError::NotFound);
    };

    // Resolves the download inside Zef's filesystem; fails with the list of
    // checked paths when nothing can be found.
    let resolved = resolve_video_files(pool, data_dir, &dl).await?;
    let video_files = &resolved.files;

    let torrent_name = dl.name.as_str();
    let root = resolved.root.as_path();

    // A Zef-added download may be deleted from qBittorrent after the import,
    // so its library file must be an independent copy: a hardlink would keep
    // sharing the same disk blocks and deleting the source would free nothing.
    let force_copy = dl.zef_added != 0;

    // Decide the media kind (forced, or auto-detected from filenames) so the
    // progress UI can label counts as films vs episodes.
    let is_series = match force {
        Some(ForceKind::Series) => true,
        Some(ForceKind::Film) => false,
        None => video_files.iter().any(|p| parse_episode(p).is_some()),
    };
    let kind = Some(if is_series { "series" } else { "film" }.to_string());

    let total = video_files.len();
    if let Some(h) = progress {
        h.report(&ProgressUpdate { phase: "validating".into(), total, done: 0, current: None, kind: kind.clone() })
            .await;
    }
    validate_video_files(prep_cfg.ffprobe, video_files, progress, kind.clone()).await?;

    if let Some(h) = progress {
        h.report(&ProgressUpdate { phase: "importing".into(), total, done: 0, current: None, kind: kind.clone() })
            .await;
    }

    let outcome = if is_series {
        import_as_series(pool, data_dir, prep_cfg, video_files, root, torrent_name, title_override.as_deref(), description_override.as_deref(), force_copy, progress).await?
    } else {
        import_as_films(pool, data_dir, prep_cfg, video_files, root, torrent_name, title_override.as_deref(), description_override.as_deref(), force_copy, progress).await?
    };

    let state = if outcome.films_imported + outcome.series_imported > 0 {
        "imported"
    } else {
        "failed"
    };

    sqlx::query("UPDATE downloads SET imported = 1, import_state = ?1 WHERE id = ?2")
        .bind(state)
        .bind(download_id)
        .execute(pool)
        .await?;

    // Schedule (or cancel) removal of the source download. Only Zef-added
    // torrents are ever eligible — see services::cleanup.
    if state == "imported" {
        let days = settings::import_cleanup_days(pool).await?;
        if dl.zef_added != 0 && days > 0 {
            sqlx::query(
                "UPDATE downloads SET cleanup_after = datetime('now', '+' || ?1 || ' days')
                 WHERE id = ?2 AND (cleanup_state IS NULL OR cleanup_state <> 'deleted')",
            )
            .bind(days.to_string())
            .bind(download_id)
            .execute(pool)
            .await?;
            tracing::info!(
                "import: \"{}\" scheduled for removal from qBittorrent in {days} day(s)",
                dl.name
            );
        } else if days <= 0 {
            // Retention switched off: clear any earlier schedule so an
            // administrator's "never delete" is honoured.
            sqlx::query(
                "UPDATE downloads SET cleanup_after = NULL
                 WHERE id = ?1 AND (cleanup_state IS NULL OR cleanup_state <> 'deleted')",
            )
            .bind(download_id)
            .execute(pool)
            .await?;
        }
    }

    Ok(outcome)
}

pub async fn preview_download(
    pool: &SqlitePool,
    data_dir: &Path,
    download_id: i64,
) -> ApiResult<ImportPreview> {
    let dl: Option<Download> = sqlx::query_as("SELECT * FROM downloads WHERE id = ?1")
        .bind(download_id).fetch_optional(pool).await?;
    let Some(dl) = dl else { return Err(ApiError::NotFound) };

    let resolved = resolve_video_files(pool, data_dir, &dl).await?;
    let files = resolved.files;
    let is_series = files.iter().any(|p| parse_episode(p).is_some());
    let suggested_title = if is_series {
        series_title(&files, &resolved.root, &dl.name)
    } else {
        film_title(&files, &resolved.root, &dl.name)
    };
    Ok(ImportPreview {
        suggested_kind: if is_series { "series" } else { "film" }.into(),
        suggested_title,
        files: files.into_iter().map(|path| {
            let found = parse_episode(&path);
            PreviewFile { path: path.display().to_string(), season: found.map(|v| v.season), episode: found.map(|v| v.first) }
        }).collect(),
    })
}

async fn validate_video_files(
    ffprobe_path: &str,
    files: &[PathBuf],
    progress: Option<&ProgressHandle>,
    kind: Option<String>,
) -> ApiResult<()> {
    let total = files.len();
    for (i, file) in files.iter().enumerate() {
        ffprobe::probe(ffprobe_path, file).await.map_err(|e| {
            ApiError::bad_request(format!("Video validation failed for {}: {e}", file.display()))
        })?;
        if let Some(h) = progress {
            h.report(&ProgressUpdate {
                phase: "validating".into(),
                total,
                done: i + 1,
                current: file.file_name().map(|s| s.to_string_lossy().to_string()),
                kind: kind.clone(),
            })
            .await;
        }
    }
    Ok(())
}

/// Video files of a download plus diagnostic notes about skipped content.
#[derive(Debug, Default)]
struct Scan {
    files: Vec<PathBuf>,
    notes: Vec<String>,
}

/// A download location that was checked while resolving a torrent.
struct Checked {
    path: String,
    exists: bool,
    notes: Vec<String>,
}

struct ResolvedDownload {
    root: PathBuf,
    files: Vec<PathBuf>,
}

/// Ordered list of locations where the download may be visible to Zef.
///
/// Pure: the caller decides what exists. See the module docs for the order.
fn download_path_candidates(dl: &Download, map: &PathMap, data_dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let push = |p: PathBuf, out: &mut Vec<PathBuf>| {
        if !out.iter().any(|existing| existing == &p) {
            out.push(p);
        }
    };

    let content = dl
        .content_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let save = dl
        .save_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let name = dl.name.trim();

    // 1. The exact path reported by qBittorrent.
    if let Some(c) = content.as_ref() {
        push(c.clone(), &mut out);
        if let Some(mapped) = map.apply(c) {
            push(mapped, &mut out);
        }
    }

    // 2. Rebuilt from save_path + torrent name. Identical to `content_path`
    //    when the client reports it, but also correct when it does not
    //    (qBittorrent < 4.3) or reports an empty value.
    let rebuilt = save.as_ref().filter(|_| !name.is_empty()).map(|s| s.join(name));
    if let Some(b) = rebuilt.as_ref() {
        push(b.clone(), &mut out);
        if let Some(mapped) = map.apply(b) {
            push(mapped, &mut out);
        }
    }

    // 3. Zef's own download folder (`DATA_DIR/downloads`, see the storage
    //    layout in the README): same relative location below it.
    for base in [content.as_ref(), rebuilt.as_ref()].into_iter().flatten() {
        if let Some(rel) = save.as_ref().and_then(|s| base.strip_prefix(s).ok()) {
            push(data_dir.join("downloads").join(rel), &mut out);
        }
    }

    out
}

async fn resolve_video_files(
    pool: &SqlitePool,
    data_dir: &Path,
    dl: &Download,
) -> ApiResult<ResolvedDownload> {
    let spec = settings::qb_path_map(pool).await?;
    if !spec.trim().is_empty() {
        tracing::debug!("import: qBittorrent path mapping: {spec}");
    }
    let map = PathMap::parse(&spec);
    if !spec.trim().is_empty() && map.is_empty() {
        tracing::warn!("import: path mapping {spec:?} contains no usable FROM=TO rule");
    }
    let candidates = download_path_candidates(dl, &map, data_dir);

    if candidates.is_empty() {
        tracing::warn!(
            "import: download \"{}\" has no path at all (content_path={:?}, save_path={:?})",
            dl.name,
            dl.content_path,
            dl.save_path
        );
        return Err(ApiError::bad_request(
            "No video files found in this download: qBittorrent did not report a save_path or content_path for it",
        ));
    }

    let mut checked: Vec<Checked> = Vec::new();
    for candidate in &candidates {
        let exists = candidate.exists();
        tracing::debug!(
            "import: candidate {} exists={exists} ({})",
            candidate.display(),
            dl.name
        );
        let scan = if exists { scan_video_files(candidate) } else { Scan::default() };
        checked.push(Checked {
            path: candidate.display().to_string(),
            exists,
            notes: scan.notes,
        });
        if !scan.files.is_empty() {
            tracing::info!(
                "import: using {} for \"{}\" — {} video file(s)",
                candidate.display(),
                dl.name,
                scan.files.len()
            );
            return Ok(ResolvedDownload { root: candidate.clone(), files: scan.files });
        }
    }

    let summary = checked
        .iter()
        .map(|c| {
            let state = if c.exists { "found" } else { "not found" };
            let notes = if c.notes.is_empty() { String::new() } else { format!(" [{}]", c.notes.join("; ")) };
            format!("{} ({state}){notes}", c.path)
        })
        .collect::<Vec<_>>()
        .join(", ");

    if checked.iter().all(|c| !c.exists) {
        tracing::warn!(
            "import: no download path visible inside Zef for \"{}\" (content_path={:?}, save_path={:?}); checked: {summary}",
            dl.name,
            dl.content_path,
            dl.save_path
        );
        Err(ApiError::bad_request(format!(
            "No video files found in this download: none of its paths exist inside Zef (checked: {summary}). \
             Mount the qBittorrent download directory into Zef with the same path, or configure a path mapping \
             in Settings → qBittorrent (for example /downloads=/app/data/downloads)"
        )))
    } else {
        tracing::warn!(
            "import: paths exist but no video files were found for \"{}\": {summary}",
            dl.name
        );
        Err(ApiError::bad_request(format!(
            "No video files found in this download (checked: {summary})"
        )))
    }
}

/// Collect video files below `root`.
///
/// `root` may be a single video file (single-file torrent, `content_path`
/// points at the file) or a directory that is walked recursively
/// (multi-file torrent, `content_path` points at the folder). Hidden entries
/// and service files (samples, trailers, subtitles) are skipped; unreadable
/// subdirectories are reported instead of aborting the whole import.
fn scan_video_files(root: &Path) -> Scan {
    let mut scan = Scan::default();

    if root.is_file() {
        // An explicit single-file content path is taken as-is: it is the
        // whole torrent, so junk heuristics must not reject it.
        if is_video(root) {
            scan.files.push(root.to_path_buf());
        } else {
            scan.notes.push(format!("{} is not a video file", root.display()));
        }
        return scan;
    }

    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                tracing::warn!("import: cannot read {}: {e}", dir.display());
                scan.notes.push(format!("cannot read {}: {e}", dir.display()));
                continue;
            }
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.starts_with('.') {
                continue;
            }
            let comps: Vec<&str> = name.split(['.', '_', ' ', '-']).collect();
            if comps.iter().any(|c| JUNK_TOKENS.contains(c)) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                if depth + 1 > MAX_SCAN_DEPTH {
                    tracing::warn!("import: depth limit reached in {}", p.display());
                    scan.notes.push(format!("depth limit reached in {}", p.display()));
                    continue;
                }
                stack.push((p, depth + 1));
            } else if is_video(&p) {
                scan.files.push(p);
            }
        }
    }
    scan.files.sort();

    if scan.files.is_empty() {
        // Keep a trace of what *is* there: this turns "No video files found"
        // from a dead end into an actionable message.
        if let Ok(entries) = std::fs::read_dir(root) {
            let names: Vec<String> = entries
                .flatten()
                .take(10)
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            if !names.is_empty() {
                scan.notes.push(format!(
                    "{} contains no video files (entries: {})",
                    root.display(),
                    names.join(", ")
                ));
            } else {
                scan.notes.push(format!("{} is empty", root.display()));
            }
        }
    }

    tracing::debug!(
        "import: scanned {} → {} video file(s)",
        root.display(),
        scan.files.len()
    );
    scan
}

fn is_video(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| VIDEO_EXTS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

/// A parsed episode reference: season number plus the inclusive range of
/// episodes one file covers (`S01E01E02` spans E01..=E02).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EpisodeRef {
    season: i64,
    first: i64,
    last: i64,
}

/// Season/episode of a file from its own name or its parent folders.
///
/// Recognises `S01E02` (also `S01.E02`, `S01 E02`), `1x02`, an episode token
/// (`E02`, `Ep2`, `Episode 2`, `Серия 2`), the CJK marker `第02話`, bare
/// episode numbers inside a season folder (`Season 1/01.mkv`) and, without a
/// season folder, a dash-delimited number (`Show - 02.mkv` → season 1).
/// Multi-episode names (`S01E01E02`, `E01-E02`, `第01-02話`) yield the whole
/// range. Returns `None` for plain movies, so resolution-only patterns like
/// `1920x1080` or a `2021` folder never count as an episode.
fn parse_episode(p: &Path) -> Option<EpisodeRef> {
    let name = p.file_name()?.to_string_lossy().to_string();
    let stem = p.file_stem()?.to_string_lossy().to_string();
    // Season from the parent folders: "Season 1", "S01", "Сезон 1", "1", "第2季".
    let dir_season = season_from_dirs(p);

    // 1. S01E02 / S01.E02 / S01 E02 (+ multi-episode continuation)
    if let Some(c) = RE_SXE.captures(&name) {
        let season: i64 = c[1].parse().ok()?;
        let first: i64 = c[2].parse().ok()?;
        if (1..=99).contains(&season) && (1..=999).contains(&first) {
            return Some(span(&c, 3, season, first));
        }
    }
    // 2. 1x02 — never matches a resolution: those have four digits (1920x1080).
    if let Some(c) = RE_NXN.captures(&name) {
        let season: i64 = c[1].parse().ok()?;
        let first: i64 = c[2].parse().ok()?;
        if (1..=99).contains(&season) && (1..=999).contains(&first) {
            return Some(span(&c, 3, season, first));
        }
    }
    // 3. CJK episode marker in the file name: "第02話", season from folders.
    if let Some(c) = RE_CJK_EPISODE.captures(&name) {
        let first: i64 = c[1].parse().ok()?;
        if (1..=999).contains(&first) {
            return Some(span(&c, 2, dir_season.unwrap_or(1), first));
        }
    }
    // 4. Episode token in the file name, season inherited from the folder.
    if let Some(c) = RE_EPISODE_TOKEN.captures(&name) {
        let first: i64 = c[1].parse().ok()?;
        if (1..=999).contains(&first) {
            return Some(span(&c, 2, dir_season.unwrap_or(1), first));
        }
    }
    // 5. Bare episode number inside a season folder: "01.mkv", "Show - 01.mkv".
    if let (Some(season), Some(episode)) = (dir_season, number_from_stem(&stem)) {
        return Some(EpisodeRef {
            season,
            first: episode,
            last: episode,
        });
    }
    // 6. No season folder, but the name is dash-delimited around a number:
    // "Show - 02.mkv" is an episode of season 1, not a movie.
    if let Some(episode) = dash_number_from_stem(&stem) {
        return Some(EpisodeRef {
            season: dir_season.unwrap_or(1),
            first: episode,
            last: episode,
        });
    }
    None
}

/// First episode plus an optional continuation group (capture `cont` of the
/// matched regex) forming an inclusive multi-episode range.
fn span(c: &regex::Captures<'_>, cont: usize, season: i64, first: i64) -> EpisodeRef {
    let last = c
        .get(cont)
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .filter(|n| (1..=999).contains(n))
        .map(|n| n.max(first))
        .unwrap_or(first);
    EpisodeRef {
        season,
        first,
        last,
    }
}

/// Nearest season folder above `p`, within [MAX_PARENT_DEPTH] levels.
fn season_from_dirs(p: &Path) -> Option<i64> {
    let mut dir = p.parent();
    let mut depth = 0;
    while let Some(d) = dir {
        if depth >= MAX_PARENT_DEPTH {
            break;
        }
        if let Some(n) = d.file_name().and_then(|s| season_from_name(&s.to_string_lossy())) {
            return Some(n);
        }
        dir = d.parent();
        depth += 1;
    }
    None
}

fn season_from_name(name: &str) -> Option<i64> {
    for re in [&*RE_SEASON_WORD, &*RE_S_DIR, &*RE_CJK_SEASON] {
        if let Some(n) = re
            .captures(name)
            .and_then(|c| c[1].parse::<i64>().ok())
            .filter(|n| (1..=99).contains(n))
        {
            return Some(n);
        }
    }
    if RE_PLAIN_SEASON_DIR.is_match(name)
        && let Ok(n) = name.parse::<i64>()
        && (1..=99).contains(&n)
    {
        return Some(n);
    }
    None
}

/// Episode number embedded in a file stem: "01 - Title" or "Title - 01".
/// Four-digit years and resolutions are rejected by the boundary rules.
fn number_from_stem(stem: &str) -> Option<i64> {
    for re in [&*RE_NUM_LEADING, &*RE_NUM_TRAILING] {
        if let Some(n) = re
            .captures(stem)
            .and_then(|c| c[1].parse::<i64>().ok())
            .filter(|n| (1..=999).contains(n))
        {
            return Some(n);
        }
    }
    None
}

/// Episode number isolated by dashes from the rest of the title:
/// "Show - 02", "02 - Show", "Show - 02 - Title". Unlike
/// [`number_from_stem`] this works without a season folder, so a pack that
/// ships `Show - 01.mkv` directly (no `Season N` directory) still imports
/// as episodes. The leading form is capped at 99 to keep movie titles such
/// as "300 - Rise of an Empire" out of the series path.
fn dash_number_from_stem(stem: &str) -> Option<i64> {
    if let Some(n) = RE_DASH_EP_TRAILING
        .captures(stem)
        .and_then(|c| c[1].parse::<i64>().ok())
        .filter(|n| (1..=999).contains(n))
    {
        return Some(n);
    }
    if let Some(n) = RE_DASH_EP_LEADING
        .captures(stem)
        .and_then(|c| c[1].parse::<i64>().ok())
        .filter(|n| (1..=99).contains(n))
    {
        return Some(n);
    }
    RE_DASH_EP_MIDDLE
        .captures(stem)
        .and_then(|c| c[1].parse::<i64>().ok())
        .filter(|n| (1..=999).contains(n))
}

/// Clean a raw filename stem into a readable title.
fn clean_title(raw: &str) -> String {
    let stem = raw.trim();
    // Remove extension handled by caller; strip episode/season tokens, year, tags.
    let re_year = regex::Regex::new(r"(?i)\b(19|20)\d{2}\b").unwrap();
    let re_ep = regex::Regex::new(r"(?i)\bS\d{1,2}[ ._-]*E\d{1,3}\b").unwrap();
    let re_season = regex::Regex::new(r"(?i)\b(?:season|сезон\w*)[ ._-]*\d{1,2}\b").unwrap();
    let re_season_short = regex::Regex::new(r"(?i)\bS\d{1,2}\b").unwrap();
    let re_res = regex::Regex::new(r"(?i)\b(2160p|1080p|720p|480p|360p|4k|8k)\b").unwrap();
    let re_codec = regex::Regex::new(r"(?i)\b(x264|h264|h265|hevc|x265|av1|aac|eac3|ddp|dts|ac3|hdrip|bdrip|webrip|web-?dl|bluray|blu-ray|remux|hdtv)\b").unwrap();
    // Release-group and language tags, including common Russian voiceover tags.
    let re_group = regex::Regex::new(r"(?i)\b(yify|eztv|rarbg|ettv|fgt|nxt|amzn|nf|proper|repack|extended|unrated|imax|mvo|dvo|tvvo|hdvo|ldvo|los|vo|rus|ru)\b").unwrap();

    let mut s = re_year.replace_all(stem, " ").to_string();
    s = re_ep.replace_all(&s, " ").to_string();
    s = re_season.replace_all(&s, " ").to_string();
    s = re_season_short.replace_all(&s, " ").to_string();
    s = re_res.replace_all(&s, " ").to_string();
    s = re_codec.replace_all(&s, " ").to_string();
    s = re_group.replace_all(&s, " ").to_string();
    s = s.replace(['.', '_', '(', ')', '[', ']'], " ");
    let cleaned = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        stem.to_string()
    } else {
        cleaned
    }
}

/// True when a label says nothing about the title: a bare number or a
/// part marker such as "CD1".
fn is_weak_label(label: &str) -> bool {
    let t = label.trim();
    t.is_empty()
        || t.chars().all(|c| c.is_ascii_digit())
        || RE_WEAK_STEM.is_match(t)
}

fn is_season_dir_name(name: &str) -> bool {
    season_from_name(name).is_some()
}

/// First window of `len` consecutive episode numbers that are all free in
/// `used`, scanning from 1 upward. A multi-episode file (`S01E01E02`)
/// needs its numbers side by side, so on a collision the whole span moves
/// to the next free window instead of being torn apart.
fn next_free_block(
    used: &std::collections::HashSet<i64>,
    len: i64,
) -> std::ops::RangeInclusive<i64> {
    let len = len.max(1);
    let mut start = 1i64;
    loop {
        let end = start + len - 1;
        if (start..=end).all(|n| !used.contains(&n)) {
            return start..=end;
        }
        start += 1;
    }
}

fn is_generic_dir_name(name: &str) -> bool {
    GENERIC_DIR_NAMES.contains(&name.trim().to_lowercase().as_str())
}

/// Title candidate from the folders between a file and the download root
/// (season folders and generic container names are skipped).
fn title_from_dirs(files: &[PathBuf], root: &Path) -> Option<String> {
    for file in files.iter().take(3) {
        let mut dir = file.parent();
        let mut depth = 0;
        while let Some(d) = dir {
            if depth >= MAX_PARENT_DEPTH || d == root || !d.starts_with(root) {
                break;
            }
            if let Some(name) = d.file_name().map(|s| s.to_string_lossy().to_string())
                && !is_season_dir_name(&name)
                && !is_generic_dir_name(&name)
            {
                let cleaned = clean_title(&name);
                if !is_weak_label(&cleaned) {
                    return Some(cleaned);
                }
            }
            dir = d.parent();
            depth += 1;
        }
    }
    None
}

/// Suggested title for a series: show folder → torrent name → file name.
fn series_title(files: &[PathBuf], root: &Path, torrent_name: &str) -> String {
    if let Some(t) = title_from_dirs(files, root) {
        return t;
    }
    let from_torrent = clean_title(torrent_name);
    if !is_weak_label(&from_torrent) {
        return from_torrent;
    }
    if let Some(stem) = files.first().and_then(|f| f.file_stem()) {
        let from_stem = clean_title(&stem.to_string_lossy());
        if !is_weak_label(&from_stem) {
            return from_stem;
        }
    }
    "Series".into()
}

/// Suggested title for a movie: file name → folder → torrent name.
fn film_title(files: &[PathBuf], root: &Path, torrent_name: &str) -> String {
    let file = &files[0];
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let from_stem = clean_title(&stem);
    if !is_weak_label(&from_stem) {
        return from_stem;
    }
    if let Some(t) = title_from_dirs(files, root) {
        return t;
    }
    let from_torrent = clean_title(torrent_name);
    if !is_weak_label(&from_torrent) {
        return from_torrent;
    }
    if !from_stem.is_empty() {
        from_stem
    } else {
        "Movie".into()
    }
}

fn find_poster_in_dir(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let candidates = ["poster", "cover", "folder", "fanart", "movie", "backdrop"];
    for cand in candidates {
        for ext in IMAGE_EXTS {
            let p = dir.join(format!("{cand}.{ext}"));
            if p.exists() {
                return Some(p);
            }
        }
    }
    // fallback: any image in the root of the dir
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file()
                && p.extension()
                    .and_then(|x| x.to_str())
                    .map(|x| IMAGE_EXTS.contains(&x.to_lowercase().as_str()))
                    .unwrap_or(false)
            {
                return Some(p);
            }
        }
    }
    None
}

/// Nearest poster at or above `file`, never leaving the download root.
fn find_poster_near(file: &Path, root: &Path) -> Option<PathBuf> {
    let mut dir = file.parent();
    let mut depth = 0;
    while let Some(d) = dir {
        if depth > MAX_PARENT_DEPTH || !d.starts_with(root) {
            break;
        }
        if let Some(poster) = find_poster_in_dir(d) {
            return Some(poster);
        }
        dir = d.parent();
        depth += 1;
    }
    None
}

async fn copy_poster(data_dir: &Path, source: Option<PathBuf>, force_copy: bool) -> ApiResult<Option<String>> {
    let Some(src) = source else { return Ok(None) };
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_string();
    let posters_dir = data_dir.join("posters");
    std::fs::create_dir_all(&posters_dir).ok();
    let uuid = Uuid::new_v4().to_string();
    let rel = format!("{uuid}.{ext}");
    let dst = posters_dir.join(rel.clone());
    if link_or_copy(&src, &dst, force_copy).await {
        Ok(Some(rel))
    } else {
        Ok(None)
    }
}

/// Try to hardlink; fall back to copy. Returns success.
///
/// The source (the qBittorrent download) is only ever read, never moved or
/// deleted, so seeding keeps working after an import. `force_copy` bypasses
/// the hardlink: the caller intends to delete the source later, and a
/// hardlink would neither free its disk space nor survive as an independent
/// file.
async fn link_or_copy(src: &Path, dst: &Path, force_copy: bool) -> bool {
    if !force_copy && std::fs::hard_link(src, dst).is_ok() {
        return true;
    }
    tokio::fs::copy(src, dst).await.is_ok()
}


#[allow(clippy::too_many_arguments)]
async fn import_as_films(
    pool: &SqlitePool,
    data_dir: &Path,
    prep_cfg: &crate::services::prep::PrepConfig<'_>,
    files: &[PathBuf],
    root: &Path,
    torrent_name: &str,
    title_override: Option<&str>,
    description_override: Option<&str>,
    force_copy: bool,
    progress: Option<&ProgressHandle>,
) -> ApiResult<ImportOutcome> {
    let films_dir = data_dir.join("films");
    std::fs::create_dir_all(&films_dir).ok();
    let mut count = 0;
    let mut film_ids = Vec::new();
    let total = files.len();
    for f in files {
        let src_ext = f.extension().and_then(|e| e.to_str()).unwrap_or("mkv").to_lowercase();
        let uuid = Uuid::new_v4().to_string();
        let dest = films_dir.join(format!("{uuid}.{src_ext}"));
        let hls_dir = films_dir.join(format!("{uuid}.hls"));
        let label = f.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();

        // All fallible work of one iteration. If any step fails, free
        // everything this iteration created — the source copy, the HLS
        // package and its `.partial` staging folder — before propagating:
        // a failed or cancelled import must not leak files that no library
        // row points at.
        let iteration: ApiResult<()> = async {
            let probe = ffprobe::probe(prep_cfg.ffprobe, f).await.ok();
            if !link_or_copy(f, &dest, force_copy).await {
                return Err(ApiError::bad_request(format!("Failed to link or copy file {}", f.display())));
            }
            let Some(probe) = probe else { return Err(ApiError::bad_request(format!("No probe result for {}", f.display()))) };
            let max_height = settings::transcoding(pool, &crate::config::Config::from_env()).await?.max_resolution;
            let threads = settings::get_i64(pool, settings::KEY_FFMPEG_THREADS).await?;
            let (preset, crf) = settings::ffmpeg_encode_params(pool).await?;
            let h = progress.cloned(); let name = label.clone(); let kind = Some("film".to_string());
            let control = progress.and_then(|h| h.control.clone());
            crate::services::prep::prepare_package(prep_cfg, data_dir, &dest, &hls_dir, &probe, max_height, preset.as_str(), crf.as_str(), threads, control.as_ref(), move |_secs, pct| {
                let h = h.clone(); let name = name.clone(); let kind = kind.clone(); Box::pin(async move { if let (Some(h), Some(pct)) = (h, pct) { h.report(&ProgressUpdate { phase: "preparing_hls".into(), total, done: count, current: Some(format!("{name} — {pct:.0}%")), kind }).await; } })
            }).await?;
            if let Some(h) = progress {
                h.report(&ProgressUpdate {
                    phase: "importing".into(),
                    total,
                    done: count + 1,
                    current: Some(label),
                    kind: None,
                })
                .await;
            }

            let duration = probe.duration.map(|d| d as i64);
            let container = probe.container.clone();

            let title = title_override
                .map(str::to_string)
                .unwrap_or_else(|| film_title(std::slice::from_ref(f), root, torrent_name));
            let poster_src = find_poster_near(f, root);
            let poster = copy_poster(data_dir, poster_src, force_copy).await?;
            let original_name = f.file_name().map(|s| s.to_string_lossy().to_string());
            let rel_dest = dest.strip_prefix(data_dir).unwrap_or(&dest).to_string_lossy().to_string();

            sqlx::query(
                "INSERT INTO films (id, title, description, year, duration_seconds, file_path, original_name, container_format, poster_path)
                 VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8)",
            )
            .bind(&uuid)
            .bind(&title)
            .bind(description_override)
            .bind(duration)
            .bind(&rel_dest)
            .bind(original_name)
            .bind(container)
            .bind(poster)
            .execute(pool)
            .await?;
            // Store the size the player actually receives (display geometry,
            // capped and evened), never the raw coded size of the source.
            let (out_w, out_h) = crate::services::media::preparer::output_dimensions(&probe, max_height);
            sqlx::query("INSERT INTO prepared_media (media_type, media_id, hls_path, video_codec, audio_codec, width, height) VALUES ('film', ?1, ?2, ?3, ?4, ?5, ?6)")
                .bind(&uuid).bind(hls_dir.strip_prefix(data_dir).unwrap_or(&hls_dir).to_string_lossy().to_string())
                .bind("h264").bind("aac").bind(out_w).bind(out_h).execute(pool).await?;
            Ok(())
        }
        .await;
        if let Err(e) = iteration {
            let _ = tokio::fs::remove_file(&dest).await;
            let _ = tokio::fs::remove_dir_all(&hls_dir).await;
            let _ = tokio::fs::remove_dir_all(format!("{}.partial", hls_dir.display())).await;
            return Err(e);
        }
        count += 1;
        film_ids.push(uuid);
    }
    Ok(ImportOutcome { films_imported: count, series_imported: 0, film_ids, series_ids: Vec::new() })
}

#[allow(clippy::too_many_arguments)]
async fn import_as_series(
    pool: &SqlitePool,
    data_dir: &Path,
    prep_cfg: &crate::services::prep::PrepConfig<'_>,
    files: &[PathBuf],
    root: &Path,
    torrent_name: &str,
    title_override: Option<&str>,
    description_override: Option<&str>,
    force_copy: bool,
    progress: Option<&ProgressHandle>,
) -> ApiResult<ImportOutcome> {
    if files.is_empty() {
        return Err(ApiError::bad_request("No episode files found"));
    }

    let series_id = Uuid::new_v4().to_string();
    let series_dir = data_dir.join("serials").join(&series_id);
    std::fs::create_dir_all(&series_dir).ok();

    // Prefer an explicit title, then the show folder / torrent name; the
    // episode file name itself is only a fallback ("01.mkv" is not a title).
    let title = title_override
        .map(str::to_string)
        .unwrap_or_else(|| series_title(files, root, torrent_name));
    let poster_src = find_poster_near(&files[0], root);
    let poster = copy_poster(data_dir, poster_src, force_copy).await?;

    sqlx::query("INSERT INTO series (id, title, description, year, poster_path) VALUES (?1, ?2, ?3, NULL, ?4)")
        .bind(&series_id)
        .bind(&title)
        .bind(description_override)
        .bind(&poster)
        .execute(pool)
        .await?;

    let mut episodes = 0usize;
    let mut season_ids: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
    // (season_id, number) is UNIQUE: packs may repeat an episode (qualities,
    // multi-part rips) or contain files without a parseable number. Neither
    // may abort the import, so collisions get the next free number — for a
    // multi-episode file the whole span moves to a free window of the same
    // length rather than being torn apart.
    let mut used_numbers: std::collections::HashMap<i64, std::collections::HashSet<i64>> =
        std::collections::HashMap::new();

    for (count, f) in files.iter().enumerate() {
        let parsed = parse_episode(f);
        let season_no = parsed.map(|r| r.season).unwrap_or(1);
        let used = used_numbers.entry(season_no).or_default();
        // Numbers this file occupies: its own range while still free,
        // otherwise a free window of the same length; a file without a
        // parseable number takes the next free single number.
        let numbers: Vec<i64> = match parsed {
            Some(r) if (r.first..=r.last).all(|n| !used.contains(&n)) => (r.first..=r.last).collect(),
            Some(r) => {
                let window = next_free_block(used, r.last - r.first + 1);
                tracing::warn!(
                    "import: {} duplicates S{:02}E{:02}-{:02}, storing it as episodes {}-{}",
                    f.display(),
                    season_no,
                    r.first,
                    r.last,
                    window.start(),
                    window.end()
                );
                window.collect()
            }
            None => next_free_block(used, 1).collect(),
        };
        for &n in &numbers {
            used.insert(n);
        }
        let season_id = match season_ids.get(&season_no) {
            Some(id) => id.clone(),
            None => {
                let id = Uuid::new_v4().to_string();
                sqlx::query("INSERT INTO seasons (id, series_id, number) VALUES (?1, ?2, ?3)")
                    .bind(&id)
                    .bind(&series_id)
                    .bind(season_no)
                    .execute(pool)
                    .await?;
                season_ids.insert(season_no, id.clone());
                id
            }
        };

        let src_ext = f.extension().and_then(|e| e.to_str()).unwrap_or("mkv").to_lowercase();
        // One physical file and one HLS package per source file; every
        // episode row of a multi-episode span points at them.
        let package_id = Uuid::new_v4().to_string();
        let season_dir = series_dir.join(format!("Season {:02}", season_no));
        let dest = season_dir.join(format!("{package_id}.{src_ext}"));
        let hls_dir = season_dir.join(format!("{package_id}.hls"));
        let label = f.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();

        // All fallible work of one iteration. On failure the files this
        // iteration created are freed before the error propagates, and a
        // show that never produced a single episode is rolled back whole
        // instead of staying in the library as an empty row.
        let iteration: ApiResult<()> = async {
            std::fs::create_dir_all(&season_dir).ok();
            let probe = ffprobe::probe(prep_cfg.ffprobe, f).await.ok();
            if !link_or_copy(f, &dest, force_copy).await {
                return Err(ApiError::bad_request(format!("Failed to link or copy file {}", f.display())));
            }
            let Some(probe) = probe else { return Err(ApiError::bad_request(format!("No probe result for {}", f.display()))) };
            let max_height = settings::transcoding(pool, &crate::config::Config::from_env()).await?.max_resolution;
            let threads = settings::get_i64(pool, settings::KEY_FFMPEG_THREADS).await?;
            let (preset, crf) = settings::ffmpeg_encode_params(pool).await?;
            let h = progress.cloned(); let name = label.clone(); let kind = Some("series".to_string()); let series_total = files.len();
            let control = progress.and_then(|h| h.control.clone());
            crate::services::prep::prepare_package(prep_cfg, data_dir, &dest, &hls_dir, &probe, max_height, preset.as_str(), crf.as_str(), threads, control.as_ref(), move |_secs, pct| {
                let h = h.clone(); let name = name.clone(); let kind = kind.clone(); Box::pin(async move { if let (Some(h), Some(pct)) = (h, pct) { h.report(&ProgressUpdate { phase: "preparing_hls".into(), total: series_total, done: count, current: Some(format!("{name} — {pct:.0}%")), kind }).await; } })
            }).await?;
            if let Some(h) = progress {
                h.report(&ProgressUpdate {
                    phase: "importing".into(),
                    total: files.len(),
                    done: count + 1,
                    current: Some(label.clone()),
                    kind: None,
                })
                .await;
            }

            let duration = probe.duration.map(|d| d as i64);
            let container = probe.container.clone();
            let original_name = f.file_name().map(|s| s.to_string_lossy().to_string());
            let rel_dest = dest.strip_prefix(data_dir).unwrap_or(&dest).to_string_lossy().to_string();

            if let Some(h) = progress {
                h.report(&ProgressUpdate {
                    phase: "posters".into(),
                    total: files.len(),
                    done: count + 1,
                    current: Some(format!("{label} — постер")),
                    kind: None,
                })
                .await;
            }

            let rel_hls = hls_dir
                .strip_prefix(data_dir)
                .unwrap_or(&hls_dir)
                .to_string_lossy()
                .to_string();
            let (out_w, out_h) = crate::services::media::preparer::output_dimensions(&probe, max_height);

            // One row per episode number: a multi-episode file (S01E01E02)
            // yields several records sharing the same source file and HLS
            // package, each with its own poster.
            for &ep_no in &numbers {
                let episode_id = Uuid::new_v4().to_string();
                // A poster is part of the episode record, not something the UI
                // generates on page open. Failure must not fail the import.
                let poster_name = format!("episode-{episode_id}");
                let poster_path = match crate::services::posters::generate_episode_poster(
                    prep_cfg.ffmpeg,
                    &dest,
                    &data_dir.join("posters"),
                    &poster_name,
                    probe.duration,
                )
                .await
                {
                    Ok(name) => Some(name),
                    Err(e) => {
                        tracing::warn!("poster generation failed for {}: {e}", f.display());
                        None
                    }
                };

                sqlx::query(
                    "INSERT INTO episodes (id, season_id, number, title, duration_seconds, file_path, original_name, container_format, poster_path)
                     VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8)",
                )
                .bind(&episode_id)
                .bind(&season_id)
                .bind(ep_no)
                .bind(duration)
                .bind(&rel_dest)
                .bind(&original_name)
                .bind(&container)
                .bind(poster_path)
                .execute(pool)
                .await?;
                sqlx::query("INSERT INTO prepared_media (media_type, media_id, hls_path, video_codec, audio_codec, width, height) VALUES ('episode', ?1, ?2, ?3, ?4, ?5, ?6)")
                    .bind(&episode_id).bind(&rel_hls)
                    .bind("h264").bind("aac").bind(out_w).bind(out_h).execute(pool).await?;
                episodes += 1;
            }
            Ok(())
        }
        .await;
        if let Err(e) = iteration {
            let _ = tokio::fs::remove_file(&dest).await;
            let _ = tokio::fs::remove_dir_all(&hls_dir).await;
            let _ = tokio::fs::remove_dir_all(format!("{}.partial", hls_dir.display())).await;
            if episodes == 0 {
                // Nothing of this show was imported: drop the row, its
                // poster and the folder rather than leaving an empty series.
                let _ = super::delete_series(pool, &series_id).await;
                if let Some(p) = &poster {
                    crate::services::storage::remove_owned_file(data_dir, p);
                }
                let _ = tokio::fs::remove_dir_all(&series_dir).await;
            }
            return Err(e);
        }
    }

    Ok(ImportOutcome { films_imported: 0, series_imported: episodes, film_ids: Vec::new(), series_ids: vec![series_id] })
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- helpers ----------------------------------------------------------

    /// Local preparation: system FFprobe/FFmpeg, no external transcoder.
    fn local_prep() -> crate::services::prep::PrepConfig<'static> {
        crate::services::prep::PrepConfig {
            ffprobe: "ffprobe",
            ffmpeg: "ffmpeg",
            video_encoder: zef_media::prep::ENCODER_X264,
            transcoder: None,
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("zef-importer-{tag}-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&p).expect("temp dir");
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_file(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, b"placeholder").expect("write");
    }

    fn sample_download(name: &str, save_path: &str, content_path: &str) -> Download {
        Download {
            id: 1,
            hash: Some("0123456789abcdef0123456789abcdef".into()),
            name: name.into(),
            magnet_url: None,
            save_path: Some(save_path.into()),
            content_path: Some(content_path.into()),
            status: "uploading".into(),
            progress: 100.0,
            downloaded_size: 0,
            total_size: 0,
            download_speed: 0,
            upload_speed: 0,
            ratio: 1.0,
            eta_seconds: None,
            seeds: 1,
            leeches: 0,
            category: Some(String::new()),
            imported: 0,
            import_state: None,
            zef_added: 0,
            cleanup_after: None,
            cleanup_state: None,
            added_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// One connection so every query hits the same in-memory database.
    async fn test_pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("sqlite");
        sqlx::migrate!("./migrations").run(&pool).await.expect("migrations");
        pool
    }

    async fn insert_download(pool: &SqlitePool, name: &str, save: &Path, content: &Path) -> i64 {
        insert_download_as(pool, name, save, content, 0).await
    }

    /// Insert a download, optionally marked as added through Zef.
    async fn insert_download_as(
        pool: &SqlitePool,
        name: &str,
        save: &Path,
        content: &Path,
        zef_added: i64,
    ) -> i64 {
        let res = sqlx::query(
            "INSERT INTO downloads (name, save_path, content_path, status, progress, zef_added)
             VALUES (?1, ?2, ?3, 'uploading', 100, ?4)",
        )
        .bind(name)
        .bind(save.to_string_lossy().to_string())
        .bind(content.to_string_lossy().to_string())
        .bind(zef_added)
        .execute(pool)
        .await
        .expect("insert download");
        res.last_insert_rowid()
    }

    async fn set_cleanup_days(pool: &SqlitePool, days: i64) {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES ('import_cleanup_days', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(days.to_string())
        .execute(pool)
        .await
        .expect("set retention");
    }

    /// Inode of a file; `None` on platforms without inode metadata.
    fn inode(p: &Path) -> Option<u64> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(p).ok().map(|m| m.ino())
        }
        #[cfg(not(unix))]
        {
            let _ = p;
            None
        }
    }

    async fn set_path_map(pool: &SqlitePool, spec: &str) {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES ('qb_path_map', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(spec)
        .execute(pool)
        .await
        .expect("insert path map");
    }

    fn have_ffmpeg() -> bool {
        ["ffmpeg", "ffprobe"].iter().all(|bin| {
            std::process::Command::new(bin)
                .arg("-version")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        })
    }

    /// A real, tiny, decodable video so ffprobe validation passes.
    fn make_video(dest: &Path) {
        std::fs::create_dir_all(dest.parent().expect("parent")).expect("mkdir");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y", "-v", "error",
                "-f", "lavfi", "-i", "testsrc=duration=0.2:size=64x48:rate=10",
                "-c:v", "mpeg4", "-pix_fmt", "yuv420p",
            ])
            .arg(dest)
            .status()
            .expect("ffmpeg must be on PATH for this test");
        assert!(status.success(), "ffmpeg failed to create {}", dest.display());
    }

    /// A browser-safe MP4 (H.264): should require no conversion at import.
    fn make_browser_video(dest: &Path) {
        std::fs::create_dir_all(dest.parent().expect("parent")).expect("mkdir");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y", "-v", "error",
                "-f", "lavfi", "-i", "testsrc=duration=0.2:size=64x48:rate=10",
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
                "-movflags", "+faststart",
            ])
            .arg(dest)
            .status()
            .expect("ffmpeg must be on PATH for this test");
        assert!(status.success(), "ffmpeg failed to create {}", dest.display());
    }

    // ---- video file detection --------------------------------------------

    #[test]
    fn recognizes_common_video_extensions_and_rejects_service_files() {
        for ext in [
            "mkv", "mp4", "m4v", "avi", "webm", "mov", "ts", "m2ts", "mts",
            "mpg", "mpeg", "wmv", "flv", "3gp", "vob", "ogv", "m2v", "rmvb",
            "mxf", "divx",
        ] {
            assert!(is_video(Path::new(&format!("Movie.{ext}"))), "{ext}");
            assert!(is_video(Path::new(&format!("Movie.{}", ext.to_uppercase()))), "{ext} upper");
        }
        for f in [
            "Movie.nfo", "Movie.srt", "Movie.mkv.part", "Movie.mkv.!qB",
            "Movie.jpg", "Movie", "Movie.txt", "Movie.zzz",
        ] {
            assert!(!is_video(Path::new(f)), "{f} must not count as video");
        }
    }

    #[test]
    fn single_video_file_is_used_directly() {
        let tmp = TempDir::new("single-file");
        let file = tmp.path().join("Wrath.of.Man.2021.MVO.mkv");
        write_file(&file);

        let scan = scan_video_files(&file);
        assert_eq!(scan.files, vec![file.clone()]);
        assert!(scan.notes.is_empty());

        let txt = tmp.path().join("readme.txt");
        write_file(&txt);
        let scan = scan_video_files(&txt);
        assert!(scan.files.is_empty());
        assert!(!scan.notes.is_empty(), "a non-video content_path is reported");
    }

    #[test]
    fn missing_or_undecodable_roots_yield_no_files_without_panicking() {
        let tmp = TempDir::new("missing");
        assert!(scan_video_files(&tmp.path().join("absent.mkv")).files.is_empty());
        assert!(scan_video_files(&tmp.path().join("absent-dir")).files.is_empty());
    }

    #[test]
    fn multi_folder_download_is_scanned_recursively_without_service_files() {
        let tmp = TempDir::new("multi");
        let root = tmp.path().join("Movie.Pack.1080p");
        write_file(&root.join("CD1/Movie.One.2020.mkv"));
        write_file(&root.join("CD2/Movie.Two.2021.mkv"));
        write_file(&root.join("sample/sample.mkv"));
        write_file(&root.join("extras/extra.mkv"));
        write_file(&root.join("Subs/movie.srt"));
        write_file(&root.join("Subs/movie.mkv"));
        write_file(&root.join(".hidden/hidden.mkv"));
        write_file(&root.join("poster.jpg"));
        write_file(&root.join("Movie.Pack.2021.nfo"));

        let scan = scan_video_files(&root);
        let names: Vec<String> = scan
            .files
            .iter()
            .map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "CD1/Movie.One.2020.mkv".to_string(),
                "CD2/Movie.Two.2021.mkv".to_string(),
            ]
        );
    }

    #[test]
    fn existing_directory_without_video_files_reports_a_note() {
        let tmp = TempDir::new("novideo");
        let root = tmp.path().join("Torrent");
        write_file(&root.join("readme.nfo"));

        let scan = scan_video_files(&root);
        assert!(scan.files.is_empty());
        assert!(
            scan.notes.iter().any(|n| n.contains("no video files")),
            "notes: {:?}",
            scan.notes
        );
    }

    // ---- path candidates --------------------------------------------------

    #[test]
    fn candidates_prefer_the_reported_path_then_the_mapping() {
        let data_dir = Path::new("/app/data");
        let map = PathMap::parse("/host/downloads=/app/data/downloads");

        // Single-file torrent: content_path points at the file itself.
        let dl = sample_download(
            "Wrath.of.Man.2021.MVO.mkv",
            "/host/downloads/",
            "/host/downloads/Wrath.of.Man.2021.MVO.mkv",
        );
        assert_eq!(
            download_path_candidates(&dl, &map, data_dir),
            vec![
                PathBuf::from("/host/downloads/Wrath.of.Man.2021.MVO.mkv"),
                PathBuf::from("/app/data/downloads/Wrath.of.Man.2021.MVO.mkv"),
            ]
        );

        // Multi-file torrent: content_path points at the folder.
        let dl = sample_download("Movie.Pack", "/host/downloads/", "/host/downloads/Movie.Pack");
        assert_eq!(
            download_path_candidates(&dl, &map, data_dir),
            vec![
                PathBuf::from("/host/downloads/Movie.Pack"),
                PathBuf::from("/app/data/downloads/Movie.Pack"),
            ]
        );
    }

    #[test]
    fn candidates_rebuild_the_path_when_content_path_is_missing() {
        let data_dir = Path::new("/app/data");
        let dl = sample_download("Show/Season 1/01.mkv", "/dl/", "");
        let candidates = download_path_candidates(&dl, &PathMap::parse(""), data_dir);
        assert_eq!(candidates[0], PathBuf::from("/dl/Show/Season 1/01.mkv"));
        assert!(candidates.contains(&PathBuf::from(
            "/app/data/downloads/Show/Season 1/01.mkv"
        )));

        // Nothing reported at all → nothing to check.
        let dl = sample_download("", "/dl/", "");
        assert!(download_path_candidates(&dl, &PathMap::parse(""), data_dir).is_empty());
    }

    // ---- season/episode detection -----------------------------------------

    fn ep(path: &str) -> Option<(i64, i64)> {
        parse_episode(Path::new(path)).map(|r| (r.season, r.first))
    }

    /// Full reference including the end of a multi-episode span.
    fn ep_span(path: &str) -> Option<(i64, i64, i64)> {
        parse_episode(Path::new(path)).map(|r| (r.season, r.first, r.last))
    }

    #[test]
    fn detects_episode_patterns_from_names_and_folders() {
        assert_eq!(ep("/dl/Show.S01E02.1080p.mkv"), Some((1, 2)));
        assert_eq!(ep("/dl/Show.s01e02.mkv"), Some((1, 2)));
        assert_eq!(ep("/dl/Show.S01.E02.mkv"), Some((1, 2)));
        assert_eq!(ep("/dl/Show S02 E05.mkv"), Some((2, 5)));
        assert_eq!(ep("/dl/Show.1x02.mkv"), Some((1, 2)));
        assert_eq!(ep("/dl/Show.12x03.mkv"), Some((12, 3)));
        assert_eq!(ep("/dl/Show.E05.mkv"), Some((1, 5)));
        assert_eq!(ep("/dl/Show/Season 1/01 - Pilot.mkv"), Some((1, 1)));
        assert_eq!(ep("/dl/Show/Season 2/02.mkv"), Some((2, 2)));
        assert_eq!(ep("/dl/Show/S01/12.mkv"), Some((1, 12)));
        assert_eq!(ep("/dl/Show/1/04.mkv"), Some((1, 4)));
        assert_eq!(ep("/dl/Show/Season 1/Episode 5.mkv"), Some((1, 5)));
        assert_eq!(ep("/dl/Show/Сезон 1/Серия 3.mkv"), Some((1, 3)));
        assert_eq!(ep("/dl/The.Office.US.S03E04.mkv"), Some((3, 4)));
        // No season folder: a dash-isolated number in the file name still
        // reads as an episode of season 1.
        assert_eq!(ep("/dl/Show/Show - 04.mkv"), Some((1, 4)));
        assert_eq!(ep("/dl/Show/04 - Show.mkv"), Some((1, 4)));
        assert_eq!(ep("/dl/Show/Show - 04 - Title.mkv"), Some((1, 4)));
    }

    #[test]
    fn detects_multi_episode_spans() {
        assert_eq!(ep_span("/dl/Show.S01E01E02.mkv"), Some((1, 1, 2)));
        assert_eq!(ep_span("/dl/Show.S01E01-E02.mkv"), Some((1, 1, 2)));
        assert_eq!(ep_span("/dl/Show.S01E01 E02.mkv"), Some((1, 1, 2)));
        assert_eq!(ep_span("/dl/Show.1x01x02.mkv"), Some((1, 1, 2)));
        assert_eq!(ep_span("/dl/Show/Season 1/E01-E03.mkv"), Some((1, 1, 3)));
        // A title after the numbers never extends the span.
        assert_eq!(ep_span("/dl/Show.S01E02.The.Finale.mkv"), Some((1, 2, 2)));
        assert_eq!(ep_span("/dl/Show.S01E02.1080p.mkv"), Some((1, 2, 2)));
    }

    #[test]
    fn detects_cjk_episode_markers() {
        assert_eq!(ep("/dl/Show/第02話.mkv"), Some((1, 2)));
        assert_eq!(ep("/dl/Show/第2话.mkv"), Some((1, 2)));
        assert_eq!(ep("/dl/Show/Show 第3集.mkv"), Some((1, 3)));
        assert_eq!(ep_span("/dl/Show/第01-02話.mkv"), Some((1, 1, 2)));
        // Season marker in a folder name.
        assert_eq!(ep("/dl/Show/第2季/01.mkv"), Some((2, 1)));
        assert_eq!(ep("/dl/Show/第2季/第03話.mkv"), Some((2, 3)));
    }

    #[test]
    fn free_episode_blocks_stay_contiguous() {
        let empty: std::collections::HashSet<i64> = std::collections::HashSet::new();
        // Nothing used yet → the span starts at 1.
        assert_eq!(next_free_block(&empty, 2), 1..=2);
        assert_eq!(next_free_block(&empty, 1), 1..=1);

        let used: std::collections::HashSet<i64> = [1, 2, 4].into_iter().collect();
        // Single numbers skip the used ones.
        assert_eq!(next_free_block(&used, 1), 3..=3);
        // A span needs consecutive free numbers: 3 is taken-free but 3..=4
        // collides with 4, so the window moves to 5..=6.
        assert_eq!(next_free_block(&used, 2), 5..=6);
        assert_eq!(next_free_block(&used, 3), 5..=7);
    }

    #[test]
    fn movies_are_not_detected_as_episodes() {
        assert_eq!(ep("/dl/Wrath.of.Man.2021.MVO.mkv"), None);
        assert_eq!(ep("/dl/Movie.1920x1080.BluRay.x264.mkv"), None);
        assert_eq!(ep("/dl/Movie.2021.1080p.mkv"), None);
        assert_eq!(ep("/dl/WALL-E.1080p.mkv"), None);
        assert_eq!(ep("/dl/E.T.1982.mkv"), None);
        assert_eq!(ep("/dl/2021/Movie.mkv"), None); // a year folder is no season
        assert_eq!(ep("/dl/Movie.Pack/CD1/Movie.mkv"), None);
        // A number before a dash is a title, not an episode: the leading
        // dash form is capped at 99.
        assert_eq!(ep("/dl/300 - Rise of an Empire.mkv"), None);
        assert_eq!(ep("/dl/2012 - The Movie.mkv"), None);
        // Quality/build suffixes are no episode numbers.
        assert_eq!(ep("/dl/Show - 1080p.mkv"), None);
        assert_eq!(ep("/dl/Show.Name.x264-GROUP.mkv"), None);
    }

    // ---- suggested titles -------------------------------------------------

    #[test]
    fn suggested_titles_are_readable() {
        let files = vec![PathBuf::from("/dl/Show.Name.S01/Season 1/01 - Pilot.mkv")];
        assert_eq!(
            series_title(&files, Path::new("/dl/Show.Name.S01"), "Show.Name.S01.1080p"),
            "Show Name"
        );

        let files = vec![PathBuf::from("/dl/Show.Name/Season 1/01.mkv")];
        assert_eq!(
            series_title(&files, Path::new("/dl"), "Some.Torrent"),
            "Show Name"
        );

        let files = vec![PathBuf::from("/dl/Wrath.of.Man.2021.MVO.mkv")];
        let file_root = files[0].clone();
        assert_eq!(
            film_title(&files, &file_root, "Wrath.of.Man.2021.MVO"),
            "Wrath of Man"
        );

        // A weak "CD1/01" name falls back to the torrent name.
        let files = vec![PathBuf::from("/dl/Movie.Pack/CD1/01.mkv")];
        assert_eq!(
            film_title(&files, Path::new("/dl/Movie.Pack"), "Movie.Pack.1080p"),
            "Movie Pack"
        );
    }

    // ---- preview ----------------------------------------------------------

    #[tokio::test]
    async fn preview_single_movie_reports_file_and_title() {
        let tmp = TempDir::new("preview-single");
        let dl_dir = tmp.path().join("downloads");
        let file = dl_dir.join("Wrath.of.Man.2021.MVO.mkv");
        write_file(&file);
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let id = insert_download(&pool, "Wrath.of.Man.2021.MVO.mkv", &dl_dir, &file).await;

        let preview = preview_download(&pool, &data_dir, id).await.expect("preview");
        assert_eq!(preview.suggested_kind, "film");
        assert_eq!(preview.suggested_title, "Wrath of Man");
        assert_eq!(preview.files.len(), 1);
        assert_eq!(preview.files[0].path, file.display().to_string());
        assert_eq!(preview.files[0].season, None);
        assert_eq!(preview.files[0].episode, None);
    }

    #[tokio::test]
    async fn preview_detects_series_laid_out_in_season_folders() {
        let tmp = TempDir::new("preview-series");
        let dl_dir = tmp.path().join("downloads");
        let root = dl_dir.join("Show.Name.S01");
        write_file(&root.join("Season 1/01 - Pilot.mkv"));
        write_file(&root.join("Season 1/02 - Second.mkv"));
        write_file(&root.join("Season 2/01.mkv"));
        write_file(&root.join("cover.jpg"));
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let id = insert_download(&pool, "Show.Name.S01.1080p", &dl_dir, &root).await;

        let preview = preview_download(&pool, &data_dir, id).await.expect("preview");
        assert_eq!(preview.suggested_kind, "series");
        assert_eq!(preview.suggested_title, "Show Name");
        assert_eq!(preview.files.len(), 3);
        assert_eq!((preview.files[0].season, preview.files[0].episode), (Some(1), Some(1)));
        assert_eq!((preview.files[1].season, preview.files[1].episode), (Some(1), Some(2)));
        assert_eq!((preview.files[2].season, preview.files[2].episode), (Some(2), Some(1)));
    }

    #[tokio::test]
    async fn preview_maps_qbittorrent_paths_through_the_configured_mapping() {
        let tmp = TempDir::new("preview-map");
        let qbt = tmp.path().join("qbt-downloads");
        let file = qbt.join("Wrath.of.Man.2021.MVO.mkv");
        write_file(&file);
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        // qBittorrent reports a path from its own container …
        let id = insert_download(
            &pool,
            "Wrath.of.Man.2021.MVO.mkv",
            Path::new("/qbt-downloads/"),
            Path::new("/qbt-downloads/Wrath.of.Man.2021.MVO.mkv"),
        )
        .await;
        // … and the admin maps it onto the mount Zef really has.
        set_path_map(&pool, &format!("/qbt-downloads={}", qbt.display())).await;

        let preview = preview_download(&pool, &data_dir, id).await.expect("mapped preview");
        assert_eq!(preview.files.len(), 1);
        assert_eq!(preview.files[0].path, file.display().to_string());
    }

    #[tokio::test]
    async fn preview_falls_back_to_the_documented_download_folder() {
        let tmp = TempDir::new("preview-fallback");
        let data_dir = tmp.path().join("data");
        let real = data_dir.join("downloads").join("Some.Movie.2021.mkv");
        write_file(&real);

        let pool = test_pool().await;
        let id = insert_download(
            &pool,
            "Some.Movie.2021.mkv",
            Path::new("/mnt/host/data/downloads/"),
            Path::new("/mnt/host/data/downloads/Some.Movie.2021.mkv"),
        )
        .await;

        let preview = preview_download(&pool, &data_dir, id).await.expect("fallback preview");
        assert_eq!(preview.files.len(), 1);
        assert_eq!(preview.files[0].path, real.display().to_string());
    }

    #[tokio::test]
    async fn missing_paths_produce_an_actionable_error() {
        let tmp = TempDir::new("preview-missing");
        let pool = test_pool().await;
        let id = insert_download(
            &pool,
            "Missing.mkv",
            Path::new("/definitely/not/here/"),
            Path::new("/definitely/not/here/Missing.mkv"),
        )
        .await;

        let err = preview_download(&pool, &tmp.path().join("data"), id)
            .await
            .expect_err("missing path must fail");
        let msg = err.to_string();
        assert!(msg.contains("No video files found in this download"), "{msg}");
        assert!(msg.contains("/definitely/not/here/Missing.mkv"), "{msg}");
        assert!(msg.contains("not found"), "{msg}");
    }

    // ---- full import (requires ffmpeg/ffprobe) ----------------------------

    #[tokio::test]
    async fn imports_a_single_movie_end_to_end() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-film");
        let dl_dir = tmp.path().join("downloads");
        let file = dl_dir.join("Wrath.of.Man.2021.MVO.mkv");
        make_video(&file);
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let id = insert_download(&pool, "Wrath.of.Man.2021.MVO.mkv", &dl_dir, &file).await;

        let outcome = import_download(&pool, &data_dir, &local_prep(), id, None, None, None, None)
            .await
            .expect("import");
        assert_eq!(outcome.films_imported, 1);
        assert_eq!(outcome.series_imported, 0);

        let row: (String, String, Option<String>, Option<String>) =
            sqlx::query_as("SELECT title, file_path, original_name, container_format FROM films")
                .fetch_one(&pool)
                .await
                .expect("film row");
        assert_eq!(row.0, "Wrath of Man");
        assert_eq!(row.2.as_deref(), Some("Wrath.of.Man.2021.MVO.mkv"));
        // The retained original is never silently replaced; playback comes
        // from the separately finalised HLS package.
        assert_eq!(row.3.as_deref(), Some("matroska,webm"));
        assert!(row.1.ends_with(".mkv"), "original must be retained: {}", row.1);
        assert!(data_dir.join(&row.1).exists(), "library file missing: {}", row.1);
        let hls: (String,) = sqlx::query_as("SELECT hls_path FROM prepared_media WHERE media_type='film'")
            .fetch_one(&pool).await.expect("prepared HLS row");
        assert!(data_dir.join(hls.0).join("index.m3u8").is_file());

        // The download itself is untouched: qBittorrent must keep seeding.
        assert!(file.exists(), "source file must not be moved or removed");

        let state: (i64, Option<String>) =
            sqlx::query_as("SELECT imported, import_state FROM downloads WHERE id = ?1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .expect("download row");
        assert_eq!(state.0, 1);
        assert_eq!(state.1.as_deref(), Some("imported"));
    }

    #[tokio::test]
    async fn imports_a_multi_folder_download_end_to_end() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-pack");
        let dl_dir = tmp.path().join("downloads");
        let root = dl_dir.join("Movie.Pack.1080p");
        let first = root.join("CD1/Movie.One.2020.mkv");
        make_video(&first);
        std::fs::create_dir_all(root.join("CD2")).unwrap();
        std::fs::copy(&first, root.join("CD2/Movie.Two.2021.mkv")).unwrap();
        // Service content that must not be imported.
        write_file(&root.join("sample/sample.mkv"));
        write_file(&root.join("readme.nfo"));
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let id = insert_download(&pool, "Movie.Pack.1080p", &dl_dir, &root).await;

        let outcome = import_download(&pool, &data_dir, &local_prep(), id, None, None, None, None)
            .await
            .expect("import");
        assert_eq!(outcome.films_imported, 2);
        assert_eq!(outcome.series_imported, 0);

        let titles: Vec<String> = sqlx::query_scalar("SELECT title FROM films ORDER BY title")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(titles, vec!["Movie One", "Movie Two"]);

        let sources_intact = first.exists() && root.join("CD2/Movie.Two.2021.mkv").exists();
        assert!(sources_intact, "source files must stay in place for seeding");
    }

    #[tokio::test]
    async fn imports_a_series_end_to_end() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-series");
        let dl_dir = tmp.path().join("downloads");
        let root = dl_dir.join("Show.Name.S01");
        let first = root.join("Season 1/01 - Pilot.mkv");
        make_video(&first);
        for rel in ["Season 1/02 - Second.mkv", "Season 2/01.mkv"] {
            let dest = root.join(rel);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::copy(&first, &dest).unwrap();
        }
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let id = insert_download(&pool, "Show.Name.S01.1080p", &dl_dir, &root).await;

        let outcome = import_download(&pool, &data_dir, &local_prep(), id, None, None, None, None)
            .await
            .expect("import");
        assert_eq!(outcome.films_imported, 0);
        assert_eq!(outcome.series_imported, 3);

        let (title,): (String,) = sqlx::query_as("SELECT title FROM series")
            .fetch_one(&pool)
            .await
            .expect("series row");
        assert_eq!(title, "Show Name");

        let seasons: Vec<i64> = sqlx::query_scalar("SELECT number FROM seasons ORDER BY number")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(seasons, vec![1, 2]);

        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT s.number, e.number FROM episodes e
             JOIN seasons s ON s.id = e.season_id
             ORDER BY s.number, e.number",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows, vec![(1, 1), (1, 2), (2, 1)]);

        let paths: Vec<String> = sqlx::query_scalar("SELECT file_path FROM episodes")
            .fetch_all(&pool)
            .await
            .unwrap();
        for p in paths {
            assert!(data_dir.join(&p).exists(), "library file missing: {p}");
            assert!(p.starts_with("serials/"), "unexpected layout: {p}");
            assert!(p.contains("Season "), "expected a season folder: {p}");
        }
        // The downloaded files are still in place for seeding.
        assert!(first.exists());
        assert!(root.join("Season 2/01.mkv").exists());
    }

    #[tokio::test]
    async fn duplicate_episode_numbers_do_not_abort_the_import() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-dup");
        let dl_dir = tmp.path().join("downloads");
        let root = dl_dir.join("Show.Name.S01");
        let first = root.join("Season 1/Show.S01E01.720p.mkv");
        make_video(&first);
        std::fs::copy(&first, root.join("Season 1/Show.S01E01.1080p.mkv")).unwrap();
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let id = insert_download(&pool, "Show.Name.S01.1080p", &dl_dir, &root).await;

        let outcome = import_download(&pool, &data_dir, &local_prep(), id, None, None, None, None)
            .await
            .expect("import");
        assert_eq!(outcome.series_imported, 2);

        let numbers: Vec<i64> = sqlx::query_scalar("SELECT number FROM episodes ORDER BY number")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(numbers, vec![1, 2]);
    }

    #[tokio::test]
    async fn imports_files_without_season_folders_and_multi_episode_spans() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-no-season");
        let dl_dir = tmp.path().join("downloads");
        let root = dl_dir.join("Show.Name");
        // Poster generation needs a clip long enough for its frame offsets
        // and big enough for a >2KB JPEG, so this fixture is not the usual
        // 0.2s 64x48 testsrc.
        let first = root.join("Show - 01.mkv");
        std::fs::create_dir_all(first.parent().unwrap()).unwrap();
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y", "-v", "error",
                "-f", "lavfi", "-i", "testsrc=duration=6:size=320x240:rate=10",
                "-c:v", "mpeg4", "-pix_fmt", "yuv420p",
            ])
            .arg(&first)
            .status()
            .expect("ffmpeg must be on PATH for this test");
        assert!(status.success(), "ffmpeg failed to create {}", first.display());
        std::fs::copy(&first, root.join("Show - 02.mkv")).unwrap();
        std::fs::copy(&first, root.join("Show.S01E03E04.mkv")).unwrap();
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let id = insert_download(&pool, "Show.Name", &dl_dir, &root).await;

        let outcome = import_download(&pool, &data_dir, &local_prep(), id, None, None, None, None)
            .await
            .expect("import");
        assert_eq!(outcome.films_imported, 0);
        // "Show - 01", "Show - 02" and the span E03-E04 → four episodes.
        assert_eq!(outcome.series_imported, 4);

        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT s.number, e.number FROM episodes e
             JOIN seasons s ON s.id = e.season_id
             ORDER BY s.number, e.number",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows, vec![(1, 1), (1, 2), (1, 3), (1, 4)]);

        // The two halves of the span are separate episode records over the
        // same source file and HLS package.
        let span_paths: Vec<String> = sqlx::query_scalar(
            "SELECT e.file_path FROM episodes e
             JOIN seasons s ON s.id = e.season_id
             WHERE e.number IN (3, 4) ORDER BY e.number",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(span_paths.len(), 2);
        assert_eq!(span_paths[0], span_paths[1], "span rows must share the file");
        assert!(data_dir.join(&span_paths[0]).exists());

        // Every episode got its own poster.
        let posters: i64 =
            sqlx::query_scalar("SELECT COUNT(poster_path) FROM episodes WHERE poster_path IS NOT NULL")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(posters, 4);
    }

    #[tokio::test]
    async fn import_stores_provided_description() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-desc");
        let dl_dir = tmp.path().join("downloads");
        let file = dl_dir.join("Wrath.of.Man.2021.MVO.mkv");
        make_video(&file);
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let id = insert_download(&pool, "Wrath.of.Man.2021.MVO.mkv", &dl_dir, &file).await;

        let outcome = import_download(
            &pool,
            &data_dir,
            &local_prep(),
            id,
            None,
            None,
            Some("Драма о инкассаторе".into()),
            None,
        )
        .await
        .expect("import");
        assert_eq!(outcome.films_imported, 1);
        assert_eq!(outcome.series_ids.len(), 0);
        assert_eq!(outcome.film_ids.len(), 1);

        let (title, description): (String, Option<String>) =
            sqlx::query_as("SELECT title, description FROM films")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(title, "Wrath of Man");
        assert_eq!(description.as_deref(), Some("Драма о инкассаторе"));
    }

    // ---- cleanup scheduling & copy semantics ------------------------------

    #[tokio::test]
    async fn zef_added_import_copies_the_file_and_schedules_cleanup() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-copy");
        let dl_dir = tmp.path().join("downloads");
        let file = dl_dir.join("Wrath.of.Man.2021.MVO.mkv");
        make_video(&file);
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        set_cleanup_days(&pool, 2).await;
        let id = insert_download_as(&pool, "Wrath.of.Man.2021.MVO.mkv", &dl_dir, &file, 1).await;

        import_download(&pool, &data_dir, &local_prep(), id, None, None, None, None)
            .await
            .expect("import");

        // Independent copy: deleting the source must free the download disk.
        let row: (String,) = sqlx::query_as("SELECT file_path FROM films")
            .fetch_one(&pool)
            .await
            .unwrap();
        let library = data_dir.join(&row.0);
        if let (Some(a), Some(b)) = (inode(&file), inode(&library)) {
            assert_ne!(a, b, "library file must be a copy, not a hardlink");
        }

        // Removal scheduled a couple of days out, still pending.
        let (after, state): (Option<String>, Option<String>) =
            sqlx::query_as("SELECT cleanup_after, cleanup_state FROM downloads WHERE id = ?1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let after = after.expect("cleanup scheduled");
        let now = crate::utils::now_rfc3339();
        assert!(after.as_str() > now.as_str(), "{after}");
        assert!(after.as_str() < "2999", "{after}");
        assert_eq!(state, None);
    }

    #[tokio::test]
    async fn foreign_downloads_are_hardlinked_and_never_scheduled() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-hardlink");
        let dl_dir = tmp.path().join("downloads");
        // Browser-safe MP4 (H.264): no conversion needed, so the cheap
        // hardlink is used for a foreign (non-Zef) download.
        let file = dl_dir.join("Wrath.of.Man.2021.MVO.mp4");
        make_browser_video(&file);
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        set_cleanup_days(&pool, 2).await;
        // Added directly in qBittorrent: never scheduled for removal.
        let id = insert_download_as(&pool, "Wrath.of.Man.2021.MVO.mp4", &dl_dir, &file, 0).await;

        import_download(&pool, &data_dir, &local_prep(), id, None, None, None, None)
            .await
            .expect("import");

        let row: (String,) = sqlx::query_as("SELECT file_path FROM films")
            .fetch_one(&pool)
            .await
            .unwrap();
        let library = data_dir.join(&row.0);
        if let (Some(a), Some(b)) = (inode(&file), inode(&library)) {
            assert_eq!(a, b, "regular imports keep the cheap hardlink");
        }

        let (after,): (Option<String>,) =
            sqlx::query_as("SELECT cleanup_after FROM downloads WHERE id = ?1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(after, None, "foreign downloads must never be auto-deleted");
    }

    #[tokio::test]
    async fn turning_retention_off_clears_an_earlier_schedule() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-noschedule");
        let dl_dir = tmp.path().join("downloads");
        let file = dl_dir.join("Wrath.of.Man.2021.MVO.mkv");
        make_video(&file);
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        set_cleanup_days(&pool, 2).await;
        let id = insert_download_as(&pool, "Wrath.of.Man.2021.MVO.mkv", &dl_dir, &file, 1).await;

        import_download(&pool, &data_dir, &local_prep(), id, None, None, None, None)
            .await
            .expect("first import");
        let (after,): (Option<String>,) =
            sqlx::query_as("SELECT cleanup_after FROM downloads WHERE id = ?1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(after.is_some(), "retention was on, a schedule must exist");

        // Admin disables retention and re-imports → the schedule is dropped.
        set_cleanup_days(&pool, 0).await;
        import_download(&pool, &data_dir, &local_prep(), id, None, None, None, None)
            .await
            .expect("second import");
        let (after,): (Option<String>,) =
            sqlx::query_as("SELECT cleanup_after FROM downloads WHERE id = ?1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(after, None, "retention 0 must cancel pending cleanup");
    }

    #[tokio::test]
    async fn series_import_progress_records_kind_and_episode_counts() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("import-progress-series");
        let dl_dir = tmp.path().join("downloads");
        let root = dl_dir.join("Show.Name.S01");
        let first = root.join("Season 1/01 - Pilot.mkv");
        make_video(&first);
        for rel in ["Season 1/02 - Second.mkv", "Season 2/01.mkv"] {
            let dest = root.join(rel);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::copy(&first, &dest).unwrap();
        }
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let id = insert_download(&pool, "Show.Name.S01.1080p", &dl_dir, &root).await;

        let job = sqlx::query("INSERT INTO import_jobs (download_id, status) VALUES (?1, 'running')")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let job_id = job.last_insert_rowid();
        let handle = ProgressHandle { pool: pool.clone(), job_id, events: None, control: None };

        import_download(&pool, &data_dir, &local_prep(), id, None, None, None, Some(&handle))
            .await
            .expect("import");

        let (kind, total, done): (Option<String>, i64, i64) = sqlx::query_as(
            "SELECT kind, total_files, files_done FROM import_jobs WHERE id = ?1",
        )
        .bind(job_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(kind.as_deref(), Some("series"), "kind must be series");
        assert_eq!(total, 3, "3 episodes in the job");
        assert_eq!(done, 3, "all episodes reported");
    }

    /// Recursively collect every file below `dir`.
    fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_files(&path, out);
            } else {
                out.push(path);
            }
        }
    }

    #[tokio::test]
    async fn failed_film_import_frees_the_files_it_created() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("film-orphan");
        let dl_dir = tmp.path().join("downloads");
        let good = dl_dir.join("Good.Movie.mkv");
        make_video(&good);
        let broken = dl_dir.join("Broken.Movie.mkv");
        std::fs::write(&broken, b"definitely not a video").unwrap();
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let files = vec![good, broken];
        import_as_films(&pool, &data_dir, &local_prep(), &files, &dl_dir, "Pack", None, None, false, None)
            .await
            .expect_err("the broken file must fail the import");

        // The healthy first film stays; the failed iteration must not leave
        // a source copy, an HLS package or a `.partial` staging folder.
        let film_files: Vec<String> =
            sqlx::query_scalar("SELECT file_path FROM films").fetch_all(&pool).await.unwrap();
        assert_eq!(film_files.len(), 1, "the healthy film must survive");
        let hls_dirs: Vec<String> = sqlx::query_scalar(
            "SELECT hls_path FROM prepared_media WHERE media_type='film'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();

        let mut allowed: Vec<PathBuf> = film_files.iter().map(|f| data_dir.join(f)).collect();
        allowed.extend(hls_dirs.iter().map(|h| data_dir.join(h)));
        let mut on_disk = Vec::new();
        collect_files(&data_dir.join("films"), &mut on_disk);
        assert!(!on_disk.is_empty(), "the imported film must be on disk");
        for file in &on_disk {
            assert!(
                allowed.iter().any(|a| file.starts_with(a)),
                "orphan file left by the failed import: {}",
                file.display()
            );
        }
    }

    #[tokio::test]
    async fn failed_series_import_rolls_back_the_empty_show() {
        if !have_ffmpeg() {
            eprintln!("skipping: ffmpeg/ffprobe not available");
            return;
        }
        let tmp = TempDir::new("series-orphan");
        let dl_dir = tmp.path().join("downloads");
        let root = dl_dir.join("Show.Name.S01");
        let broken = root.join("Season 1/01 - Pilot.mkv");
        std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
        std::fs::write(&broken, b"definitely not a video").unwrap();
        let data_dir = tmp.path().join("data");

        let pool = test_pool().await;
        let files = vec![broken];
        import_as_series(&pool, &data_dir, &local_prep(), &files, &root, "Show.Name.S01", None, None, false, None)
            .await
            .expect_err("the broken episode must fail the import");

        let series: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM series")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(series, 0, "an empty show must not stay in the library");
        let seasons: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM seasons")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(seasons, 0, "seasons must roll back with the show");
        let episodes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM episodes")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(episodes, 0);

        // Neither the copied source nor the show folder survives.
        let mut leftovers = Vec::new();
        collect_files(&data_dir.join("serials"), &mut leftovers);
        assert!(leftovers.is_empty(), "leftover files: {:?}", leftovers);
        let shows = data_dir.join("serials");
        if shows.exists() {
            assert_eq!(
                std::fs::read_dir(&shows).unwrap().flatten().count(),
                0,
                "the show's directory must be removed"
            );
        }
    }
}
