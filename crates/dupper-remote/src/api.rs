//! Requests and responses of the library server, as JSON.
//!
//! Paths are always as the desktop sees them (`Z:\zen\…`); the server maps them
//! to its own disk when it needs to open a file.

use std::path::PathBuf;

use dupper_core::FileEntry;
use dupper_dedup::DupGroup;
use dupper_faces::{FileFaces, GroupKey, LibraryStats, MediaFilter};
use dupper_search::FileItems;
use dupper_search::SearchStats;
use serde::{Deserialize, Serialize};

/// Bumped when the API changes incompatibly.
pub const API_VERSION: u32 = 1;

/// Unauthenticated: who the server is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub server: String,
    pub version: String,
    pub api: u32,
    /// The server's certificate, to pin.
    pub cert_pem: String,
    /// SHA-256 of the certificate (hex), as shown in the server's log and QR codes.
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairRequest {
    /// The server's pairing code, or a one-time code from a paired device.
    pub code: String,
    /// Shown in the list of paired devices.
    pub device: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairResponse {
    pub token: String,
}

/// A one-time code for pairing another device (e.g. a phone, through a QR code).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingCode {
    pub code: String,
    /// Unix seconds.
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Unix seconds.
    pub paired_at: i64,
    /// Unix seconds; 0 if never.
    pub last_seen: i64,
}

/// State of the text encoder on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSearch {
    /// Downloading or loading the model.
    Loading,
    Ready,
    /// The model can't run on this server.
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub faces: LibraryStats,
    pub search: SearchStats,
    pub text_search: TextSearch,
    /// What the server is busy with in the background (e.g. regrouping faces).
    pub task: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeopleQuery {
    pub include_hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FacesQuery {
    pub key: GroupKey,
    #[serde(default)]
    pub media: MediaFilter,
    pub skip: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextQuery {
    pub query: String,
    #[serde(default)]
    pub media: dupper_search::Media,
    pub skip: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimilarQuery {
    pub item: i64,
    #[serde(default)]
    pub media: dupper_search::Media,
    pub skip: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NameGroup {
    pub key: GroupKey,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeGroup {
    pub from: GroupKey,
    pub into: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveFaces {
    pub faces: Vec<i64>,
    pub person: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaceIds {
    pub faces: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HidePerson {
    pub person: i64,
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonId {
    pub person: i64,
}

/// Which of the server's databases an upload replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Database {
    Faces,
    Search,
}

impl Database {
    pub fn name(self) -> &'static str {
        match self {
            Database::Faces => "faces",
            Database::Search => "search",
        }
    }
}

/// Which of a set of files need analysing again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaleQuery {
    pub version: i64,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FacesUpload {
    pub version: i64,
    pub items: Vec<FileFaces>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchUpload {
    pub version: i64,
    pub items: Vec<FileItems>,
}

/// An analysis of `root` finished: forget what's no longer there and, for faces,
/// regroup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finish {
    pub root: PathBuf,
    /// Every file found under `root`.
    pub present: Vec<PathBuf>,
    pub faces: bool,
    pub search: bool,
}

/// The duplicate groups of the desktop's last scan, kept on the server for the phone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanSession {
    pub root: PathBuf,
    pub groups: Vec<DupGroup>,
    /// Unix seconds.
    pub finished_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuarantineRequest {
    pub paths: Vec<PathBuf>,
}

/// Files the desktop renamed: `(from, to)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenamedPaths {
    pub moved: Vec<(PathBuf, PathBuf)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationId {
    pub id: i64,
}

/// Query string of a file request: the photo or video at `path`, or (`ms`) the
/// frame of a video shown at that time.
pub fn file_query(path: &str, ms: Option<u64>) -> String {
    let mut q = format!("path={}", encode(path));
    if let Some(ms) = ms {
        q.push_str(&format!("&ms={ms}"));
    }
    q
}

/// Percent-encodes everything but unreserved characters.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_queries_are_encoded() {
        assert_eq!(
            file_query(r"Z:\zen\fotos de año\a b.jpg", Some(1500)),
            "path=Z%3A%5Czen%5Cfotos%20de%20a%C3%B1o%5Ca%20b.jpg&ms=1500"
        );
    }
}
