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
pub mod video;

pub use engine::{FaceEngine, Provider};
pub use models::ModelFiles;
pub use pipeline::{FACES_VERSION, FaceAnalysis, analyze_faces};
pub use video::{VIDEO_FACES_VERSION, VideoFaceAnalysis, analyze_video_faces};
