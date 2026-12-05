//! Still images: decoding (common formats natively, HEIC/AVIF through FFmpeg, RAW
//! through the JPEG preview cameras embed in them), EXIF and perceptual hash.

use std::ffi::OsString;
use std::io::{self, Cursor};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use dupper_core::{
    Error, FileEntry, HashCache, ImageMeta, MediaKind, ProgressEvent, ScanError, Stage,
};
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageFormat};
use rayon::prelude::*;

use crate::Ffmpeg;
use crate::phash::{SIDE, phash};

/// Bump when decoding or hashing changes so cached fingerprints get recomputed.
pub const IMAGE_FINGERPRINT_VERSION: i64 = 1;
/// Decoded images are reduced to fit this box: plenty for the 32×32 hash and for UI
/// thumbnails, and it keeps memory flat for 50-megapixel files.
pub const WORKING_SIZE: u32 = 512;

const FFMPEG_TIMEOUT: Duration = Duration::from_secs(30);
const FFMPEG_EXTS: &[&str] = &["heic", "heif", "avif"];
const RAW_EXTS: &[&str] = &[
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "rw2", "rwl", "raf", "orf",
    "pef", "srw", "x3f", "3fr", "iiq",
];

/// An image reduced to fit [`WORKING_SIZE`], with its original metadata.
pub struct Decoded {
    pub image: DynamicImage,
    pub meta: ImageMeta,
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Decodes `path`, applies its EXIF orientation and shrinks it to [`WORKING_SIZE`].
/// HEIC/AVIF need `ff`.
pub fn decode(path: &Path, ff: Option<&Ffmpeg>) -> io::Result<Decoded> {
    // Small images are enlarged to the working size, as cached fingerprints expect.
    decode_impl(path, ff, WORKING_SIZE, true)
}

/// Like [`decode`], shrinking to fit a `max`×`max` box instead (never enlarging).
pub fn decode_fit(path: &Path, ff: Option<&Ffmpeg>, max: u32) -> io::Result<Decoded> {
    decode_impl(path, ff, max, false)
}

fn decode_impl(path: &Path, ff: Option<&Ffmpeg>, max: u32, enlarge: bool) -> io::Result<Decoded> {
    let ext = extension(path);
    // One sequential read: the fastest way to get a file over SMB.
    let bytes = std::fs::read(path)?;
    let exif = read_exif(&bytes);

    let (image, width, height) = if FFMPEG_EXTS.contains(&ext.as_str()) {
        let ff = ff.ok_or_else(|| io::Error::other("se necesita FFmpeg para HEIC/AVIF"))?;
        decode_with_ffmpeg(ff, path, max)?
    } else {
        let full = if RAW_EXTS.contains(&ext.as_str()) {
            let preview = largest_embedded_jpeg(&bytes)
                .ok_or_else(|| io::Error::other("el RAW no trae vista previa JPEG"))?;
            image::load_from_memory_with_format(preview, ImageFormat::Jpeg)
        } else {
            image::load_from_memory(&bytes)
        }
        .map_err(io::Error::other)?;
        let mut full = full;
        if let Some(o) = exif.orientation.and_then(Orientation::from_exif) {
            full.apply_orientation(o);
        }
        let (w, h) = (full.width(), full.height());
        let fitted = if enlarge || w > max || h > max {
            full.thumbnail(max, max)
        } else {
            full
        };
        (fitted, w, h)
    };

    Ok(Decoded {
        image,
        meta: ImageMeta {
            width,
            height,
            taken_at: exif.taken_at,
            camera: exif.camera,
        },
    })
}

/// FFmpeg applies the stored rotation itself; returns the image shrunk to the
/// working size plus the full displayed dimensions.
fn decode_with_ffmpeg(ff: &Ffmpeg, path: &Path, max: u32) -> io::Result<(DynamicImage, u32, u32)> {
    let mut probe: Vec<OsString> = [
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height",
        "-of",
        "csv=p=0",
    ]
    .map(OsString::from)
    .to_vec();
    probe.push(path.into());
    let dims = String::from_utf8_lossy(&ff.ffprobe(&probe, FFMPEG_TIMEOUT)?).into_owned();
    let mut it = dims
        .trim()
        .split(',')
        .map(|v| v.trim().parse::<u32>().unwrap_or(0));
    let (w, h) = (it.next().unwrap_or(0), it.next().unwrap_or(0));

    let mut args: Vec<OsString> = vec!["-v".into(), "error".into(), "-i".into()];
    args.push(path.into());
    let fit = format!(
        "scale=w='min({max},iw)':h='min({max},ih)':force_original_aspect_ratio=decrease"
    );
    args.extend(
        [
            "-frames:v",
            "1",
            "-vf",
            &fit,
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "-",
        ]
        .map(OsString::from),
    );
    let png = ff.ffmpeg(&args, FFMPEG_TIMEOUT)?;
    let image =
        image::load_from_memory_with_format(&png, ImageFormat::Png).map_err(io::Error::other)?;
    let (w, h) = if w > 0 && h > 0 {
        (w, h)
    } else {
        (image.width(), image.height())
    };
    Ok((image, w, h))
}

/// 64-bit pHash of a decoded image, `None` if it's flat.
pub fn fingerprint(image: &DynamicImage) -> Option<u64> {
    let side = SIDE as u32;
    let small = image
        .resize_exact(side, side, FilterType::Triangle)
        .to_luma8();
    phash(small.as_raw())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Exif {
    pub taken_at: Option<String>,
    pub camera: Option<String>,
    pub orientation: Option<u8>,
}

/// Capture time, camera and orientation from any container kamadak-exif understands
/// (JPEG, TIFF-based RAW, HEIF, PNG, WebP). Missing or broken EXIF yields defaults.
pub fn read_exif(bytes: &[u8]) -> Exif {
    read_exif_from(&mut Cursor::new(bytes))
}

/// Like [`read_exif`], seeking through `reader` instead of holding the whole file.
pub fn read_exif_from<R: io::BufRead + io::Seek>(reader: &mut R) -> Exif {
    let Ok(data) = exif::Reader::new().read_from_container(reader) else {
        return Exif::default();
    };
    let text = |tag| {
        data.get_field(tag, exif::In::PRIMARY)
            .map(|f| {
                f.display_value()
                    .to_string()
                    .trim_matches('"')
                    .trim()
                    .to_string()
            })
            .filter(|s| !s.is_empty())
    };
    // The raw value, not display_value(): that one already reformats dates.
    let raw = |tag| {
        data.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| match &f.value {
                exif::Value::Ascii(v) => v.first().map(|s| String::from_utf8_lossy(s).into_owned()),
                _ => None,
            })
    };
    let taken_at = raw(exif::Tag::DateTimeOriginal)
        .and_then(|d| exif_date(&d))
        .or_else(|| raw(exif::Tag::DateTime).and_then(|d| exif_date(&d)));
    let camera = match (text(exif::Tag::Make), text(exif::Tag::Model)) {
        // Models often repeat the make ("Canon" + "Canon EOS R5").
        (Some(make), Some(model)) if model.to_lowercase().starts_with(&make.to_lowercase()) => {
            Some(model)
        }
        (Some(make), Some(model)) => Some(format!("{make} {model}")),
        (make, model) => make.or(model),
    };
    let orientation = data
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .and_then(|v| u8::try_from(v).ok());
    Exif {
        taken_at,
        camera,
        orientation,
    }
}

/// `2024:05:01 10:00:00` → `2024-05-01 10:00:00`; `None` for blank or zeroed dates.
fn exif_date(raw: &str) -> Option<String> {
    let s = raw.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    let b = s.as_bytes();
    let shaped = b.len() >= 19
        && b[..19].iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b':' || *c == b'-',
            10 => *c == b' ' || *c == b'T',
            13 | 16 => *c == b':',
            _ => c.is_ascii_digit(),
        });
    if !shaped || s.starts_with("0000") {
        return None;
    }
    Some(format!(
        "{}-{}-{} {}",
        &s[..4],
        &s[5..7],
        &s[8..10],
        &s[11..19]
    ))
}

