//! Portable core of Dupper: filesystem scanning, content hashing and the hash cache.
//!
//! This crate must stay free of desktop-only dependencies (Tauri, Win32, CUDA) so the
//! future Android app can reuse it unchanged.

use std::path::PathBuf;

pub mod cache;
pub mod hash;
pub mod media;
pub mod progress;
pub mod quarantine;
pub mod scan;
pub mod storage;

pub use cache::{CachedHashes, HashCache};
pub use media::{CaptureMeta, ImageMeta, MediaKind, VideoFingerprint, VideoMeta};
pub use progress::{ProgressEvent, Stage};
pub use quarantine::{Journal, Move, OpKind, OpOutcome, OpState, Operation};
pub use scan::{FileEntry, ScanError, ScanOptions, ScanOutput, scan};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Whether `path` is `root` or inside it, comparing text with either separator and
/// ignoring case. Works for Windows paths on any platform (the NAS server keeps the
/// desktop's `Z:\…` paths), where `Path::starts_with` wouldn't.
pub fn path_under(path: &std::path::Path, root: &std::path::Path) -> bool {
    let norm = |p: &std::path::Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    let (path, root) = (norm(path), norm(root));
    let root = root.trim_end_matches('/');
    path == root || path.strip_prefix(root).is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn path_under_compares_text() {
        assert!(super::path_under(Path::new(r"Z:\zen\a\b.jpg"), Path::new(r"Z:\zen")));
        assert!(super::path_under(Path::new(r"z:\ZEN\b.jpg"), Path::new(r"Z:\zen\")));
        assert!(!super::path_under(Path::new(r"Z:\zenless\b.jpg"), Path::new(r"Z:\zen")));
        assert!(super::path_under(Path::new("/media/zen/b.jpg"), Path::new("/media")));
    }
}
