//! Episode poster generation with FFmpeg.
//!
//! A poster is a representative frame extracted from the episode file itself,
//! generated at import time (never on page open). The `thumbnail` filter picks
//! the most representative frame of a window, and a brightness check rejects
//! black frames / fade-outs; several windows past the intro are tried before
//! falling back to the brightest candidate.

use crate::error::{ApiError, ApiResult};
use std::path::{Path, PathBuf};
use tokio::process::Command;

/// Landscape poster width cap. Series cards are 16:9; keeping a single width
/// keeps the media library small.
const POSTER_MAX_WIDTH: u32 = 960;
/// Frames considered by the `thumbnail` filter per window.
const THUMBNAIL_FRAMES: u32 = 60;
/// Window length in seconds.
const WINDOW_SECONDS: f64 = 28.0;
/// Mean luma below this is treated as (nearly) black.
const MIN_YAVG: f64 = 20.0;

fn candidate_offsets(duration: Option<f64>) -> Vec<f64> {
    match duration.filter(|d| *d > 5.0) {
        Some(d) => {
            // Start past the opening titles (≈10 %), then sample the episode.
            // Very short clips only have their middle to offer.
            let fractions: &[f64] = if d < 90.0 {
                &[0.35, 0.55, 0.2]
            } else {
                &[0.10, 0.22, 0.36, 0.50, 0.68]
            };
            fractions
                .iter()
                .map(|f| (d * f).clamp(1.0, (d - 1.0).max(1.0)))
                .collect()
        }
        None => vec![5.0, 30.0, 60.0],
    }
}

fn filter_chain() -> String {
    format!(
        "thumbnail={THUMBNAIL_FRAMES},scale=w='min({POSTER_MAX_WIDTH},iw)':h=-2:flags=lanczos,signalstats,metadata=print:key=lavfi.signalstats.YAVG"
    )
}

/// Parse `lavfi.signalstats.YAVG=...` out of FFmpeg's info log.
fn parse_yavg(stderr: &str) -> Option<f64> {
    stderr.lines().rev().find_map(|line| {
        let (_, value) = line.split_once("lavfi.signalstats.YAVG=")?;
        value.trim().parse::<f64>().ok()
    })
}

/// Generate `posters_dir/<filename>.jpg` from `video`.
///
/// Returns the relative filename (as stored in the database and served by
/// `/api/media/poster/...`). The caller owns deleting a previous poster.
pub async fn generate_episode_poster(
    ffmpeg: &str,
    video: &Path,
    posters_dir: &Path,
    filename: &str,
    duration: Option<f64>,
) -> ApiResult<String> {
    tokio::fs::create_dir_all(posters_dir)
        .await
        .map_err(ApiError::Io)?;
    let final_name = format!("{filename}.jpg");
    let final_path = posters_dir.join(&final_name);

    let mut best: Option<(f64, PathBuf)> = None;
    for (i, offset) in candidate_offsets(duration).into_iter().enumerate() {
        let tmp = posters_dir.join(format!(".{filename}.{i}.part.jpg"));
        let _ = tokio::fs::remove_file(&tmp).await;
        let status = Command::new(ffmpeg)
            .arg("-hide_banner")
            .arg("-loglevel")
            .arg("info")
            .arg("-nostdin")
            .arg("-y")
            .arg("-ss")
            .arg(format!("{offset:.2}"))
            .arg("-i")
            .arg(video)
            .arg("-t")
            .arg(format!("{WINDOW_SECONDS:.2}"))
            .arg("-an")
            .arg("-sn")
            .arg("-vf")
            .arg(filter_chain())
            .arg("-frames:v")
            .arg("1")
            .arg("-q:v")
            .arg("3")
            .arg(&tmp)
            .output()
            .await
            .map_err(|e| ApiError::External(format!("ffmpeg poster spawn failed: {e}")))?;

        let stderr = String::from_utf8_lossy(&status.stderr);
        let yavg = parse_yavg(&stderr).unwrap_or(0.0);
        let size = tokio::fs::metadata(&tmp)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        if !status.status.success() || size < 2 * 1024 {
            let _ = tokio::fs::remove_file(&tmp).await;
            tracing::debug!(
                "poster candidate at {offset:.1}s failed for {}: {}",
                video.display(),
                stderr.lines().last().unwrap_or("no output")
            );
            continue;
        }
        let replace = match &best {
            Some((best_yavg, _)) => yavg > *best_yavg,
            None => true,
        };
        if replace {
            if let Some((_, old)) = best.replace((yavg, tmp.clone())) {
                let _ = tokio::fs::remove_file(old).await;
            }
        } else {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        if yavg >= MIN_YAVG {
            break;
        }
    }

    let Some((yavg, chosen)) = best else {
        return Err(ApiError::External(format!(
            "no usable poster frame found in {}",
            video.display()
        )));
    };
    if yavg < MIN_YAVG {
        // A completely black result is worse than the UI placeholder: it
        // would look like a broken image and hides the fact that the source
        // has no representative frame.
        if yavg < 8.0 {
            let _ = tokio::fs::remove_file(&chosen).await;
            return Err(ApiError::External(format!(
                "all poster candidates for {} are black",
                video.display()
            )));
        }
        tracing::warn!(
            "poster for {} is dark (mean luma {yavg:.1}); using the brightest candidate",
            video.display()
        );
    }
    tokio::fs::rename(&chosen, &final_path)
        .await
        .map_err(ApiError::Io)?;
    Ok(final_name)
}

/// Delete a poster file if it exists. Used when a poster is regenerated or
/// the media is removed.
pub async fn remove_poster(posters_dir: &Path, filename: &str) {
    let name = Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if name.is_empty() {
        return;
    }
    let _ = tokio::fs::remove_file(posters_dir.join(name)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_skip_the_opening_titles() {
        let c = candidate_offsets(Some(2700.0));
        assert!(c[0] >= 250.0 && c[0] <= 300.0, "first candidate: {}", c[0]);
        assert!(c.windows(2).all(|w| w[1] > w[0]));
    }

    #[test]
    fn short_clips_use_the_middle() {
        let c = candidate_offsets(Some(40.0));
        assert_eq!(c.len(), 3);
        assert!(c.iter().all(|t| *t >= 1.0 && *t < 40.0));
    }

    #[test]
    fn unknown_duration_uses_fixed_offsets() {
        assert_eq!(candidate_offsets(None), vec![5.0, 30.0, 60.0]);
    }

    #[test]
    fn parses_yavg_from_the_last_printed_frame() {
        let log = "[Parsed_metadata_3 @ 0x1] lavfi.signalstats.YAVG=12.3\n\
                   [Parsed_metadata_3 @ 0x1] lavfi.signalstats.YAVG=42.7\n";
        assert_eq!(parse_yavg(log), Some(42.7));
    }
}
