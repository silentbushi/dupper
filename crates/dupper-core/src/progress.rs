use serde::Serialize;

/// Pipeline stages after listing, shared by every analysis that reports progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    PartialHash,
    FullHash,
    VideoFingerprint,
    ImageFingerprint,
    /// Capture date and camera, for renaming.
    Metadata,
    /// Face detection and embeddings.
    Faces,
    /// Faces of people in videos.
    VideoFaces,
    /// Image vectors for search by content.
    Search,
}

#[derive(Debug, Clone, Copy)]
pub enum ProgressEvent {
    StageStarted { stage: Stage, files: usize },
    FileDone { stage: Stage, bytes: u64 },
}
