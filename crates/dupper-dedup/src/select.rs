//! Which file to keep in each duplicate group, and validation of what gets deleted.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use dupper_core::FileEntry;
use serde::{Deserialize, Serialize};

use crate::{DupGroup, MatchKind};

/// A keep-preference. Rules are applied in order; the first one that tells two files
/// apart decides. Final tie-break: path order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "rule", rename_all = "snake_case")]
pub enum Rule {
    /// Prefer the most pixels (files with known metadata; neutral otherwise).
    HighestResolution,
    /// Prefer the highest bitrate (videos with known metadata; neutral otherwise).
    HighestBitrate,
    /// Prefer photos that kept their camera EXIF (capture time, camera): messaging apps
    /// and editors often strip it.
    HasExif,
    /// Prefer files under any of these folders.
    PreferredFolders { folders: Vec<PathBuf> },
    /// Prefer human names (`shakira.mp4`) over hash/ID/timestamp names, copy suffixes
    /// (`-2`, ` (1)`) and downloader prefixes (`Snaptik.app_…`). Shorter name on ties.
    DescriptiveName,
    /// Prefer the oldest modification time: usually the original.
    Oldest,
    /// Prefer the shortest full path.
    ShortestPath,
}

impl Rule {
    /// Lower is better.
    fn key(&self, f: &FileEntry) -> i64 {
        match self {
            Rule::HighestResolution => -(f.pixels() as i64),
            Rule::HighestBitrate => -(f.video.as_ref().map_or(0, |v| v.bitrate) as i64),
            Rule::HasExif => i64::from(!f.image.as_ref().is_some_and(|m| m.has_exif())),
            Rule::PreferredFolders { folders } => {
                i64::from(!folders.iter().any(|d| is_under(&f.path, d)))
            }
            Rule::DescriptiveName => {
                let name_len = f.path.file_name().map_or(0, |n| n.len()).min(999);
                i64::from(name_penalty(&f.path)) * 1000 + name_len as i64
            }
            Rule::Oldest => f.mtime,
            Rule::ShortestPath => f.path.as_os_str().len() as i64,
        }
    }
}

/// Index in `files` of the file to keep.
pub fn choose_keeper(files: &[FileEntry], rules: &[Rule]) -> usize {
    (0..files.len())
        .min_by(|&a, &b| {
            rules
                .iter()
                .map(|r| r.key(&files[a]).cmp(&r.key(&files[b])))
                .find(|o| o.is_ne())
                .unwrap_or_else(|| files[a].path.cmp(&files[b].path))
        })
        .unwrap_or(0)
}

/// The file each group should keep according to `rules`.
pub fn keepers(groups: &[DupGroup], rules: &[Rule]) -> Vec<PathBuf> {
    groups
        .iter()
        .map(|g| g.files[choose_keeper(&g.files, rules)].path.clone())
        .collect()
}

/// Every file except the keeper, in exact groups only: similar groups always need a
/// person to look at them before anything is deleted.
pub fn auto_select(groups: &[DupGroup], rules: &[Rule]) -> Vec<PathBuf> {
    groups
        .iter()
        .filter(|g| g.match_kind == MatchKind::Exact)
        .flat_map(|g| {
            let keep = choose_keeper(&g.files, rules);
            g.files
                .iter()
                .enumerate()
                .filter(move |(i, _)| *i != keep)
                .map(|(_, f)| f.path.clone())
        })
        .collect()
}

/// Resolves `selected` paths to their entries, refusing any selection that would
/// delete every copy in a group or names a file that isn't a known duplicate.
pub fn files_to_delete(
    groups: &[DupGroup],
    selected: &[PathBuf],
) -> Result<Vec<FileEntry>, String> {
    let wanted: HashSet<&Path> = selected.iter().map(PathBuf::as_path).collect();
    let mut found = 0;
    let mut out = Vec::new();
    for g in groups {
        let chosen: Vec<&FileEntry> = g
            .files
            .iter()
            .filter(|f| wanted.contains(f.path.as_path()))
            .collect();
        if chosen.len() == g.files.len() {
            return Err(format!(
                "se eliminarían todas las copias de {}; conserva al menos una",
                g.files[0].path.display()
            ));
        }
        found += chosen.len();
        out.extend(chosen.into_iter().cloned());
    }
    if found != wanted.len() {
        return Err("la selección incluye archivos que no son duplicados conocidos".into());
    }
    Ok(out)
}

const DOWNLOADER_PREFIXES: &[&str] = &[
    "snaptik",
    "ssstik",
    "snapinsta",
    "savefrom",
    "y2mate",
    "video-www_",
    "getfvid",
];

