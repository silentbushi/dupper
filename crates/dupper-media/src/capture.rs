//! Capture date and camera for renaming: EXIF for photos, QuickTime tags for videos.
//! Reads as little as possible, since libraries often live on a NAS.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveDateTime, Utc};
use dupper_core::{
    CaptureMeta, Error, FileEntry, HashCache, MediaKind, ProgressEvent, ScanError, Stage,
};
use rayon::prelude::*;
use serde::Deserialize;

use crate::Ffmpeg;
use crate::image::{IMAGE_FINGERPRINT_VERSION, read_exif, read_exif_from};

/// Bump when the extraction changes so cached values get re-read.
pub const CAPTURE_VERSION: i64 = 1;

/// JPEG and PNG keep their metadata in the first few kilobytes (ComfyUI PNGs carry
/// their workflow there too, hence the margin).
const HEAD: u64 = 256 * 1024;
/// Containers whose EXIF can sit anywhere in the file.
const SEEK_EXTS: &[&str] = &[
    "heic", "heif", "avif", "webp", "tif", "tiff", "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw",
    "srf", "sr2", "rw2", "rwl", "raf", "orf", "pef", "srw", "x3f", "3fr", "iiq",
];
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Capture metadata of one file. Videos need `ff`; without it they get none.
pub fn read_capture(path: &Path, kind: MediaKind, ff: Option<&Ffmpeg>) -> io::Result<CaptureMeta> {
    match (kind, ff) {
        (MediaKind::Image, _) => image_capture(path),
        (MediaKind::Video, Some(ff)) => video_capture(ff, path),
        (MediaKind::Video, None) => Ok(CaptureMeta::default()),
    }
}

fn image_capture(path: &Path) -> io::Result<CaptureMeta> {
    let mut file = File::open(path)?;
    let mut head = Vec::new();
    (&mut file).take(HEAD).read_to_end(&mut head)?;
    let mut exif = read_exif(&head);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if exif.taken_at.is_none() && head.len() as u64 == HEAD && SEEK_EXTS.contains(&ext.as_str()) {
        file.rewind()?;
        exif = read_exif_from(&mut BufReader::new(file));
    }
    Ok(CaptureMeta {
        taken_at: exif.taken_at.filter(|d| plausible(d)),
        camera: exif.camera,
    })
}

#[derive(Deserialize)]
struct Probe {
    format: Option<Tagged>,
    #[serde(default)]
    streams: Vec<Tagged>,
}

#[derive(Deserialize)]
struct Tagged {
    #[serde(default)]
    tags: HashMap<String, String>,
}

fn video_capture(ff: &Ffmpeg, path: &Path) -> io::Result<CaptureMeta> {
    let mut args: Vec<OsString> = [
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "format_tags:stream_tags=creation_time",
        "-of",
        "json",
    ]
    .map(OsString::from)
    .to_vec();
    args.push(path.into());
    let out = ff.ffprobe(&args, PROBE_TIMEOUT)?;
    let probe: Probe = serde_json::from_slice(&out).map_err(io::Error::other)?;
    let mut tags: HashMap<String, String> = HashMap::new();
    for t in probe.streams.into_iter().chain(probe.format) {
        // Container tags win over stream tags; keys are case-insensitive in practice.
        tags.extend(t.tags.into_iter().map(|(k, v)| (k.to_lowercase(), v)));
    }
    Ok(quicktime_capture(&tags))
}

/// Interprets QuickTime/MP4 tags. Phones write `creation_time` in UTC; Apple adds
/// `com.apple.quicktime.creationdate` with the local time and offset, which wins.
fn quicktime_capture(tags: &HashMap<String, String>) -> CaptureMeta {
    let get = |k: &str| tags.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    let taken_at = get("com.apple.quicktime.creationdate")
        .and_then(local_wall_time)
        .or_else(|| get("creation_time").and_then(utc_to_local))
        .filter(|d| plausible(d));
    let make = get("com.apple.quicktime.make")
        .or_else(|| get("com.android.manufacturer"))
        .or_else(|| get("make"));
    let model = get("com.apple.quicktime.model")
        .or_else(|| get("com.android.model"))
        .or_else(|| get("model"));
    let camera = match (make, model) {
        (Some(make), Some(model)) if model.to_lowercase().starts_with(&make.to_lowercase()) => {
            Some(model.to_string())
        }
        (Some(make), Some(model)) => Some(format!("{make} {model}")),
        (make, model) => make.or(model).map(str::to_string),
    };
    CaptureMeta { taken_at, camera }
}

const FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// `2023-07-14T18:22:05-0500` → `2023-07-14 18:22:05` (the wall time as recorded).
fn local_wall_time(s: &str) -> Option<String> {
    let head = s.get(..19)?;
    NaiveDateTime::parse_from_str(head, "%Y-%m-%dT%H:%M:%S")
        .ok()
        .map(|d| d.format(FORMAT).to_string())
}

/// `2023-07-14T23:22:05.000000Z` → this computer's local time.
fn utc_to_local(s: &str) -> Option<String> {
    let head = s.get(..19)?;
    let utc = NaiveDateTime::parse_from_str(head, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(head, FORMAT))
        .ok()?;
    let local: DateTime<Local> = DateTime::<Utc>::from_naive_utc_and_offset(utc, Utc).into();
    Some(local.format(FORMAT).to_string())
}

/// Rejects placeholder dates (1904/1970 epochs, unset camera clocks) and the future.
fn plausible(date: &str) -> bool {
    let Ok(d) = NaiveDateTime::parse_from_str(date, FORMAT) else {
        return false;
    };
    d.year() >= 1990 && d <= Local::now().naive_local() + chrono::Duration::days(1)
}

#[derive(Debug, Default)]
pub struct CaptureAnalysis {
    /// Parallel to the input files; `None` where reading failed.
    pub captures: Vec<Option<CaptureMeta>>,
    pub errors: Vec<ScanError>,
    pub cache_hits: usize,
}

