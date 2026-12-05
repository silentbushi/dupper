use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use dupper_core::{
    Error, FileEntry, HashCache, MediaKind, ProgressEvent, ScanError, Stage, VideoFingerprint,
    VideoMeta,
};
use rayon::prelude::*;
use serde::Deserialize;

use crate::Ffmpeg;
use crate::phash::{SIDE, phash};

/// Bump when the sampling or hashing changes so cached fingerprints get recomputed.
pub const FINGERPRINT_VERSION: i64 = 1;
/// Frames sampled per video, evenly spaced at 10 %, 20 % … 90 % of its duration.
pub const FRAMES: usize = 9;

/// Up to this length the whole video is decoded once instead of seeking. AI clips
/// often have a single keyframe, so each accurate seek decodes from the start; on
/// the library this was calibrated on, one pass was 2-3x faster up to 30 s and lost
/// beyond it. Both paths yield identical frames.
const SEQUENTIAL_MAX_MS: u64 = 30_000;

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const FRAMES_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Deserialize)]
struct ProbeStream {
    width: Option<u32>,
    height: Option<u32>,
    codec_name: Option<String>,
    bit_rate: Option<String>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    bit_rate: Option<String>,
}

pub fn probe(ff: &Ffmpeg, path: &Path) -> io::Result<VideoMeta> {
    let mut args: Vec<OsString> = [
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height,codec_name,bit_rate:format=duration,bit_rate",
        "-of",
        "json",
    ]
    .map(OsString::from)
    .to_vec();
    args.push(path.into());
    let out = ff.ffprobe(&args, PROBE_TIMEOUT)?;
    let probe: Probe = serde_json::from_slice(&out).map_err(io::Error::other)?;
    let stream = probe
        .streams
        .into_iter()
        .next()
        .ok_or_else(|| io::Error::other("no tiene pista de video"))?;
    let format = probe.format.unwrap_or(ProbeFormat {
        duration: None,
        bit_rate: None,
    });
    let duration = format
        .duration
        .and_then(|d| d.parse::<f64>().ok())
        .filter(|d| *d > 0.0)
        .ok_or_else(|| io::Error::other("duración desconocida"))?;
    let bitrate = stream
        .bit_rate
        .or(format.bit_rate)
        .and_then(|b| b.parse().ok())
        .unwrap_or(0);
    Ok(VideoMeta {
        width: stream.width.unwrap_or(0),
        height: stream.height.unwrap_or(0),
        duration_ms: (duration * 1000.0) as u64,
        bitrate,
        codec: stream.codec_name.unwrap_or_default(),
    })
}

/// Hashes `FRAMES` evenly spaced frames. A frame that can't be decoded counts as
/// "no information" rather than failing the whole video.
pub fn fingerprint(ff: &Ffmpeg, path: &Path, duration_ms: u64) -> VideoFingerprint {
    let times: Vec<String> = (1..=FRAMES)
        .map(|i| {
            let seconds = duration_ms as f64 / 1000.0 * i as f64 / (FRAMES + 1) as f64;
            format!("{seconds:.3}")
        })
        .collect();
    let frames = (duration_ms <= SEQUENTIAL_MAX_MS)
        .then(|| sequential_frames(ff, path, &times))
        .flatten()
        .unwrap_or_else(|| seek_frames(ff, path, &times));
    VideoFingerprint {
        frames: frames
            .iter()
            .map(|f| f.as_deref().and_then(phash))
            .collect(),
    }
}

/// Grayscale `SIDE`×`SIDE` frame; `None` when the decoder produced nothing there.
type Frame = Option<Vec<u8>>;

fn scale_filter() -> String {
    format!("scale={SIDE}:{SIDE}:flags=area,format=gray")
}

/// Decodes the video once, keeping the first frame at or after each timestamp: the
/// same frame an accurate `-ss` seek lands on. `None` unless every frame was found
/// (the stream may end before the container's duration), so the caller can fall
/// back to seeking and learn which ones are missing.
fn sequential_frames(ff: &Ffmpeg, path: &Path, times: &[String]) -> Option<Vec<Frame>> {
    let select = times
        .iter()
        .map(|t| format!("gte(t\\,{t})*lt(prev_t\\,{t})"))
        .collect::<Vec<_>>()
        .join("+");
    let mut args: Vec<OsString> = vec!["-v".into(), "error".into(), "-i".into(), path.into()];
    args.extend(
        [
            "-an",
            "-sn",
            "-vf",
            &format!("select='{select}',{}", scale_filter()),
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-",
        ]
        .map(OsString::from),
    );
    let out = ff.ffmpeg(&args, FRAMES_TIMEOUT).ok()?;
    (out.len() == SIDE * SIDE * times.len())
        .then(|| out.chunks(SIDE * SIDE).map(|f| Some(f.to_vec())).collect())
}

