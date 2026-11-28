//! Media analysis. Video decoding goes through the FFmpeg command-line tools on the
//! desktop; the perceptual hash itself is pure Rust so other platforms can reuse it
//! with their own frame source.

pub mod ffmpeg;
pub mod phash;
pub mod video;

pub use ffmpeg::Ffmpeg;
pub use video::{FINGERPRINT_VERSION, VideoAnalysis, analyze_videos};
