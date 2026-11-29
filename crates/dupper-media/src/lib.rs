//! Media analysis. Video and HEIC decoding go through the FFmpeg command-line tools
//! on the desktop; image decoding and the perceptual hash are pure Rust so other
//! platforms can reuse them.

pub mod capture;
pub mod ffmpeg;
pub mod image;
pub mod phash;
pub mod thumbs;
pub mod video;

pub use capture::{CAPTURE_VERSION, CaptureAnalysis, analyze_captures};
pub use ffmpeg::Ffmpeg;
pub use image::{IMAGE_FINGERPRINT_VERSION, ImageAnalysis, analyze_images};
pub use video::{FINGERPRINT_VERSION, VideoAnalysis, analyze_videos};
