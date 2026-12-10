//! Import-time static VOD HLS preparation with independently selectable tracks.
//!
//! This module is shared: the backend runs it in local mode, the standalone
//! transcoder runs it for remote jobs, and both must produce the same package.
//!
//! The package layout is:
//!
//! ```text
//! {uuid}.hls/
//! ├── index.m3u8            master playlist (video + audio + subtitles)
//! ├── video/index.m3u8      H.264 rendition (always square pixels)
//! ├── audio_0/index.m3u8    one rendition per source audio stream
//! └── subs_0/index.m3u8     WebVTT rendition per text subtitle stream
//! ```
//!
//! Geometry is derived from the *display* size (SAR corrected, rotation
//! applied) and the output is capped at `max_height` without ever upscaling.
//! This is what keeps portrait phone clips, 4:3 transfers and 2.39:1 scope
//! films from being reported (and therefore rendered) with the wrong aspect
//! ratio.

use crate::error::MediaError;
use crate::probe::{self, MediaProbe, StreamInfo};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::pin::Pin;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

/// How a preparation run observes cancellation and pausing.
///
/// The backend implements this on its import/variant `TaskControl`; the
/// transcoder service implements it on its own job state. The methods return
/// boxed futures so the trait stays object-safe (`&dyn PrepControl`).
pub trait PrepControl: Send + Sync {
    /// Resolve when the run may proceed; `Err(Cancelled)` when it was stopped
    /// while waiting (paused runs simply wait here).
    fn wait_ready(&self) -> Pin<Box<dyn Future<Output = Result<(), MediaError>> + Send + '_>>;
    /// Whether cancellation has been requested.
    fn cancelled(&self) -> bool;
    /// Remember the process group of a just-spawned FFmpeg so pause/cancel
    /// can signal it.
    fn attach(&self, pid: u32);
    /// Forget the process group; the child has exited.
    fn detach(&self);
}

/// HLS segment length used by every import-time package.
const SEGMENT_SECONDS: u32 = 6;

/// CPU encoder: always available, the safe default everywhere.
pub const ENCODER_X264: &str = "libx264";
/// NVENC encoder: needs a GPU visible to FFmpeg. Callers resolve the
/// `auto` setting through [`encoder_available`] before passing it here.
pub const ENCODER_NVENC: &str = "h264_nvenc";

/// x264 preset name → NVENC preset (`p1` fastest … `p7` slowest).
///
/// `TRANSCODER_PRESET` and the import settings store x264 names; an explicit
/// `p1`…`p7` passes through so a GPU deployment can be tuned directly.
pub fn nvenc_preset(preset: &str) -> &str {
    if matches!(preset, "p1" | "p2" | "p3" | "p4" | "p5" | "p6" | "p7") {
        return preset;
    }
    match preset {
        "ultrafast" | "superfast" => "p1",
        "veryfast" | "faster" => "p3",
        "fast" => "p4",
        "medium" => "p5",
        "slow" | "slower" | "veryslow" => "p7",
        _ => "p4",
    }
}

/// Whether FFmpeg can actually use `encoder` on this machine.
///
/// A GPU encoder that cannot initialise (no card, driver not visible inside
/// the container) fails only at encode time, which would break every import
/// and playback session; probing once at startup lets the service fall back
/// to [`ENCODER_X264`] instead.
pub async fn encoder_available(ffmpeg: &str, encoder: &str) -> bool {
    if encoder == ENCODER_X264 {
        return true;
    }
    tokio::process::Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x256:d=0.1",
            "-frames:v",
            "1",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ])
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Frames per second of the primary video stream, when reported.
fn frame_rate(p: &MediaProbe) -> Option<f64> {
    let raw = p.videos().next()?.r_frame_rate.as_deref()?;
    let (num, den) = raw.split_once('/')?;
    let num: f64 = num.parse().ok()?;
    let den: f64 = den.parse().ok()?;
    (den > 0.0 && num > 0.0).then_some(num / den)
}

/// Output size for a package/variant: display aspect ratio preserved, both
/// dimensions even, never upscaled above the source, capped at `max_height`.
pub fn output_dimensions(probe: &MediaProbe, max_height: u32) -> (u32, u32) {
    let (w, h) = match (probe.display_width, probe.display_height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => (w, h),
        _ => (probe.width.unwrap_or(0), probe.height.unwrap_or(0)),
    };
    probe::scaled_dimensions(w, h, max_height)
}

