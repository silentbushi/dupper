//! Preview JPEGs for files the webview can't display itself (HEIC, RAW, HEVC video),
//! cached on disk by path, size and modification time.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use dupper_core::MediaKind;
use image::ImageFormat;

use crate::Ffmpeg;
use crate::image::decode;
use crate::video::probe;

/// Longest side of a preview, in pixels.
const THUMB_SIZE: u32 = 480;
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(30);

/// `%LOCALAPPDATA%\Dupper\thumbs`.
pub fn default_dir() -> Option<PathBuf> {
    dupper_core::HashCache::default_path().and_then(|p| p.parent().map(|d| d.join("thumbs")))
}

/// Path of a JPEG preview of `path`, generating it into `dir` the first time.
pub fn thumbnail(path: &Path, ff: Option<&Ffmpeg>, dir: &Path) -> io::Result<PathBuf> {
    thumbnail_at(path, ff, dir, None)
}

/// Like [`thumbnail`]; for a video, the frame at `at_ms` when given (instead of
/// one at 10 % of its length).
pub fn thumbnail_at(path: &Path, ff: Option<&Ffmpeg>, dir: &Path, at_ms: Option<u64>) -> io::Result<PathBuf> {
    let meta = fs::metadata(path)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let at = at_ms.map_or_else(String::new, |ms| format!("|{ms}"));
    let key = blake3::hash(format!("{}|{}|{mtime}{at}", path.display(), meta.len()).as_bytes());
    let out = dir.join(format!("{}.jpg", &key.to_hex()[..32]));
    if out.is_file() {
        return Ok(out);
    }
    fs::create_dir_all(dir)?;
    // Write to a temporary name first so a half-written file is never served.
    let tmp = out.with_extension("tmp");
    match MediaKind::from_path(path) {
        Some(MediaKind::Video) => video_frame(path, ff, at_ms, &tmp)?,
        _ => {
            let image = decode(path, ff)?.image.thumbnail(THUMB_SIZE, THUMB_SIZE);
            image
                .to_rgb8()
                .save_with_format(&tmp, ImageFormat::Jpeg)
                .map_err(io::Error::other)?;
        }
    }
    fs::rename(&tmp, &out)?;
    Ok(out)
}

/// The frame at `at_ms`, or at 10 % of the video so intros and fade-ins are skipped.
fn video_frame(path: &Path, ff: Option<&Ffmpeg>, at_ms: Option<u64>, out: &Path) -> io::Result<()> {
    let ff = ff.ok_or_else(|| io::Error::other("se necesita FFmpeg para la vista previa"))?;
    let at = match at_ms {
        Some(ms) => ms as f64 / 1000.0,
        None => probe(ff, path).map_or(0.0, |m| m.duration_ms as f64 / 1000.0 * 0.1),
    };
    let mut args: Vec<OsString> = vec![
        "-v".into(),
        "error".into(),
        "-y".into(),
        "-ss".into(),
        format!("{at:.3}").into(),
        "-i".into(),
    ];
    args.push(path.into());
    let fit = format!("scale={THUMB_SIZE}:{THUMB_SIZE}:force_original_aspect_ratio=decrease");
    args.extend(
        [
            "-frames:v",
            "1",
            "-vf",
            &fit,
            "-f",
            "image2",
            "-c:v",
            "mjpeg",
        ]
        .map(OsString::from),
    );
    args.push(out.into());
    ff.ffmpeg(&args, FFMPEG_TIMEOUT)?;
    if out.is_file() {
        Ok(())
    } else {
        Err(io::Error::other("FFmpeg no generó la vista previa"))
    }
}