/// Reads the capture metadata of every file, reusing what the similar-photo search
/// already extracted. Videos are skipped (left empty) without FFmpeg.
pub fn analyze_captures(
    files: &[FileEntry],
    ff: Option<&Ffmpeg>,
    cache: Option<&mut HashCache>,
    pool: &rayon::ThreadPool,
    cancel: &AtomicBool,
    progress: &(dyn Fn(ProgressEvent) + Sync),
) -> dupper_core::Result<CaptureAnalysis> {
    let mut cached: Vec<Option<CaptureMeta>> = Vec::with_capacity(files.len());
    for f in files {
        let hit = match cache.as_deref() {
            None => None,
            Some(c) => match c.get_capture(f, CAPTURE_VERSION)? {
                Some(meta) => Some(meta),
                None if f.kind == MediaKind::Image => c
                    .get_image(f, IMAGE_FINGERPRINT_VERSION)?
                    .map(|(meta, _)| CaptureMeta {
                        taken_at: meta.taken_at.filter(|d| plausible(d)),
                        camera: meta.camera,
                    }),
                None => None,
            },
        };
        cached.push(hit);
    }
    let hits = AtomicUsize::new(0);

    progress(ProgressEvent::StageStarted {
        stage: Stage::Metadata,
        files: files.len(),
    });
    let results: Vec<io::Result<(CaptureMeta, bool)>> = pool.install(|| {
        files
            .par_iter()
            .zip(cached)
            .map(|(f, hit)| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let r = match hit {
                    Some(meta) => {
                        hits.fetch_add(1, Ordering::Relaxed);
                        Ok((meta, false))
                    }
                    None => read_capture(&f.path, f.kind, ff).map(|m| (m, true)),
                };
                progress(ProgressEvent::FileDone {
                    stage: Stage::Metadata,
                    bytes: 0,
                });
                r
            })
            .collect()
    });

    let mut analysis = CaptureAnalysis {
        captures: vec![None; files.len()],
        ..Default::default()
    };
    let mut fresh = Vec::new();
    for (i, r) in results.into_iter().enumerate() {
        match r {
            Ok((meta, is_new)) => {
                // A video read without FFmpeg isn't final; read it again next time.
                if is_new && (files[i].kind == MediaKind::Image || ff.is_some()) {
                    fresh.push((i, meta.clone()));
                }
                analysis.captures[i] = Some(meta);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => analysis.errors.push(ScanError {
                path: Some(files[i].path.clone()),
                message: format!("no se pudieron leer los metadatos: {e}"),
            }),
        }
    }
    if let Some(c) = cache {
        c.put_captures(CAPTURE_VERSION, fresh.iter().map(|(i, m)| (&files[*i], m)))?;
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

    fn tags(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn apple_local_date_wins_over_utc_creation_time() {
        let meta = quicktime_capture(&tags(&[
            ("creation_time", "2023-07-14T23:22:05.000000Z"),
            (
                "com.apple.quicktime.creationdate",
                "2023-07-14T18:22:05-0500",
            ),
            ("com.apple.quicktime.make", "Apple"),
            ("com.apple.quicktime.model", "iPhone 14 Pro"),
        ]));
        assert_eq!(meta.taken_at.as_deref(), Some("2023-07-14 18:22:05"));
        assert_eq!(meta.camera.as_deref(), Some("Apple iPhone 14 Pro"));
    }

    #[test]
    fn utc_creation_time_is_converted_to_local() {
        let meta = quicktime_capture(&tags(&[("creation_time", "2023-07-14T23:22:05.000000Z")]));
        let expected = DateTime::parse_from_rfc3339("2023-07-14T23:22:05Z")
            .unwrap()
            .with_timezone(&Local)
            .format(FORMAT)
            .to_string();
        assert_eq!(meta.taken_at, Some(expected));
    }

    /// A minimal JPEG whose APP1 segment holds Make, Model and DateTimeOriginal.
    fn jpeg_with_exif(date: &str, make: &str, model: &str) -> Vec<u8> {
        let ascii = |s: &str| {
            let mut b = s.as_bytes().to_vec();
            b.push(0);
            b
        };
        let (make, model, date) = (ascii(make), ascii(model), ascii(date));
        let entry = |tag: u16, typ: u16, count: u32, value: u32| {
            let mut e = Vec::new();
            e.extend(tag.to_le_bytes());
            e.extend(typ.to_le_bytes());
            e.extend(count.to_le_bytes());
            e.extend(value.to_le_bytes());
            e
        };
        // Layout: header (8) · IFD0 (2 + 3×12 + 4) · make · model · Exif IFD · date.
        let make_at = 8 + 2 + 3 * 12 + 4;
        let model_at = make_at + make.len();
        let exif_at = model_at + model.len();
        let date_at = exif_at + 2 + 12 + 4;
        let mut tiff = b"II*\0".to_vec();
        tiff.extend(8u32.to_le_bytes());
        tiff.extend(3u16.to_le_bytes());
        tiff.extend(entry(0x010F, 2, make.len() as u32, make_at as u32));
        tiff.extend(entry(0x0110, 2, model.len() as u32, model_at as u32));
        tiff.extend(entry(0x8769, 4, 1, exif_at as u32));
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(&make);
        tiff.extend(&model);
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(entry(0x9003, 2, date.len() as u32, date_at as u32));
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(&date);

        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend(((2 + 6 + tiff.len()) as u16).to_be_bytes());
        jpeg.extend(b"Exif\0\0");
        jpeg.extend(tiff);
        jpeg.extend([0xFF, 0xD9]);
        jpeg
    }

    #[test]
    fn reads_photo_exif_from_the_file_head() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("IMG_4821.JPG");
        let mut bytes = jpeg_with_exif("2023:07:14 18:22:05", "Apple", "iPhone 14 Pro");
        bytes.resize(3 * HEAD as usize, 0x55); // only the head should be read
        std::fs::write(&path, bytes).unwrap();

        let meta = read_capture(&path, MediaKind::Image, None).unwrap();
        assert_eq!(meta.taken_at.as_deref(), Some("2023-07-14 18:22:05"));
        assert_eq!(meta.camera.as_deref(), Some("Apple iPhone 14 Pro"));
    }

    #[test]
    fn placeholder_dates_are_ignored() {
        for bogus in ["1970-01-01T00:00:00.000000Z", "1904-01-01T00:00:00.000000Z"] {
            let meta = quicktime_capture(&tags(&[("creation_time", bogus)]));
            assert_eq!(meta.taken_at, None, "{bogus}");
        }
        assert!(!plausible("2999-01-01 00:00:00"));
        assert!(plausible("2023-07-14 18:22:05"));
    }
}
