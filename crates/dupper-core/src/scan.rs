use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::{Error, ImageMeta, MediaKind, Result, VideoMeta};

/// Quarantine folder Dupper moves deleted files into; never scanned.
pub const QUARANTINE_DIR: &str = ".dupper-trash";

/// Directories NAS systems fill with thumbnails or deleted files. Scanning them would
/// report every photo's thumbnail as a "duplicate".
const SKIPPED_DIRS: &[&str] = &[
    QUARANTINE_DIR,
    "@eaDir",    // Synology thumbnails / metadata
    "#recycle",  // Synology recycle bin
    "#snapshot", // Synology snapshots
    ".@__thumb", // QNAP thumbnails
    "@Recycle",  // QNAP recycle bin
    "$RECYCLE.BIN",
    "System Volume Information",
];

#[derive(Debug, Clone, Copy)]
pub struct ScanOptions {
    pub images: bool,
    pub videos: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            images: true,
            videos: true,
        }
    }
}

impl ScanOptions {
    fn includes(&self, kind: MediaKind) -> bool {
        match kind {
            MediaKind::Image => self.images,
            MediaKind::Video => self.videos,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch (0 if unavailable).
    pub mtime: i64,
    pub kind: MediaKind,
    /// Filled in by video analysis; `None` right after scanning.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoMeta>,
    /// Filled in by image analysis; `None` right after scanning.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageMeta>,
}

impl FileEntry {
    /// Pixel count from whichever metadata is known (0 if none).
    pub fn pixels(&self) -> u64 {
        self.video
            .as_ref()
            .map(VideoMeta::pixels)
            .or_else(|| self.image.as_ref().map(ImageMeta::pixels))
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanError {
    pub path: Option<PathBuf>,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct ScanOutput {
    pub files: Vec<FileEntry>,
    pub errors: Vec<ScanError>,
}

/// Walks `root` recursively collecting media files. Unreadable entries are recorded in
/// `errors` instead of aborting, so one bad folder on the NAS doesn't kill the scan.
/// `on_file` is called for every collected file (for progress reporting).
/// Setting `cancel` stops the walk with [`Error::Cancelled`].
pub fn scan(
    root: &Path,
    opts: &ScanOptions,
    cancel: &AtomicBool,
    mut on_file: impl FnMut(&FileEntry),
) -> Result<ScanOutput> {
    let mut out = ScanOutput::default();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !(e.file_type().is_dir() && is_skipped_dir(e.file_name())));

    for item in walker {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let entry = match item {
            Ok(entry) => entry,
            Err(err) => {
                out.errors.push(ScanError {
                    path: err.path().map(Path::to_path_buf),
                    message: err.to_string(),
                });
                continue;
            }
        };
        if !entry.file_type().is_file() || is_apple_double(entry.file_name()) {
            continue;
        }
        let Some(kind) = MediaKind::from_path(entry.path()) else {
            continue;
        };
        if !opts.includes(kind) {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(err) => {
                out.errors.push(ScanError {
                    path: Some(entry.path().to_path_buf()),
                    message: err.to_string(),
                });
                continue;
            }
        };
        if meta.len() == 0 {
            continue;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i64);
        let file = FileEntry {
            path: entry.into_path(),
            size: meta.len(),
            mtime,
            kind,
            video: None,
            image: None,
        };
        on_file(&file);
        out.files.push(file);
    }
    Ok(out)
}

fn is_skipped_dir(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|n| SKIPPED_DIRS.iter().any(|s| s.eq_ignore_ascii_case(n)))
}

/// macOS writes `._name` resource-fork files on network shares; they carry the media
/// extension but aren't media.
fn is_apple_double(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|n| n.starts_with("._"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn collects_media_and_skips_nas_junk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("2023/07")).unwrap();
        fs::create_dir_all(root.join("@eaDir/IMG_1.jpg")).unwrap();
        fs::create_dir_all(root.join(QUARANTINE_DIR)).unwrap();
        fs::write(root.join("2023/07/IMG_1.jpg"), b"photo").unwrap();
        fs::write(root.join("2023/07/IMG_1.MOV"), b"video").unwrap();
        fs::write(root.join("2023/07/._IMG_1.jpg"), b"fork").unwrap();
        fs::write(root.join("2023/07/notes.txt"), b"text").unwrap();
        fs::write(root.join("2023/07/empty.jpg"), b"").unwrap();
        fs::write(
            root.join("@eaDir/IMG_1.jpg/SYNOPHOTO_THUMB_XL.jpg"),
            b"thumb",
        )
        .unwrap();
        fs::write(root.join(QUARANTINE_DIR).join("old.jpg"), b"deleted").unwrap();

        let mut seen = 0;
        let out = scan(
            root,
            &ScanOptions::default(),
            &AtomicBool::new(false),
            |_| seen += 1,
        )
        .unwrap();

        let mut names: Vec<_> = out
            .files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["IMG_1.MOV", "IMG_1.jpg"]);
        assert_eq!(seen, 2);
        assert!(out.errors.is_empty());
    }

    #[test]
    fn respects_kind_filter() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.jpg"), b"photo").unwrap();
        fs::write(dir.path().join("b.mp4"), b"video").unwrap();

        let out = scan(
            dir.path(),
            &ScanOptions {
                images: false,
                videos: true,
            },
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(out.files.len(), 1);
        assert_eq!(out.files[0].kind, MediaKind::Video);
    }

    #[test]
    fn stops_when_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.jpg"), b"photo").unwrap();

        let r = scan(
            dir.path(),
            &ScanOptions::default(),
            &AtomicBool::new(true),
            |_| {},
        );
        assert!(matches!(r, Err(Error::Cancelled)));
    }
}