/// Whether the source video can be stream-copied into HLS without breaking
/// playback. Rotation and non-square pixels are part of the check: copying
/// them into MPEG-TS drops the rotation matrix, so a portrait clip would be
/// rendered sideways. Those files must be re-encoded.
pub fn video_is_hls_safe(p: &MediaProbe) -> bool {
    let mut any = false;
    let safe = p.videos().all(|v| {
        any = true;
        matches!(v.codec_name.as_deref(), Some("h264" | "avc1"))
            && v.pix_fmt
                .as_deref()
                .map(|x| x.starts_with("yuv420p"))
                .unwrap_or(false)
            && v.bits_per_raw_sample
                .as_deref()
                .map(|x| x == "8")
                .unwrap_or(true)
            // Any rotation (90, 180, 270) must be baked into the pixels:
            // MPEG-TS has nowhere to carry the display matrix.
            && (probe::normalize_rotation(probe::rotation_degrees(v)) < 0.5
                || probe::normalize_rotation(probe::rotation_degrees(v)) > 359.5)
            && (probe::sample_aspect_ratio(v) - 1.0).abs() < 0.001
    });
    any && safe
}

fn tag(s: &StreamInfo, k: &str) -> Option<String> {
    s.tags
        .as_ref()
        .and_then(|t| t.get(k))
        .cloned()
        .filter(|v| !v.is_empty())
}

fn language(s: &StreamInfo) -> String {
    tag(s, "language").unwrap_or_else(|| "und".into())
}

fn title(s: &StreamInfo, n: usize) -> String {
    tag(s, "title")
        .unwrap_or_else(|| format!("Track {}", n + 1))
        .replace('"', "'")
}

fn yes(v: bool) -> &'static str {
    if v { "YES" } else { "NO" }
}

fn disposition(s: &StreamInfo, forced: bool) -> bool {
    s.disposition
        .as_ref()
        .map(|d| {
            if forced {
                d.forced != 0
            } else {
                d.default != 0
            }
        })
        .unwrap_or(false)
}

fn is_text_subtitle(s: &StreamInfo) -> bool {
    matches!(
        s.codec_name.as_deref(),
        Some("subrip" | "srt" | "webvtt" | "ass" | "ssa" | "mov_text" | "text")
    )
}