/// One accurate seek per timestamp, all in a single FFmpeg process: one input per
/// seek, each mapped to its own output file so a failed seek leaves just its slot
/// empty.
fn seek_frames(ff: &Ffmpeg, path: &Path, times: &[String]) -> Vec<Frame> {
    let Ok(dir) = tempfile::tempdir() else {
        return vec![None; times.len()];
    };
    let mut args: Vec<OsString> = vec!["-v".into(), "error".into(), "-y".into()];
    for t in times {
        args.extend(["-ss".into(), t.into(), "-i".into(), path.into()]);
    }
    let outputs: Vec<_> = (0..times.len())
        .map(|k| dir.path().join(format!("{k}.raw")))
        .collect();
    let scale = scale_filter();
    for (k, out) in outputs.iter().enumerate() {
        let map = format!("{k}:v:0");
        args.extend(
            [
                "-map",
                &map,
                "-frames:v",
                "1",
                "-an",
                "-sn",
                "-vf",
                &scale,
                "-f",
                "rawvideo",
            ]
            .map(OsString::from),
        );
        args.push(out.into());
    }
    // A seek past the last frame can make FFmpeg report failure while the other
    // outputs are fine, so the outputs are read regardless.
    let _ = ff.ffmpeg(&args, FRAMES_TIMEOUT);
    outputs
        .iter()
        .map(|out| std::fs::read(out).ok().filter(|f| f.len() == SIDE * SIDE))
        .collect()
}

/// Up to this length, color frames are taken in one decoding pass.
const COLOR_SEQUENTIAL_MAX_MS: u64 = 60_000;
const COLOR_FRAMES_TIMEOUT: Duration = Duration::from_secs(300);

/// Evenly spaced timestamps (ms) at least `every_ms` apart, at most `max` of them,
/// each in the middle of its slice of the video.
pub fn frame_times(duration_ms: u64, every_ms: u64, max: usize) -> Vec<u64> {
    let n = duration_ms.div_ceil(every_ms.max(1)).clamp(1, max.max(1) as u64);
    (0..n)
        .map(|k| (duration_ms as f64 * (k as f64 + 0.5) / n as f64) as u64)
        .collect()
}

/// Color frames at `times_ms`, shrunk to fit `side`×`side` (never enlarged) and
/// upright (FFmpeg applies the rotation phones record). Frames that couldn't be
/// decoded are left out.
pub fn color_frames(
    ff: &Ffmpeg,
    path: &Path,
    duration_ms: u64,
    times_ms: &[u64],
    side: u32,
) -> Vec<(u64, ::image::RgbImage)> {
    let times: Vec<String> = times_ms
        .iter()
        .map(|t| format!("{:.3}", *t as f64 / 1000.0))
        .collect();
    let scale = format!(
        "scale='min({side},iw)':'min({side},ih)':force_original_aspect_ratio=decrease,format=rgb24"
    );
    let frames = (duration_ms <= COLOR_SEQUENTIAL_MAX_MS)
        .then(|| sequential_color(ff, path, &times, &scale))
        .flatten()
        .unwrap_or_else(|| seek_color(ff, path, &times, &scale));
    times_ms
        .iter()
        .zip(frames)
        .filter_map(|(t, f)| Some((*t, f?)))
        .collect()
}

fn sequential_color(
    ff: &Ffmpeg,
    path: &Path,
    times: &[String],
    scale: &str,
) -> Option<Vec<Option<::image::RgbImage>>> {
    let select = times
        .iter()
        .map(|t| format!("gte(t\\,{t})*lt(prev_t\\,{t})"))
        .collect::<Vec<_>>()
        .join("+");
    let mut args: Vec<OsString> = vec!["-v".into(), "error".into(), "-i".into(), path.into()];
    args.extend(
        [
            "-an",
            "-sn",
            "-vf",
            &format!("select='{select}',{scale}"),
            "-fps_mode",
            "passthrough",
            "-f",
            "image2pipe",
            "-c:v",
            "ppm",
            "-",
        ]
        .map(OsString::from),
    );
    let out = ff.ffmpeg(&args, COLOR_FRAMES_TIMEOUT).ok()?;
    let frames = parse_ppms(&out);
    (frames.len() == times.len()).then(|| frames.into_iter().map(Some).collect())
}

/// Seeks opened per FFmpeg process. Each seek is a separate input with its own
/// decoder: 40 at once on a 4K movie took 4–6 GB.
const SEEK_BATCH: usize = 8;

fn seek_color(ff: &Ffmpeg, path: &Path, times: &[String], scale: &str) -> Vec<Option<::image::RgbImage>> {
    times
        .chunks(SEEK_BATCH)
        .flat_map(|chunk| seek_color_batch(ff, path, chunk, scale))
        .collect()
}

