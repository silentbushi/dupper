//! The face library: faces found in photos (box, landmarks, embedding, thumbnail),
//! the people they belong to and the clustering that proposes new people.
//!
//! Portable on purpose: detection and embeddings need a GPU and live in `dupper-ml`,
//! but the results stored here can be read (and people named) on any platform.

pub mod cluster;
pub mod sink;
pub mod store;

pub use cluster::{ClusterParams, cluster};
pub use sink::{FaceSink, FileFaces};
pub use store::{
    ClusterStats, FaceKind, FacePage, FaceRef, FaceStore, GroupKey, LibraryStats, MediaFilter, NewFace,
    PersonGroup,
};

/// Length of a face embedding (ArcFace).
pub const EMBEDDING_DIM: usize = 512;
/// Length of an anime character embedding (CCIP).
pub const ANIME_EMBEDDING_DIM: usize = 768;

/// Cosine similarity of two L2-normalised embeddings.
pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    // Eight independent sums let the compiler vectorise the loop.
    let mut acc = [0f32; 8];
    let (ca, ra) = a.as_chunks::<8>();
    let (cb, rb) = b.as_chunks::<8>();
    let tail: f32 = ra.iter().zip(rb).map(|(x, y)| x * y).sum();
    for (x, y) in ca.iter().zip(cb) {
        for k in 0..8 {
            acc[k] += x[k] * y[k];
        }
    }
    acc.iter().sum::<f32>() + tail
}