#[allow(clippy::too_many_arguments)]
pub async fn prepare_hls<F>(
    ffmpeg: &str,
    source: &Path,
    final_dir: &Path,
    probe: &MediaProbe,
    max_height: u32,
    preset: &str,
    crf: &str,
    encoder: &str,
    threads: Option<i64>,
    control: Option<&dyn PrepControl>,
    mut progress: F,
) -> Result<(), MediaError>
where
    F: FnMut(f64, Option<f64>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
{
    let tmp = PathBuf::from(format!("{}.partial", final_dir.display()));
    if tmp.exists() {
        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }
    tokio::fs::create_dir_all(tmp.join("video")).await?;
    // Every early `?` below (encode, audio, subtitles, playlist write) would
    // otherwise strand gigabytes in the staging folder: the guard frees it
    // on any error return and is disarmed after the successful rename.
    let staging = StagingGuard::new(tmp.clone());

    run_video(
        ffmpeg,
        source,
        &tmp.join("video"),
        probe,
        max_height,
        preset,
        crf,
        encoder,
        threads,
        control,
        &mut progress,
    )
    .await?;

    let mut audios = Vec::new();
    for (n, s) in probe.audios().enumerate() {
        if let Some(c) = control {
            c.wait_ready().await?;
        }
        let d = tmp.join(format!("audio_{n}"));
        tokio::fs::create_dir_all(&d).await?;
        run_audio(ffmpeg, source, s, &d, threads).await?;
        audios.push((n, s));
    }

    let mut subs = Vec::new();
    for (n, s) in probe.subtitles().enumerate() {
        if !is_text_subtitle(s) {
            tracing::debug!(
                "skipping image/incompatible subtitle stream {} ({:?})",
                s.index,
                s.codec_name
            );
            continue;
        }
        if let Some(c) = control {
            c.wait_ready().await?;
        }
        let d = tmp.join(format!("subs_{n}"));
        tokio::fs::create_dir_all(&d).await?;
        match extract_webvtt(ffmpeg, source, s.index, &d.join("track.vtt")).await {
            Ok(()) => {
                let dur = probe.duration.unwrap_or(1.0).max(1.0);
                tokio::fs::write(
                    d.join("index.m3u8"),
                    format!(
                        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXTINF:{dur:.3},\ntrack.vtt\n#EXT-X-ENDLIST\n",
                        dur.ceil() as u64
                    ),
                )
                .await?;
                subs.push((n, s));
            }
            Err(e) => tracing::warn!(
                "subtitle stream {} could not be converted to WebVTT: {e}",
                s.index
            ),
        }
    }

    let (out_w, out_h) = output_dimensions(probe, max_height);
    let mut master = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-INDEPENDENT-SEGMENTS\n");
    for (n, s) in &audios {
        master.push_str(&format!(
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"{}\",LANGUAGE=\"{}\",DEFAULT={},AUTOSELECT=YES,URI=\"audio_{n}/index.m3u8\"\n",
            title(s, *n),
            language(s),
            yes(disposition(s, false))
        ));
    }
    for (n, s) in &subs {
        master.push_str(&format!(
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"{}\",LANGUAGE=\"{}\",DEFAULT={},AUTOSELECT=YES,FORCED={},URI=\"subs_{n}/index.m3u8\"\n",
            title(s, *n),
            language(s),
            yes(disposition(s, false)),
            yes(disposition(s, true))
        ));
    }
    let res = if out_w > 0 && out_h > 0 {
        format!(",RESOLUTION={out_w}x{out_h}")
    } else {
        String::new()
    };
    master.push_str(&format!(
        "#EXT-X-STREAM-INF:BANDWIDTH=5000000{res}{}{}\nvideo/index.m3u8\n",
        if audios.is_empty() {
            ""
        } else {
            ",AUDIO=\"audio\""
        },
        if subs.is_empty() {
            ""
        } else {
            ",SUBTITLES=\"subs\""
        }
    ));
    tokio::fs::write(tmp.join("index.m3u8"), master).await?;

    if final_dir.exists() {
        tokio::fs::remove_dir_all(final_dir).await?;
    }
    tokio::fs::rename(tmp, final_dir).await?;
    staging.disarm();
    Ok(())
}

/// Frees the `.partial` staging directory when preparation fails anywhere
/// after its creation. The synchronous removal inside `Drop` only runs on
/// the error path, so it never blocks a healthy pipeline.
struct StagingGuard {
    path: PathBuf,
    armed: bool,
}

impl StagingGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn can_copy(probe: &MediaProbe, max_height: u32) -> bool {
    let Some(h) = probe.display_height.or(probe.height) else {
        return false;
    };
    video_is_hls_safe(probe) && h <= max_height
}

#[allow(clippy::too_many_arguments)]
async fn run_video<F>(
    bin: &str,
    src: &Path,
    dir: &Path,
    p: &MediaProbe,
    max: u32,
    preset: &str,
    crf: &str,
    encoder: &str,
    threads: Option<i64>,
    ctl: Option<&dyn PrepControl>,
    progress: &mut F,
) -> Result<(), MediaError>
where
    F: FnMut(f64, Option<f64>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
{
    if let Some(c) = ctl {
        c.wait_ready().await?;
    }
    let copy = can_copy(p, max);
    let (out_w, out_h) = output_dimensions(p, max);
    let mut c = tokio::process::Command::new(bin);
    #[cfg(unix)]
    unsafe {
        c.pre_exec(|| {
            if libc::setsid() == -1 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(src)
        .args(["-map", "0:v:0", "-an"]);
    if let Some(n) = threads.filter(|x| *x > 0) {
        c.args(["-threads", &n.to_string()]);
    }
    if copy {
        c.args(["-c:v", "copy"]);
    } else {
        let nvenc = encoder == ENCODER_NVENC;
        if nvenc {
            // NVENC: constant-quality VBR, same quality knob as `-crf`.
            c.args(["-c:v", "h264_nvenc", "-preset", nvenc_preset(preset)])
                .args(["-rc", "vbr", "-cq", crf])
                .args(["-profile:v", "high"]);
        } else {
            c.args(["-c:v", "libx264", "-preset", preset, "-crf", crf]);
        }
        if out_w > 0 && out_h > 0 {
            // Scale to the exact display geometry, then make the pixels
            // square so no player has to guess the aspect ratio.
            c.args([
                "-vf",
                &format!("scale={out_w}:{out_h}:flags=lanczos,setsar=1,format=yuv420p"),
            ]);
        } else {
            c.args(["-vf", "setsar=1,format=yuv420p"]);
        }
        if nvenc {
            // NVENC ignores -force_key_frames/-sc_threshold: a fixed GOP of
            // exactly one segment with a forced IDR keeps every HLS cut on
            // a keyframe (`-forced-idr 1` — the default 0 emits non-IDR
            // keyframes and players stall on those boundaries).
            let fps = frame_rate(p).unwrap_or(30.0).clamp(1.0, 240.0);
            let keyint = (fps * f64::from(SEGMENT_SECONDS)).round().max(1.0) as u64;
            c.args(["-g", &keyint.to_string()])
                .args(["-forced-idr", "1"])
                .args(["-no-scenecut", "1"]);
        } else {
            c.args([
                "-force_key_frames",
                &format!("expr:gte(t,n_forced*{SEGMENT_SECONDS})"),
            ]);
            c.args(["-sc_threshold", "0"]);
        }
    }
    c.args([
        "-max_muxing_queue_size",
        "4096",
        "-f",
        "hls",
        "-hls_time",
        &SEGMENT_SECONDS.to_string(),
        "-hls_playlist_type",
        "vod",
        "-hls_list_size",
        "0",
        "-hls_flags",
        "independent_segments+temp_file",
        "-hls_segment_filename",
    ])
    .arg(dir.join("seg_%05d.ts"))
    .arg(dir.join("index.m3u8"))
    .args(["-progress", "pipe:1", "-nostats"])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = c
        .spawn()
        .map_err(|e| MediaError::External(format!("ffmpeg spawn failed: {e}")))?;
    if let (Some(x), Some(pid)) = (ctl, child.id()) {
        x.attach(pid);
    }

    // Drain stderr concurrently: a piped stderr that is only read after the
    // process exits can fill its pipe buffer and deadlock a long encode.
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| MediaError::External("ffmpeg stderr unavailable".into()))?;
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    });

    let mut lines = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| MediaError::External("ffmpeg progress unavailable".into()))?,
    )
    .lines();
    while let Some(line) = lines.next_line().await.map_err(MediaError::Io)? {
        if let Some(us) = line
            .strip_prefix("out_time_us=")
            .and_then(|x| x.parse::<f64>().ok())
        {
            let sec = us / 1e6;
            progress(sec, p.duration.map(|d| (sec / d * 100.0).clamp(0.0, 100.0))).await;
        }
    }
    let status = child
        .wait()
        .await
        .map_err(|e| MediaError::External(format!("ffmpeg wait failed: {e}")))?;
    let stderr = stderr_task.await.unwrap_or_default();
    if let Some(x) = ctl {
        x.detach();
        if x.cancelled() {
            return Err(MediaError::Cancelled);
        }
    }
    if !status.success() {
        return Err(MediaError::External(format!(
            "HLS video failed: {}",
            String::from_utf8_lossy(&stderr)
        )));
    }
    Ok(())
}

