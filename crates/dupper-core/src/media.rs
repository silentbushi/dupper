use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Image,
    Video,
}

const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "jpe", "png", "webp", "gif", "bmp", "tif", "tiff", "heic", "heif", "avif",
    // RAW
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "rw2", "rwl", "raf", "orf",
    "pef", "srw", "x3f", "3fr", "iiq",
];

const VIDEO_EXTS: &[&str] = &[
    "mov", "mp4", "m4v", "avi", "mkv", "webm", "3gp", "3g2", "mts", "m2ts", "wmv", "mpg", "mpeg",
];

impl MediaKind {
    /// Classifies a file by extension (case-insensitive). `None` for non-media files.
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if IMAGE_EXTS.contains(&ext.as_str()) {
            Some(Self::Image)
        } else if VIDEO_EXTS.contains(&ext.as_str()) {
            Some(Self::Video)
        } else {
            None
        }
    }
}

/// Technical metadata of a video's main stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoMeta {
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    /// Bits per second (stream bitrate, or the container's when unknown).
    pub bitrate: u64,
    pub codec: String,
}

impl VideoMeta {
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// Metadata of a still image. Dimensions are as displayed (EXIF orientation applied).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageMeta {
    pub width: u32,
    pub height: u32,
    /// EXIF capture time as written by the camera, `YYYY-MM-DD HH:MM:SS` (no time zone).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken_at: Option<String>,
    /// EXIF make and model, e.g. `Apple iPhone 15 Pro`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<String>,
}

impl ImageMeta {
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    pub fn has_exif(&self) -> bool {
        self.taken_at.is_some() || self.camera.is_some()
    }
}

/// When and with what a photo or video was shot, as recorded in its metadata (EXIF
/// for photos, QuickTime tags for videos).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureMeta {
    /// Local time of capture, `YYYY-MM-DD HH:MM:SS`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<String>,
}

/// Perceptual fingerprint of a video: one 64-bit pHash per sampled frame, `None` for
/// frames too flat (black, single colour) to compare meaningfully.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoFingerprint {
    pub frames: Vec<Option<u64>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_by_extension_case_insensitively() {
        assert_eq!(
            MediaKind::from_path(Path::new("IMG_0001.HEIC")),
            Some(MediaKind::Image)
        );
        assert_eq!(
            MediaKind::from_path(Path::new("a/b/DSC_0192.NEF")),
            Some(MediaKind::Image)
        );
        assert_eq!(
            MediaKind::from_path(Path::new("IMG_0001.MOV")),
            Some(MediaKind::Video)
        );
        assert_eq!(MediaKind::from_path(Path::new("notes.txt")), None);
        assert_eq!(MediaKind::from_path(Path::new("no_extension")), None);
    }
}
