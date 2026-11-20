//! Import of completed torrents into the media library.
//!
//! Files are detected as either movies or series episodes using filename
//! heuristics (regex + structural checks). Because heuristics are unreliable,
//! callers may force a kind via [ForceKind]. Original download files are left
//! untouched (hardlink when possible, else copy) so qBittorrent can keep
//! seeding them.

use crate::error::{ApiError, ApiResult};
use crate::models::download::Download;
use crate::services::ffprobe;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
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

const VIDEO_EXTS: &[&str] = &["mkv", "mp4", "avi", "webm", "mov", "m4v", "ts", "m2ts"];
const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp"];
const JUNK_TOKENS: &[&str] = &["sample", "trailer", "extra", "extras", "behind", "interview", "subs", "subtitle", "sub"];

pub async fn import_download(
    pool: &SqlitePool,
    data_dir: &Path,
    ffprobe_path: &str,
    download_id: i64,
    force: Option<ForceKind>,
    title_override: Option<String>,
) -> ApiResult<ImportOutcome> {
    let dl: Option<Download> =
        sqlx::query_as("SELECT * FROM downloads WHERE id = ?1")
            .bind(download_id)
            .fetch_optional(pool)
            .await?;
    let Some(dl) = dl else {
        return Err(ApiError::NotFound);
    };

    let content_path = PathBuf::from(dl.content_path.as_deref().unwrap_or(""));
    let video_files = collect_video_files(&content_path)?;

    if video_files.is_empty() {
        return Err(ApiError::bad_request("No video files found in this download"));
    }
    // Validate every source before creating a link or database row. This keeps
    // a corrupt download from producing a partial library import.
    validate_video_files(ffprobe_path, &video_files).await?;

    let outcome = if force == Some(ForceKind::Series) {
        import_as_series(pool, data_dir, ffprobe_path, &video_files, title_override).await?
    } else if force == Some(ForceKind::Film) {
        import_as_films(pool, data_dir, ffprobe_path, &video_files, title_override).await?
    } else {
        // Auto-detect: if any filename looks like an episode, treat as series.
        let any_episode = video_files.iter().any(|p| parse_episode(&p).is_some());
        if any_episode {
            import_as_series(pool, data_dir, ffprobe_path, &video_files, title_override).await?
        } else {
            import_as_films(pool, data_dir, ffprobe_path, &video_files, title_override).await?
        }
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

    Ok(outcome)
}

pub async fn preview_download(pool: &SqlitePool, download_id: i64) -> ApiResult<ImportPreview> {
    let dl: Option<Download> = sqlx::query_as("SELECT * FROM downloads WHERE id = ?1")
        .bind(download_id).fetch_optional(pool).await?;
    let Some(dl) = dl else { return Err(ApiError::NotFound) };
    let files = collect_video_files(Path::new(dl.content_path.as_deref().unwrap_or("")))?;
    if files.is_empty() { return Err(ApiError::bad_request("No video files found in this download")); }
    let is_series = files.iter().any(|p| parse_episode(p).is_some());
    let suggested_title = clean_title(files[0].file_stem().and_then(|s| s.to_str()).unwrap_or("Media"));
    Ok(ImportPreview {
        suggested_kind: if is_series { "series" } else { "film" }.into(),
        suggested_title,
        files: files.into_iter().map(|path| {
            let found = parse_episode(&path);
            PreviewFile { path: path.display().to_string(), season: found.map(|v| v.0), episode: found.map(|v| v.1) }
        }).collect(),
    })
}

async fn validate_video_files(ffprobe_path: &str, files: &[PathBuf]) -> ApiResult<()> {
    for file in files {
        ffprobe::probe(ffprobe_path, file).await.map_err(|e| {
            ApiError::bad_request(format!("Video validation failed for {}: {e}", file.display()))
        })?;
    }
    Ok(())
}

fn collect_video_files(root: &Path) -> ApiResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    if !root.exists() {
        return Ok(out);
    }
    if root.is_file() {
        if is_video(root) {
            out.push(root.to_path_buf());
        }
        return Ok(out);
    }

    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| ApiError::Io(e))?;
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let comps: Vec<&str> = name.split(['.', '_', ' ', '-']).collect();
            if comps.iter().any(|c| JUNK_TOKENS.contains(c)) {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    if name.starts_with('.') {
                        continue;
                    }
                    stack.push(p);
                } else if is_video(&p) {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

fn is_video(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| VIDEO_EXTS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn parse_episode(p: &Path) -> Option<(i64, i64)> {
    let name = p.file_name()?.to_string_lossy();
    let re = regex::Regex::new(r"(?i)\bS(\d{1,2})E(\d{1,2})\b").ok()?;
    let caps = re.captures(&name)?;
    let season = caps.get(1)?.as_str().parse::<i64>().ok()?;
    let ep = caps.get(2)?.as_str().parse::<i64>().ok()?;
    Some((season, ep))
}

/// Clean a raw filename stem into a readable title.
fn clean_title(raw: &str) -> String {
    let stem = raw.trim();
    // Remove extension handled by caller; strip episode tokens, year, tags.
    let re_year = regex::Regex::new(r"(?i)\b(19|20)\d{2}\b").unwrap();
    let re_ep = regex::Regex::new(r"(?i)\bS\d{1,2}E\d{1,2}\b").unwrap();
    let re_res = regex::Regex::new(r"(?i)\b(2160p|1080p|720p|480p|360p|4k|8k)\b").unwrap();
    let re_codec = regex::Regex::new(r"(?i)\b(x264|h264|hevc|x265|h265|aac|dts|ac3|hdrip|bdrip|webrip|web-dl|bluray|blu-ray|remux)\b").unwrap();
    let re_group = regex::Regex::new(r"(?i)\b(yify|eztv|rarbg|ettv|fgt|nxt|amzn|nf|hdtv|proper|repack|extended|unrated|imax)\b").unwrap();

    let mut s = re_year.replace_all(stem, " ").to_string();
    s = re_ep.replace_all(&s, " ").to_string();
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

async fn copy_poster(data_dir: &Path, source: Option<PathBuf>) -> ApiResult<Option<String>> {
    let Some(src) = source else { return Ok(None) };
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_string();
    let posters_dir = data_dir.join("posters");
    std::fs::create_dir_all(&posters_dir).ok();
    let uuid = Uuid::new_v4().to_string();
    let rel = format!("{uuid}.{ext}");
    let dst = posters_dir.join(rel.clone());
    if link_or_copy(&src, &dst).await {
        Ok(Some(rel))
    } else {
        Ok(None)
    }
}

/// Try to hardlink; fall back to copy. Returns success.
async fn link_or_copy(src: &Path, dst: &Path) -> bool {
    if let Err(_) = std::fs::hard_link(src, dst) {
        match tokio::fs::copy(src, dst).await {
            Ok(_) => true,
            Err(_) => false,
        }
    } else {
        true
    }
}

async fn import_as_films(
    pool: &SqlitePool,
    data_dir: &Path,
    ffprobe_path: &str,
    files: &[PathBuf],
    title_override: Option<String>,
) -> ApiResult<ImportOutcome> {
    let films_dir = data_dir.join("films");
    std::fs::create_dir_all(&films_dir).ok();
    let mut count = 0;
    for f in files {
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("mkv").to_lowercase();
        let uuid = Uuid::new_v4().to_string();
        let dest = films_dir.join(format!("{uuid}.{ext}"));

        let probe = ffprobe::probe(ffprobe_path, f).await.ok();
        let duration = probe.as_ref().and_then(|p| p.duration).map(|d| d as i64);
        let container = probe.as_ref().and_then(|p| p.container.clone());

        let name = f.file_stem().and_then(|s| s.to_str()).unwrap_or("Movie").to_string();
        let title = title_override.clone().unwrap_or_else(|| clean_title(&name));
        let poster_src = find_poster_in_dir(f.parent().unwrap_or(Path::new(".")));
        let poster = copy_poster(data_dir, poster_src).await?;

        if !link_or_copy(f, &dest).await {
            return Err(ApiError::bad_request(format!("Failed to move file {}", f.display())));
        }
        let original_name = f.file_name().map(|s| s.to_string_lossy().to_string());
        let rel_dest = dest.strip_prefix(data_dir).unwrap_or(&dest).to_string_lossy().to_string();

        sqlx::query(
            "INSERT INTO films (id, title, description, year, duration_seconds, file_path, original_name, container_format, poster_path)
             VALUES (?1, ?2, NULL, NULL, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(&uuid)
        .bind(&title)
        .bind(duration)
        .bind(&rel_dest)
        .bind(original_name)
        .bind(container)
        .bind(poster)
        .execute(pool)
        .await?;
        count += 1;
    }
    Ok(ImportOutcome { films_imported: count, series_imported: 0 })
}

async fn import_as_series(
    pool: &SqlitePool,
    data_dir: &Path,
    ffprobe_path: &str,
    files: &[PathBuf],
    title_override: Option<String>,
) -> ApiResult<ImportOutcome> {
    if files.is_empty() {
        return Err(ApiError::bad_request("No episode files found"));
    }

    let series_id = Uuid::new_v4().to_string();
    let series_dir = data_dir.join("serials").join(&series_id);
    std::fs::create_dir_all(&series_dir).ok();

    // Derive series title from the first episode filename.
    let first_name = files[0].file_name().and_then(|s| s.to_str()).unwrap_or("Series").to_string();
    let raw_title = clean_title(&first_name);
    let title = title_override.unwrap_or(raw_title);
    let poster_src = find_poster_in_dir(files[0].parent().unwrap_or(Path::new(".")));
    let poster = copy_poster(data_dir, poster_src).await?;

    sqlx::query("INSERT INTO series (id, title, description, year, poster_path) VALUES (?1, ?2, NULL, NULL, ?3)")
        .bind(&series_id)
        .bind(&title)
        .bind(&poster)
        .execute(pool)
        .await?;

    let mut count = 0usize;
    let mut season_ids: std::collections::HashMap<i64, String> = std::collections::HashMap::new();

    for f in files {
        let (season_no, ep_no) = parse_episode(f).unwrap_or((1, count as i64 + 1));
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

        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("mkv").to_lowercase();
        let episode_id = Uuid::new_v4().to_string();
        let season_dir = series_dir.join(format!("Season {:02}", season_no));
        std::fs::create_dir_all(&season_dir).ok();
        let dest = season_dir.join(format!("{episode_id}.{ext}"));

        let probe = ffprobe::probe(ffprobe_path, f).await.ok();
        let duration = probe.as_ref().and_then(|p| p.duration).map(|d| d as i64);
        let container = probe.as_ref().and_then(|p| p.container.clone());
        let original_name = f.file_name().map(|s| s.to_string_lossy().to_string());
        let rel_dest = dest.strip_prefix(data_dir).unwrap_or(&dest).to_string_lossy().to_string();

        if !link_or_copy(f, &dest).await {
            return Err(ApiError::bad_request(format!("Failed to move file {}", f.display())));
        }

        sqlx::query(
            "INSERT INTO episodes (id, season_id, number, title, duration_seconds, file_path, original_name, container_format)
             VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7)",
        )
        .bind(&episode_id)
        .bind(&season_id)
        .bind(ep_no)
        .bind(duration)
        .bind(&rel_dest)
        .bind(original_name)
        .bind(container)
        .execute(pool)
        .await?;
        count += 1;
    }

    Ok(ImportOutcome { films_imported: 0, series_imported: count })
}
