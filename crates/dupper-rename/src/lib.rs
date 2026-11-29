//! Renaming and organizing: name templates filled from each file's capture date and
//! camera, with pairs (Live Photos, RAW + JPEG, sidecars) kept together and
//! conflicts resolved without ever overwriting.
//!
//! Portable: no desktop-only dependencies, so the Android app can reuse it.

pub mod date;
pub mod plan;
pub mod template;

pub use date::{DateSource, Dated, capture_date, date_from_name};
pub use plan::{Conflict, DirIndex, Plan, PlannedFile, RenameOptions, Stats, Status, Unit, plan};
pub use template::Template;