/// How "machine-made" a file name looks. 0 = a name a person chose.
pub fn name_penalty(path: &Path) -> u32 {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let (base, copies) = strip_copy_suffixes(stem);
    let mut penalty = 4 * copies;
    let lower = base.to_lowercase();
    if DOWNLOADER_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        penalty += 3;
    }
    penalty
        + 3 * base
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| looks_generated(t))
            .count() as u32
}

/// Strips trailing copy markers (`-2`, ` (1)`, `_copy`, ` - copia`…), returning the
/// base name and how many were removed.
fn strip_copy_suffixes(stem: &str) -> (&str, u32) {
    const WORDS: &[&str] = &[" - copia", " - copy", "_copy", " copy", "_copia", " copia"];
    let mut s = stem;
    let mut n = 0;
    loop {
        let lower = s.to_lowercase();
        if let Some(w) = WORDS.iter().find(|w| lower.ends_with(*w)) {
            s = &s[..s.len() - w.len()];
        } else if let Some(rest) = strip_paren_number(s) {
            s = rest;
        } else if let Some(rest) = strip_dash_number(s) {
            s = rest;
        } else {
            return (s, n);
        }
        n += 1;
    }
}

/// `name (3)` → `name`.
fn strip_paren_number(s: &str) -> Option<&str> {
    let inner = s.strip_suffix(')')?;
    let open = inner.rfind('(')?;
    let digits = &inner[open + 1..];
    (!digits.is_empty() && digits.len() <= 3 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s[..open].trim_end())
}

/// `name-2` → `name`. Two digits only after a non-digit, so dates and times like
/// `2026-02-20-12-48-17` aren't mistaken for copies.
fn strip_dash_number(s: &str) -> Option<&str> {
    let dash = s.rfind('-')?;
    let (head, digits) = (&s[..dash], &s[dash + 1..]);
    if head.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let after_letter = head.chars().last().is_some_and(|c| !c.is_ascii_digit());
    match digits.len() {
        1 => Some(head),
        2 if after_letter => Some(head),
        _ => None,
    }
}

/// Timestamps, IDs, hashes and random tokens.
fn looks_generated(token: &str) -> bool {
    let len = token.chars().count();
    let digits = token.chars().filter(char::is_ascii_digit).count();
    let letters = token.chars().filter(|c| c.is_alphabetic()).count();
    if digits == len {
        return len >= 10;
    }
    if len >= 16 && token.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    if len >= 12 && digits > 0 && letters > 0 {
        return true;
    }
    // Random mixed case like "fenKHnHcRESGtGYy".
    let case_flips = token
        .chars()
        .zip(token.chars().skip(1))
        .filter(|(a, b)| a.is_lowercase() && b.is_uppercase())
        .count();
    len >= 12 && case_flips >= 4
}

fn is_under(path: &Path, folder: &Path) -> bool {
    let p = path.to_string_lossy().to_lowercase().replace('/', "\\");
    let d = folder.to_string_lossy().to_lowercase().replace('/', "\\");
    let d = d.trim_end_matches('\\');
    !d.is_empty() && p.len() > d.len() && p.starts_with(d) && p[d.len()..].starts_with('\\')
}

#[cfg(test)]
mod tests {
    use super::*;
    use dupper_core::MediaKind;

    fn f(path: &str, mtime: i64) -> FileEntry {
        FileEntry {
            path: PathBuf::from(path),
            size: 1,
            mtime,
            kind: MediaKind::Video,
            video: None,
            image: None,
        }
    }