/// Channel layouts the AAC encoder can write into ADTS (`chan_cfg`).
///
/// FFmpeg has no channel configuration for layouts such as `5.1(side)`,
/// `quad` or `6.1`: it falls back to `chan_cfg=0`, the browser then builds a
/// two-byte AudioSpecificConfig without a PCE, rejects the audio init
/// segment and the player loops forever in `recoverMediaError`. Exotic
/// layouts are therefore rematrixed to the nearest layout the AAC table
/// knows — the channel content is preserved, only the surround positions
/// change (side → back). Returns `None` when the channel count is unknown.
fn aac_layout(channels: u32, layout: Option<&str>) -> Option<&'static str> {
    const SAFE: &[&str] = &["mono", "stereo", "3.0", "4.0", "5.0", "5.1", "7.1"];
    // An already-safe layout keeps its name: no rematrix, no quality loss.
    if let Some(name) = layout
        && let Some(safe) = SAFE.iter().find(|safe| **safe == name)
    {
        return Some(safe);
    }
    // Exotic or unreported: pick the nearest layout from the channel count.
    match channels {
        1 => Some("mono"),
        2 => Some("stereo"),
        3 => Some("3.0"),
        4 => Some("4.0"),
        5 => Some("5.0"),
        6 => Some("5.1"),
        7.. => Some("7.1"),
        _ => None,
    }
}