fn seek_color_batch(ff: &Ffmpeg, path: &Path, times: &[String], scale: &str) -> Vec<Option<::image::RgbImage>> {
    let Ok(dir) = tempfile::tempdir() else {
        return vec![None; times.len()];
    };
    let mut args: Vec<OsString> = vec!["-v".into(), "error".into(), "-y".into()];
    for t in times {
        // One decoding thread per seek: it only decodes from the previous keyframe,
        // and every extra thread holds its own frames.
        args.extend([
            "-threads".into(),
            "1".into(),
            "-ss".into(),
            t.into(),
            "-i".into(),
            path.into(),
        ]);
    }
    let outputs: Vec<_> = (0..times.len())
        .map(|k| dir.path().join(format!("{k}.ppm")))
        .collect();
    for (k, out) in outputs.iter().enumerate() {
        let map = format!("{k}:v:0");
        args.extend(
            [
                "-map", &map, "-frames:v", "1", "-an", "-sn", "-vf", scale, "-f", "image2pipe",
                "-c:v", "ppm",
            ]
            .map(OsString::from),
        );
        args.push(out.into());
    }
    let _ = ff.ffmpeg(&args, COLOR_FRAMES_TIMEOUT);
    outputs
        .iter()
        .map(|out| {
            let bytes = std::fs::read(out).ok()?;
            parse_ppms(&bytes).into_iter().next()
        })
        .collect()
}

/// Splits concatenated binary PPM (`P6`, 8-bit) images.
fn parse_ppms(mut data: &[u8]) -> Vec<::image::RgbImage> {
    let mut out = Vec::new();
    while let Some((w, h, body)) = ppm_header(data) {
        let len = w as usize * h as usize * 3;
        if body.len() < len {
            break;
        }
        match ::image::RgbImage::from_raw(w, h, body[..len].to_vec()) {
            Some(img) => out.push(img),
            None => break,
        }
        data = &body[len..];
    }
    out
}

/// Width, height and the pixel bytes that follow a `P6` header.
fn ppm_header(data: &[u8]) -> Option<(u32, u32, &[u8])> {
    let rest = data.strip_prefix(b"P6")?;
    let mut fields = [0u32; 3];
    let mut i = 0;
    for field in &mut fields {
        while rest.get(i)?.is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while rest.get(i)?.is_ascii_digit() {
            i += 1;
        }
        *field = std::str::from_utf8(&rest[start..i]).ok()?.parse().ok()?;
    }
    // A single whitespace byte separates the header from the pixels.
    let [w, h, max] = fields;
    (max == 255 && w > 0 && h > 0).then(|| (w, h, &rest[i + 1..]))
}

#[derive(Debug, Default)]
pub struct VideoAnalysis {
    /// Parallel to the input files; `None` for images and failed videos.
    pub fingerprints: Vec<Option<VideoFingerprint>>,
    pub errors: Vec<ScanError>,
    pub cache_hits: usize,
}