/// The largest complete JPEG stream inside `bytes`: RAW files embed a full-size (or
/// large) JPEG preview next to the sensor data.
pub fn largest_embedded_jpeg(bytes: &[u8]) -> Option<&[u8]> {
    let mut best: Option<&[u8]> = None;
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i] == 0xFF
            && bytes[i + 1] == 0xD8
            && bytes[i + 2] == 0xFF
            && let Some(len) = jpeg_length(&bytes[i..])
        {
            if best.is_none_or(|b| len > b.len()) {
                best = Some(&bytes[i..i + len]);
            }
            i += len;
            continue;
        }
        i += 1;
    }
    best
}

/// Length of the JPEG starting at `data[0]` (SOI), walking its segments to the EOI
/// marker. `None` if it isn't a well-formed JPEG.
fn jpeg_length(data: &[u8]) -> Option<usize> {
    let mut i = 2;
    loop {
        if data.get(i) != Some(&0xFF) {
            return None;
        }
        let marker = *data.get(i + 1)?;
        match marker {
            0xD9 => return Some(i + 2),
            // Fill bytes and standalone markers carry no length.
            0xFF => i += 1,
            0x01 | 0xD0..=0xD7 => i += 2,
            _ => {
                let len = usize::from(u16::from_be_bytes([*data.get(i + 2)?, *data.get(i + 3)?]));
                if len < 2 {
                    return None;
                }
                i += 2 + len;
                if marker == 0xDA {
                    // Entropy-coded data runs until the next marker that isn't a
                    // stuffed 0xFF00 or a restart marker.
                    loop {
                        if *data.get(i)? == 0xFF {
                            let next = *data.get(i + 1)?;
                            if next != 0x00 && !(0xD0..=0xD7).contains(&next) {
                                break;
                            }
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                }
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct ImageAnalysis {
    /// Parallel to the input files; `None` for videos, flat and failed images.
    pub hashes: Vec<Option<u64>>,
    pub errors: Vec<ScanError>,
    pub cache_hits: usize,
}

/// Decodes and fingerprints every image in `files`, storing the metadata in each
/// entry's `image` field. Results are cached per file; on cancellation the work done
/// so far is kept in the cache.
pub fn analyze_images(
    files: &mut [FileEntry],
    ff: Option<&Ffmpeg>,
    cache: Option<&mut HashCache>,
    pool: &rayon::ThreadPool,
    cancel: &AtomicBool,
    progress: &(dyn Fn(ProgressEvent) + Sync),
) -> dupper_core::Result<ImageAnalysis> {
    let images: Vec<usize> = (0..files.len())
        .filter(|&i| files[i].kind == MediaKind::Image)
        .collect();
    let cached: Vec<Option<(ImageMeta, Option<u64>)>> = match cache.as_deref() {
        Some(c) => images
            .iter()
            .map(|&i| c.get_image(&files[i], IMAGE_FINGERPRINT_VERSION))
            .collect::<dupper_core::Result<_>>()?,
        None => vec![None; images.len()],
    };
    let hits = AtomicUsize::new(0);

    progress(ProgressEvent::StageStarted {
        stage: Stage::ImageFingerprint,
        files: images.len(),
    });
    let shared: &[FileEntry] = files;
    let results: Vec<io::Result<(ImageMeta, Option<u64>, bool)>> = pool.install(|| {
        images
            .par_iter()
            .zip(cached)
            .map(|(&i, hit)| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let r = match hit {
                    Some((meta, hash)) => {
                        hits.fetch_add(1, Ordering::Relaxed);
                        Ok((meta, hash, false))
                    }
                    None => {
                        decode(&shared[i].path, ff).map(|d| (d.meta, fingerprint(&d.image), true))
                    }
                };
                progress(ProgressEvent::FileDone {
                    stage: Stage::ImageFingerprint,
                    bytes: shared[i].size,
                });
                r
            })
            .collect()
    });

    let mut analysis = ImageAnalysis {
        hashes: vec![None; files.len()],
        ..Default::default()
    };
    let mut fresh = Vec::new();
    for (&i, r) in images.iter().zip(results) {
        match r {
            Ok((meta, hash, is_new)) => {
                if is_new {
                    fresh.push((i, meta.clone(), hash));
                }
                files[i].image = Some(meta);
                analysis.hashes[i] = hash;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => analysis.errors.push(ScanError {
                path: Some(files[i].path.clone()),
                message: format!("no se pudo analizar la imagen: {e}"),
            }),
        }
    }
    if let Some(c) = cache {
        c.put_images(
            IMAGE_FINGERPRINT_VERSION,
            fresh.iter().map(|(i, m, h)| (&files[*i], m, *h)),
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
    use image::{ImageBuffer, Rgb};

    /// A picture with shapes and texture at several scales, like a photo (a smooth
    /// gradient has almost no low-frequency structure and hashes unstably).
    fn sample(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(ImageBuffer::from_fn(w, h, |x, y| {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let shapes = if ((u * 5.0) as u32 + (v * 3.0) as u32).is_multiple_of(2) {
                60.0
            } else {
                0.0
            };
            let disc = if (u - 0.3).powi(2) + (v - 0.6).powi(2) < 0.04 {
                70.0
            } else {
                0.0
            };
            let wave = 30.0 * (u * 17.0).sin() * (v * 11.0).cos();
            let l = (60.0 + shapes + disc + wave).clamp(0.0, 255.0) as u8;
            Rgb([l, l.saturating_add(20), 255 - l])
        }))
    }

    fn encode(img: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn resized_jpeg_hashes_like_original_png() {
        let dir = tempfile::tempdir().unwrap();
        let big = sample(1600, 1200);
        std::fs::write(dir.path().join("a.png"), encode(&big, ImageFormat::Png)).unwrap();
        let small = big.resize(400, 300, FilterType::Lanczos3);
        std::fs::write(dir.path().join("b.jpg"), encode(&small, ImageFormat::Jpeg)).unwrap();

        let a = decode(&dir.path().join("a.png"), None).unwrap();
        let b = decode(&dir.path().join("b.jpg"), None).unwrap();
        assert_eq!((a.meta.width, a.meta.height), (1600, 1200));
        assert_eq!((b.meta.width, b.meta.height), (400, 300));
        assert!(a.image.width() <= WORKING_SIZE && a.image.height() <= WORKING_SIZE);

        let d = (fingerprint(&a.image).unwrap() ^ fingerprint(&b.image).unwrap()).count_ones();
        assert!(d <= 4, "{d}");
    }

    #[test]
    fn finds_largest_jpeg_inside_raw_like_file() {
        let thumb = encode(&sample(160, 120), ImageFormat::Jpeg);
        let preview = encode(&sample(1200, 800), ImageFormat::Jpeg);
        let mut raw = b"II*\0 fake sensor header".to_vec();
        raw.extend_from_slice(&thumb);
        raw.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0x00, 0x13]); // truncated junk
        raw.extend_from_slice(&[7u8; 5000]);
        raw.extend_from_slice(&preview);
        raw.extend_from_slice(&[9u8; 3000]);

        let found = largest_embedded_jpeg(&raw).unwrap();
        assert_eq!(found, preview.as_slice());

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("IMG_0001.CR2"), &raw).unwrap();
        let d = decode(&dir.path().join("IMG_0001.CR2"), None).unwrap();
        assert_eq!((d.meta.width, d.meta.height), (1200, 800));
    }

    #[test]
    fn normalizes_exif_dates() {
        assert_eq!(
            exif_date("2024:05:01 10:00:00").as_deref(),
            Some("2024-05-01 10:00:00")
        );
        assert_eq!(
            exif_date(" 2024:05:01 10:00:00\0").as_deref(),
            Some("2024-05-01 10:00:00")
        );
        assert_eq!(
            exif_date("2024-05-01T10:00:00").as_deref(),
            Some("2024-05-01 10:00:00")
        );
        assert_eq!(exif_date("0000:00:00 00:00:00"), None);
        assert_eq!(exif_date("    :  :     :  :  "), None);
    }

    #[test]
    fn missing_exif_is_not_an_error() {
        assert_eq!(read_exif(b"not an image"), Exif::default());
        let png = encode(&sample(32, 32), ImageFormat::Png);
        assert_eq!(read_exif(&png), Exif::default());
    }
}
