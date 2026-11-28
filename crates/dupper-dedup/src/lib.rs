//! Duplicate detection. Currently exact duplicates (size → partial hash → BLAKE3);
//! perceptual near-duplicates come in a later phase.

pub mod exact;
pub mod select;

pub use exact::{DupGroup, ExactResult, ExactStats, ProgressEvent, Stage, find_exact};
pub use select::{Rule, auto_select, choose_keeper, files_to_delete};