/// Probes and fingerprints every video in `files`, storing the metadata in each
/// entry's `video` field. Results are cached per file; on cancellation the work done
/// so far is kept in the cache.
pub fn analyze_videos(
    files: &mut [FileEntry],
    ff: &Ffmpeg,
    cache: Option<&mut HashCache>,
    pool: &rayon::ThreadPool,
    cancel: &AtomicBool,
    progress: &(dyn Fn(ProgressEvent) + Sync),
) -> dupper_core::Result<VideoAnalysis> {
    let videos: Vec<usize> = (0..files.len())
        .filter(|&i| files[i].kind == MediaKind::Video)
        .collect();
    let cached: Vec<Option<(VideoMeta, VideoFingerprint)>> = match cache.as_deref() {
        Some(c) => videos
            .iter()
            .map(|&i| c.get_video(&files[i], FINGERPRINT_VERSION))
            .collect::<dupper_core::Result<_>>()?,
        None => vec![None; videos.len()],
    };
    let hits = AtomicUsize::new(0);

    progress(ProgressEvent::StageStarted {
        stage: Stage::VideoFingerprint,
        files: videos.len(),
    });
    let shared: &[FileEntry] = files;
    let results: Vec<io::Result<(VideoMeta, VideoFingerprint, bool)>> = pool.install(|| {
        videos
            .par_iter()
            .zip(cached)
            .map(|(&i, hit)| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let r = match hit {
                    Some((meta, fp)) => {
                        hits.fetch_add(1, Ordering::Relaxed);
                        Ok((meta, fp, false))
                    }
                    None => probe(ff, &shared[i].path).map(|meta| {
                        let fp = fingerprint(ff, &shared[i].path, meta.duration_ms);
                        (meta, fp, true)
                    }),
                };
                progress(ProgressEvent::FileDone {
                    stage: Stage::VideoFingerprint,
                    bytes: shared[i].size,
                });
                r
            })
            .collect()
    });

    let mut analysis = VideoAnalysis {
        fingerprints: vec![None; files.len()],
        ..Default::default()
    };
    let mut fresh = Vec::new();
    for (&i, r) in videos.iter().zip(results) {
        match r {
            Ok((meta, fp, is_new)) => {
                if is_new {
                    fresh.push((i, meta.clone(), fp.clone()));
                }
                files[i].video = Some(meta);
                analysis.fingerprints[i] = Some(fp);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => analysis.errors.push(ScanError {
                path: Some(files[i].path.clone()),
                message: format!("no se pudo analizar el video: {e}"),
            }),
        }
    }
    if let Some(c) = cache {
        c.put_videos(
            FINGERPRINT_VERSION,
            fresh.iter().map(|(i, m, f)| (&files[*i], m, f)),
        )?;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    analysis.cache_hits = hits.into_inner();
    Ok(analysis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn sequential_and_seeking_pick_the_same_frames() {
        let Some(ff) = Ffmpeg::locate() else {
            eprintln!("FFmpeg not found; skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        // A single keyframe (like many AI clips) and a regular 1 s GOP.
        for gop in ["1000", "25"] {
            let clip = dir.path().join(format!("g{gop}.mp4"));
            let ok = Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                .arg("testsrc2=size=320x240:rate=25:duration=12")
                .args(["-c:v", "libx264", "-g", gop, "-bf", "2"])
                .arg(&clip)
                .status()
                .unwrap()
                .success();
            assert!(ok);
            let mut times: Vec<String> = (1..=FRAMES)
                .map(|i| format!("{:.3}", 12.0 * i as f64 / (FRAMES + 1) as f64))
                .collect();
            let seq = sequential_frames(&ff, &clip, &times).expect("every frame found");
            assert_eq!(seq, seek_frames(&ff, &clip, &times), "gop {gop}");

            times.push("30.000".into());
            assert!(sequential_frames(&ff, &clip, &times).is_none());
            let seek = seek_frames(&ff, &clip, &times);
            assert!(seek[..FRAMES].iter().all(Option::is_some));
            assert_eq!(seek[FRAMES], None, "past the end");
        }
    }

    #[test]
    fn frame_times_are_spread_and_capped() {
        assert_eq!(frame_times(5_000, 2_000, 40), [833, 2500, 4166]);
        assert_eq!(frame_times(500, 2_000, 40), [250]);
        let long = frame_times(3_600_000, 2_000, 40);
        assert_eq!(long.len(), 40);
        assert_eq!(long[0], 45_000);
    }

    #[test]
    fn parses_concatenated_ppms() {
        let mut data = b"P6\n2 1\n255\n".to_vec();
        data.extend([255, 0, 0, 0, 255, 0]);
        data.extend(b"P6 1 1 255\n");
        data.extend([1, 2, 3]);
        let frames = parse_ppms(&data);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].get_pixel(1, 0).0, [0, 255, 0]);
        assert_eq!(frames[1].get_pixel(0, 0).0, [1, 2, 3]);
        assert!(parse_ppms(b"P6\n2 2\n255\n\x00").is_empty(), "truncated");
    }

    #[test]
    fn color_frames_are_upright_and_shrunk() {
        let Some(ff) = Ffmpeg::locate() else {
            eprintln!("FFmpeg not found; skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        // 10 s and 70 s clips: one pass and seeking. The phone-style rotation tag
        // turns 640×360 into a portrait frame.
        for secs in [10, 70] {
            let plain = dir.path().join(format!("p{secs}.mp4"));
            let clip = dir.path().join(format!("c{secs}.mp4"));
            let ok = Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                .arg(format!("testsrc2=size=640x360:rate=10:duration={secs}"))
                .args(["-c:v", "libx264"])
                .arg(&plain)
                .status()
                .unwrap()
                .success()
                && Command::new("ffmpeg")
                    .args(["-v", "error", "-y", "-display_rotation", "90", "-i"])
                    .arg(&plain)
                    .args(["-c", "copy"])
                    .arg(&clip)
                    .status()
                    .unwrap()
                    .success();
            assert!(ok);
            let meta = probe(&ff, &clip).unwrap();
            let times = frame_times(meta.duration_ms, 2_000, 40);
            let frames = color_frames(&ff, &clip, meta.duration_ms, &times, 320);
            assert_eq!(frames.len(), times.len(), "{secs} s");
            for (_, f) in &frames {
                assert_eq!(f.dimensions(), (180, 320), "{secs} s");
            }
        }
    }
}
