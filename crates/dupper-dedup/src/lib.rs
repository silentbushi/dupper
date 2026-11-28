//! Duplicate detection: exact duplicates (size → partial hash → BLAKE3) and
//! perceptually similar videos and images.

pub mod exact;
pub mod select;
pub mod similar;

pub use dupper_core::{ProgressEvent, Stage};
pub use exact::{DupGroup, ExactResult, ExactStats, MatchKind, find_exact};
pub use select::{Rule, auto_select, choose_keeper, files_to_delete, keepers};
pub use similar::{image_distance, merge_similar_images, merge_similar_videos, videos_match};