async fn run_audio(
    bin: &str,
    src: &Path,
    s: &StreamInfo,
    dir: &Path,
    threads: Option<i64>,
) -> Result<(), MediaError> {
    let mut c = tokio::process::Command::new(bin);
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(src)
        .args(["-map", &format!("0:{}", s.index), "-vn"]);
    if let Some(n) = threads.filter(|x| *x > 0) {
        c.args(["-threads", &n.to_string()]);
    }
    let channels = s.channels.unwrap_or(0);
    let safe = aac_layout(channels, s.channel_layout.as_deref());
    // An AAC source is copied only when its layout already has an AAC channel
    // configuration: the browser rebuilds the init segment from the ADTS
    // headers of the copied frames, so a `chan_cfg=0` layout (5.1(side),
    // quad, …) would keep the player in the same reject-and-recover loop.
    let copy = matches!(s.codec_name.as_deref(), Some("aac"))
        && match s.channel_layout.as_deref() {
            Some(name) => safe == Some(name),
            // Nothing reported: one or two channels are always expressible.
            None => channels <= 2,
        };
    if copy {
        c.args(["-c:a", "copy"]);
    } else {
        c.args(["-c:a", "aac", "-profile:a", "aac_low", "-b:a", "160k"]);
        if let Some(layout) = safe {
            c.args(["-af", &format!("aformat=channel_layouts={layout}")]);
        }
    }
    let out = c
        .args([
            "-f",
            "hls",
            "-hls_time",
            &SEGMENT_SECONDS.to_string(),
            "-hls_playlist_type",
            "vod",
            "-hls_list_size",
            "0",
            "-hls_flags",
            "independent_segments+temp_file",
            "-hls_segment_filename",
        ])
        .arg(dir.join("seg_%05d.ts"))
        .arg(dir.join("index.m3u8"))
        .output()
        .await
        .map_err(|e| MediaError::External(format!("ffmpeg audio spawn failed: {e}")))?;
    if !out.status.success() {
        return Err(MediaError::External(format!(
            "HLS audio failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

async fn extract_webvtt(bin: &str, src: &Path, index: u32, out: &Path) -> Result<(), MediaError> {
    let result = tokio::process::Command::new(bin)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(src)
        .args(["-map", &format!("0:{index}"), "-c:s", "webvtt"])
        .arg(out)
        .output()
        .await
        .map_err(|e| MediaError::External(format!("ffmpeg subtitle spawn failed: {e}")))?;
    if !result.status.success() {
        return Err(MediaError::External(format!(
            "subtitle extraction failed: {}",
            String::from_utf8_lossy(&result.stderr)
        )));
    }
    if !out.is_file() {
        return Err(MediaError::External(
            "subtitle extraction produced no file".into(),
        ));
    }
    Ok(())
}

/// Encode a single lower-resolution video variant into `out_dir`. Used by the
/// "convert to smaller quality" task; it shares the import-time encoder
/// settings and process-control plumbing. Because the target height is always
/// below the source, this always scales + encodes (never stream-copies).
#[allow(clippy::too_many_arguments)]
pub async fn prepare_video_variant<F>(
    ffmpeg: &str,
    source: &Path,
    out_dir: &Path,
    probe: &MediaProbe,
    height: u32,
    preset: &str,
    crf: &str,
    encoder: &str,
    threads: Option<i64>,
    control: Option<&dyn PrepControl>,
    mut progress: F,
) -> Result<(), MediaError>
where
    F: FnMut(f64, Option<f64>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
{
    tokio::fs::create_dir_all(out_dir).await?;
    run_video(
        ffmpeg,
        source,
        out_dir,
        probe,
        height,
        preset,
        crf,
        encoder,
        threads,
        control,
        &mut progress,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{Disposition, StreamInfo};

    fn probe(w: u32, h: u32, rotation: Option<f64>, sar: &str) -> MediaProbe {
        let stream = StreamInfo {
            index: 0,
            codec_name: Some("h264".into()),
            codec_type: "video".into(),
            channels: None,
            channel_layout: None,
            width: Some(w),
            height: Some(h),
            profile: None,
            level: None,
            pix_fmt: Some("yuv420p".into()),
            bits_per_raw_sample: Some("8".into()),
            r_frame_rate: Some("24/1".into()),
            tags: None,
            disposition: Some(Disposition::default()),
            sample_aspect_ratio: Some(sar.into()),
            side_data_list: rotation.map(|r| vec![probe::SideData { rotation: Some(r) }]),
        };
        let (dw, dh) = probe::display_dimensions(&stream);
        MediaProbe {
            duration: Some(60.0),
            width: Some(w),
            height: Some(h),
            display_width: Some(dw),
            display_height: Some(dh),
            rotation: probe::rotation_degrees(&stream),
            sample_aspect_ratio: probe::sample_aspect_ratio(&stream),
            video_codec: Some("h264".into()),
            audio_codec: None,
            container: Some("mov,mp4".into()),
            streams: vec![stream],
        }
    }

    #[test]
    fn portrait_rotation_swaps_dimensions() {
        let p = probe(1920, 1080, Some(-90.0), "1:1");
        assert_eq!(
            (p.display_width, p.display_height),
            (Some(1080), Some(1920))
        );
        // The height cap still applies to portrait video; the aspect ratio
        // must be preserved (608x1080, not a stretched 1080x1080).
        assert_eq!(output_dimensions(&p, 1080), (608, 1080));
        assert_eq!(output_dimensions(&p, 1920), (1080, 1920));
    }

    #[test]
    fn anamorphic_sar_is_applied() {
        let p = probe(720, 576, None, "16:11");
        assert_eq!(p.display_width, Some(1047));
        assert_eq!(p.display_height, Some(576));
    }

    #[test]
    fn caps_height_without_upscaling() {
        let p = probe(3840, 1600, None, "1:1");
        assert_eq!(output_dimensions(&p, 1080), (2592, 1080));
        assert_eq!(output_dimensions(&p, 2160), (3840, 1600));
        // Never upscale a small source.
        let small = probe(640, 360, None, "1:1");
        assert_eq!(output_dimensions(&small, 1080), (640, 360));
    }

    #[test]
    fn rotated_or_anamorphic_sources_are_not_stream_copied() {
        assert!(video_is_hls_safe(&probe(1920, 1080, None, "1:1")));
        assert!(!video_is_hls_safe(&probe(1920, 1080, Some(90.0), "1:1")));
        assert!(!video_is_hls_safe(&probe(1920, 1080, Some(180.0), "1:1")));
        assert!(!video_is_hls_safe(&probe(720, 576, None, "16:11")));
    }

    #[test]
    fn exotic_layouts_map_to_an_aac_channel_config() {
        // Layouts without an AAC chan_cfg are rematrixed to the nearest one.
        assert_eq!(aac_layout(6, Some("5.1(side)")), Some("5.1"));
        assert_eq!(aac_layout(4, Some("quad")), Some("4.0"));
        assert_eq!(aac_layout(7, Some("6.1")), Some("7.1"));
        assert_eq!(aac_layout(8, Some("7.1(wide)")), Some("7.1"));
        assert_eq!(aac_layout(3, Some("2.1")), Some("3.0"));
        // A safe layout keeps its own name: no rematrix, no quality loss.
        assert_eq!(aac_layout(6, Some("5.1")), Some("5.1"));
        assert_eq!(aac_layout(2, Some("stereo")), Some("stereo"));
        assert_eq!(aac_layout(1, Some("mono")), Some("mono"));
        // Unnamed streams fall back to the channel count; unknown stays unknown.
        assert_eq!(aac_layout(6, None), Some("5.1"));
        assert_eq!(aac_layout(8, None), Some("7.1"));
        assert_eq!(aac_layout(0, None), None);
    }

    #[test]
    fn x264_presets_map_onto_nvenc_presets() {
        // x264 names from the settings are translated, explicit p1..p7
        // names pass through untouched for GPU-tuned deployments.
        assert_eq!(nvenc_preset("ultrafast"), "p1");
        assert_eq!(nvenc_preset("veryfast"), "p3");
        assert_eq!(nvenc_preset("medium"), "p5");
        assert_eq!(nvenc_preset("veryslow"), "p7");
        assert_eq!(nvenc_preset("p6"), "p6");
        assert_eq!(nvenc_preset("something-else"), "p4");
    }
}