    fn keeper(paths: &[&str]) -> String {
        let files: Vec<_> = paths.iter().map(|p| f(p, 0)).collect();
        let i = choose_keeper(&files, &[Rule::DescriptiveName]);
        files[i]
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    /// Pairs found in the first real NAS scan.
    #[test]
    fn descriptive_name_on_real_examples() {
        assert_eq!(
            keeper(&[r"Z:\v\VIDEO_1619501366747.mp4", r"Z:\v\shakira.mp4"]),
            "shakira.mp4"
        );
        assert_eq!(
            keeper(&[r"Z:\v\kY9t6K3FzIbHBvLg-2.mp4", r"Z:\v\kY9t6K3FzIbHBvLg.mp4"]),
            "kY9t6K3FzIbHBvLg.mp4"
        );
        assert_eq!(
            keeper(&[r"Z:\v\fenKHnHcRESGtGYy-2.mp4", r"Z:\v\fenKHnHcRESGtGYy.mp4"]),
            "fenKHnHcRESGtGYy.mp4"
        );
        assert_eq!(
            keeper(&[
                r"Z:\v\Snaptik.app_7144435963463306501.mp4",
                r"Z:\v\6e298a4a79a355a0182133004f93f45c.mp4"
            ]),
            "6e298a4a79a355a0182133004f93f45c.mp4"
        );
        assert_eq!(
            keeper(&[r"Z:\v\-3976823465477591711.MP4", r"Z:\v\VID_250708_018.mp4"]),
            "VID_250708_018.mp4"
        );
        assert_eq!(
            keeper(&[r"Z:\a\IMG_4821 (1).HEIC", r"Z:\b\IMG_4821.HEIC"]),
            "IMG_4821.HEIC"
        );
    }

    #[test]
    fn timestamps_are_not_copy_suffixes() {
        assert_eq!(
            strip_copy_suffixes("grok_video_2026-02-20-12-48-17"),
            ("grok_video_2026-02-20-12-48-17", 0)
        );
        assert_eq!(strip_copy_suffixes("IMG_1234-2"), ("IMG_1234", 1));
        assert_eq!(strip_copy_suffixes("foto (2) - copia"), ("foto", 2));
    }

    #[test]
    fn human_names_have_no_penalty() {
        for name in [
            "shakira.mp4",
            "IMG_4821.HEIC",
            "Boda Ana y Luis.mov",
            "DSC_0192.NEF",
        ] {
            assert_eq!(name_penalty(Path::new(name)), 0, "{name}");
        }
    }

    #[test]
    fn rules_apply_in_order() {
        let files = vec![
            f(r"Z:\Respaldo\shakira.mp4", 200),
            f(r"Z:\Originales\VIDEO_1619501366747.mp4", 100),
        ];
        let preferred = Rule::PreferredFolders {
            folders: vec![PathBuf::from(r"z:\originales\")],
        };
        assert_eq!(
            choose_keeper(&files, &[preferred.clone(), Rule::DescriptiveName]),
            1
        );
        assert_eq!(
            choose_keeper(&files, &[Rule::DescriptiveName, preferred]),
            0
        );
        assert_eq!(choose_keeper(&files, &[Rule::Oldest]), 1);
    }

    #[test]
    fn preferred_folder_matches_whole_components() {
        assert!(is_under(
            Path::new(r"Z:\Fotos\a.jpg"),
            Path::new(r"z:\fotos")
        ));
        assert!(!is_under(
            Path::new(r"Z:\Fotos2\a.jpg"),
            Path::new(r"Z:\Fotos")
        ));
    }

    fn group(paths: &[&str]) -> DupGroup {
        DupGroup::new(
            String::new(),
            MatchKind::Exact,
            paths.iter().map(|p| f(p, 0)).collect(),
        )
    }

    fn with_video(path: &str, width: u32, height: u32, bitrate: u64) -> FileEntry {
        FileEntry {
            video: Some(dupper_core::VideoMeta {
                width,
                height,
                bitrate,
                ..Default::default()
            }),
            ..f(path, 0)
        }
    }

    #[test]
    fn resolution_then_bitrate() {
        let files = vec![
            with_video("720p.mp4", 720, 1280, 9_000_000),
            with_video("1080p-low.mp4", 1080, 1920, 2_000_000),
            with_video("1080p-high.mp4", 1080, 1920, 5_000_000),
        ];
        let rules = [Rule::HighestResolution, Rule::HighestBitrate];
        assert_eq!(choose_keeper(&files, &rules), 2);
        assert_eq!(choose_keeper(&files, &[Rule::HighestBitrate]), 0);
    }

    #[test]
    fn similar_groups_are_never_auto_selected() {
        let mut similar = group(&["a.mp4", "b.mp4"]);
        similar.match_kind = MatchKind::Similar;
        let groups = vec![similar, group(&["x.jpg", "y.jpg"])];

        let picked = auto_select(&groups, &[Rule::DescriptiveName]);
        assert_eq!(picked, vec![PathBuf::from("y.jpg")]);
        assert_eq!(keepers(&groups, &[Rule::DescriptiveName]).len(), 2);
    }

    #[test]
    fn auto_select_keeps_one_per_group() {
        let groups = vec![
            group(&["a-2.mp4", "a.mp4", "a (1).mp4"]),
            group(&["x.jpg", "y.jpg"]),
        ];
        let picked = auto_select(&groups, &[Rule::DescriptiveName]);
        assert_eq!(picked.len(), 3);
        assert!(!picked.contains(&PathBuf::from("a.mp4")));
        assert!(files_to_delete(&groups, &picked).is_ok());
    }

    #[test]
    fn refuses_deleting_every_copy() {
        let groups = vec![group(&["a.mp4", "b.mp4"])];
        let all = vec![PathBuf::from("a.mp4"), PathBuf::from("b.mp4")];
        assert!(files_to_delete(&groups, &all).is_err());
    }

    #[test]
    fn refuses_unknown_files() {
        let groups = vec![group(&["a.mp4", "b.mp4"])];
        assert!(files_to_delete(&groups, &[PathBuf::from("c.mp4")]).is_err());
    }
}
