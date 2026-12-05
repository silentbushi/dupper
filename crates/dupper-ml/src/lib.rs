//! Face recognition for the desktop: InsightFace models (SCRFD detector + ArcFace
//! embeddings) through ONNX Runtime, on the GPU with DirectML when available.
//!
//! Results go to the portable [`dupper_faces::FaceStore`]; nothing here is needed to
//! read them back.

pub mod align;
pub mod anime;
pub mod detect;
pub mod engine;
pub mod models;
pub mod pipeline;
mod runtime;
pub mod search;
pub mod search_index;
pub mod video;

pub use engine::{FaceEngine, Provider};
pub use models::{ModelFiles, SearchModelFiles};
pub use pipeline::{FACES_VERSION, FaceAnalysis, analyze_faces};
pub use search::{ImageEncoder, TextEncoder};
pub use search_index::{SEARCH_VERSION, SearchAnalysis, index_for_search};
pub use video::{VIDEO_FACES_VERSION, VideoFaceAnalysis, analyze_video_faces};
