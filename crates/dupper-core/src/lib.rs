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
