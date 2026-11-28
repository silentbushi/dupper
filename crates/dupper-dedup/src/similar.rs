//! Videos that show the same content even though their bytes differ: platform
//! re-encodes, different resolutions or bitrates of the same clip.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use dupper_core::{FileEntry, MediaKind, VideoFingerprint};

use crate::exact::sort_groups;
use crate::{DupGroup, MatchKind};

// Calibrated on a real 1,918-video NAS library (mean per-frame distance, 64 bits):
// re-uploads score 0, re-encodes and resolution changes 0–8 (10.4 for a 27-minute
// clip), while distinct AI generations from one source image score 11.8–17, mostly
// in clips under 12 s. Unrelated videos score 24–38.
/// Max Hamming distance for a single frame to count as the same picture.
const FRAME_DISTANCE: u32 = 18;
/// Max average distance over the matching frames.
const MAX_MEAN_DISTANCE: f64 = 11.0;
/// Short clips (AI generations, bursts) often share a starting image; they must be
/// much closer to count as the same video.
const SHORT_CLIP_MS: u64 = 15_000;
const SHORT_CLIP_MAX_MEAN_DISTANCE: f64 = 6.0;
/// Frames both videos need with enough detail to compare; fewer means "can't tell".
const MIN_COMPARED_FRAMES: usize = 5;
/// Share of compared frames that must match.
const MIN_MATCH_RATIO: f64 = 0.75;
const DURATION_TOLERANCE_MS: u64 = 1000;
const DURATION_TOLERANCE_RATIO: f64 = 0.02;

fn duration_tolerance(duration_ms: u64) -> u64 {
    DURATION_TOLERANCE_MS.max((duration_ms as f64 * DURATION_TOLERANCE_RATIO) as u64)
}

/// Whether two videos (durations in ms) show the same content.
pub fn videos_match(da: u64, a: &VideoFingerprint, db: u64, b: &VideoFingerprint) -> bool {
    match_distance(da, a, db, b).is_some()
}

/// Mean frame distance when the videos match, `None` otherwise.
fn match_distance(da: u64, a: &VideoFingerprint, db: u64, b: &VideoFingerprint) -> Option<f64> {
    if da.abs_diff(db) > duration_tolerance(da.max(db)) {
        return None;
    }
    let (mut compared, mut close, mut close_total) = (0usize, 0usize, 0u32);
    for (x, y) in a.frames.iter().zip(&b.frames) {
        if let (Some(x), Some(y)) = (x, y) {
            let d = (x ^ y).count_ones();
            compared += 1;
            if d <= FRAME_DISTANCE {
                close += 1;
                close_total += d;
            }
        }
    }
    if compared < MIN_COMPARED_FRAMES || (close as f64) < compared as f64 * MIN_MATCH_RATIO {
        return None;
    }
    // How close the matching frames are; the ratio above already handles outliers
    // (a different intro, an overlay) without letting them skew the mean.
    let mean = f64::from(close_total) / close as f64;
    let max_mean = if da.max(db) < SHORT_CLIP_MS {
        SHORT_CLIP_MAX_MEAN_DISTANCE
    } else {
        MAX_MEAN_DISTANCE
    };
    (mean <= max_mean).then_some(mean)
}

/// Folds similar videos into the duplicate groups. `fingerprints[i]` belongs to
/// `files[i]` (`None` for images and unanalyzable videos).
///
/// Exact copies and similar videos end up in one group, so every file appears exactly
/// once: the group stays `Exact` when it is precisely one exact group, and becomes
/// `Similar` when it mixes different encodings. A video only joins a group when it
/// matches every member (no chains where A≈B and B≈C but A and C differ). Files in
/// the returned groups carry their video metadata.
pub fn merge_similar_videos(
    files: &[FileEntry],
    fingerprints: &[Option<VideoFingerprint>],
    exact: Vec<DupGroup>,
) -> Vec<DupGroup> {
    let index: HashMap<&Path, usize> = files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.path.as_path(), i))
        .collect();
    let mut sets = DisjointSets::new(files.len());

    let mut exact_of: Vec<Option<usize>> = vec![None; files.len()];
    for (g, group) in exact.iter().enumerate() {
        let members: Vec<usize> = group
            .files
            .iter()
            .filter_map(|f| index.get(f.path.as_path()).copied())
            .collect();
        for &m in &members {
            exact_of[m] = Some(g);
        }
        if group.kind == MediaKind::Video {
            for pair in members.windows(2) {
                sets.union(pair[0], pair[1]);
            }
        }
    }

    // Sorted by duration, each video only needs comparing with its near neighbours.
    let mut videos: Vec<(usize, u64, &VideoFingerprint)> = files
        .iter()
        .zip(fingerprints)
        .enumerate()
        .filter_map(|(i, (f, fp))| Some((i, f.video.as_ref()?.duration_ms, fp.as_ref()?)))
        .collect();
    videos.sort_by_key(|v| v.1);
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for (k, &(i, di, fi)) in videos.iter().enumerate() {
        for &(j, dj, fj) in &videos[k + 1..] {
            if dj - di > duration_tolerance(dj) {
                break;
            }
            if let Some(d) = match_distance(di, fi, dj, fj) {
                pairs.push((d, i, j));
            }
        }
    }

    // Closest pairs first, so groups form around the strongest matches; a merge only
    // happens when every cross pair matches too.
    let matches = |a: usize, b: usize| {
        if exact_of[a].is_some() && exact_of[a] == exact_of[b] {
            return true;
        }
        match (
            &fingerprints[a],
            &fingerprints[b],
            &files[a].video,
            &files[b].video,
        ) {
            (Some(fa), Some(fb), Some(va), Some(vb)) => {
                videos_match(va.duration_ms, fa, vb.duration_ms, fb)
            }
            _ => false,
        }
    };
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, i, j) in pairs {
        sets.union_if_all(i, j, matches);
    }

    let mut components: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        if f.kind == MediaKind::Video {
            components.entry(sets.find(i)).or_default().push(i);
        }
    }

    let mut absorbed = vec![false; exact.len()];
    let mut similar = Vec::new();
    for members in components.into_values().filter(|m| m.len() > 1) {
        let first = exact_of[members[0]];
        let is_one_exact_group = first.is_some_and(|g| {
            members.len() == exact[g].files.len() && members.iter().all(|&m| exact_of[m] == first)
        });
        if is_one_exact_group {
            continue;
        }
        for g in members.iter().filter_map(|&m| exact_of[m]) {
            absorbed[g] = true;
        }
        let group_files: Vec<FileEntry> = members.iter().map(|&m| files[m].clone()).collect();
        similar.push(DupGroup::new(
            similar_id(&group_files),
            MatchKind::Similar,
            group_files,
        ));
    }

    let mut out: Vec<DupGroup> = exact
        .into_iter()
        .zip(absorbed)
        .filter(|(_, absorbed)| !absorbed)
        .map(|(mut g, _)| {
            for f in &mut g.files {
                if let Some(&i) = index.get(f.path.as_path()) {
                    f.clone_from(&files[i]);
                }
            }
            g
        })
        .collect();
    out.extend(similar);
    sort_groups(&mut out);
    out
}

fn similar_id(files: &[FileEntry]) -> String {
    let mut paths: Vec<&Path> = files.iter().map(|f| f.path.as_path()).collect();
    paths.sort();
    let mut h = DefaultHasher::new();
    paths.hash(&mut h);
    format!("sim-{:016x}", h.finish())
}

struct DisjointSets {
    parent: Vec<usize>,
    /// Members of each set, valid at its root.
    members: Vec<Vec<usize>>,
}

impl DisjointSets {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            members: (0..n).map(|i| vec![i]).collect(),
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        self.union_if_all(a, b, |_, _| true);
    }

    /// Merges the sets of `a` and `b` only if `ok` holds for every cross pair.
    fn union_if_all(&mut self, a: usize, b: usize, ok: impl Fn(usize, usize) -> bool) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        let all = self.members[ra]
            .iter()
            .all(|&x| self.members[rb].iter().all(|&y| ok(x, y)));
        if all {
            let moved = std::mem::take(&mut self.members[ra]);
            self.members[rb].extend(moved);
            self.parent[ra] = rb;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dupper_core::VideoMeta;
    use std::path::PathBuf;

    const BASE: [u64; 9] = [
        0x0123_4567_89ab_cdef,
        0xfedc_ba98_7654_3210,
        0x0f0f_0f0f_f0f0_f0f0,
        0x3333_cccc_3333_cccc,
        0x5555_aaaa_5555_aaaa,
        0x00ff_00ff_00ff_00ff,
        0x1234_1234_abcd_abcd,
        0x9999_6666_9999_6666,
        0x7777_8888_7777_8888,
    ];

    /// BASE with `noise` low bits flipped in every frame, and the first `differ`
    /// frames replaced by unrelated pictures.
    fn fp(noise: u32, differ: usize) -> VideoFingerprint {
        let mask = if noise == 0 { 0 } else { (1u64 << noise) - 1 };
        VideoFingerprint {
            frames: BASE
                .iter()
                .enumerate()
                .map(|(i, &h)| Some(if i < differ { !h } else { h ^ mask }))
                .collect(),
        }
    }

    fn video(path: &str, size: u64, duration_ms: u64) -> FileEntry {
        FileEntry {
            path: PathBuf::from(path),
            size,
            mtime: 0,
            kind: MediaKind::Video,
            video: Some(VideoMeta {
                duration_ms,
                ..Default::default()
            }),
        }
    }

    #[test]
    fn reencode_matches() {
        assert!(videos_match(60_000, &fp(0, 0), 60_400, &fp(6, 0)));
        assert!(
            videos_match(60_000, &fp(0, 0), 60_000, &fp(10, 0)),
            "harsh re-encode"
        );
    }

    #[test]
    fn mean_distance_caps_borderline_matches() {
        // Every frame within FRAME_DISTANCE, but on average too far apart: the
        // distance seen between distinct AI generations of one image.
        assert!(!videos_match(60_000, &fp(0, 0), 60_000, &fp(13, 0)));
    }

    #[test]
    fn short_clips_need_a_closer_match() {
        assert!(videos_match(6_000, &fp(0, 0), 6_000, &fp(4, 0)));
        assert!(!videos_match(6_000, &fp(0, 0), 6_000, &fp(9, 0)));
        assert!(videos_match(60_000, &fp(0, 0), 60_000, &fp(9, 0)));
    }

    #[test]
    fn similarity_does_not_chain() {
        // a≈b and b≈c (8 bits apart), but a and c are 16 bits apart.
        let files = vec![
            video("a.mp4", 10, 60_000),
            video("b.mp4", 20, 60_000),
            video("c.mp4", 30, 60_000),
        ];
        let fps = vec![Some(fp(0, 0)), Some(fp(8, 0)), Some(fp(16, 0))];
        let groups = merge_similar_videos(&files, &fps, Vec::new());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].files.len(), 2);
    }

    #[test]
    fn duration_must_agree() {
        assert!(!videos_match(60_000, &fp(0, 0), 65_000, &fp(0, 0)));
    }

    #[test]
    fn needs_three_quarters_of_frames() {
        assert!(videos_match(60_000, &fp(0, 0), 60_000, &fp(0, 2)), "7 of 9");
        assert!(
            !videos_match(60_000, &fp(0, 0), 60_000, &fp(0, 3)),
            "6 of 9"
        );
        assert!(
            !videos_match(60_000, &fp(0, 0), 60_000, &fp(19, 0)),
            "too noisy"
        );
    }

    #[test]
    fn flat_frames_dont_count_as_matches() {
        let black = VideoFingerprint {
            frames: vec![None; 9],
        };
        assert!(!videos_match(60_000, &black, 60_000, &black));
    }

    #[test]
    fn merges_reencode_with_exact_copies() {
        let files = vec![
            video("a.mp4", 100, 60_000),
            video("a-2.mp4", 100, 60_000),
            video("a-tiktok.mp4", 40, 60_300),
            video("other.mp4", 100, 60_000),
            video("e.mp4", 70, 10_000),
            video("e (1).mp4", 70, 10_000),
        ];
        let fps = vec![
            Some(fp(0, 0)),
            Some(fp(0, 0)),
            Some(fp(5, 0)),
            Some(fp(0, 9)),
            Some(fp(0, 0)),
            Some(fp(0, 0)),
        ];
        let strip = |f: &FileEntry| FileEntry {
            video: None,
            ..f.clone()
        };
        let exact = vec![
            DupGroup::new(
                "h1".into(),
                MatchKind::Exact,
                vec![strip(&files[0]), strip(&files[1])],
            ),
            DupGroup::new(
                "h2".into(),
                MatchKind::Exact,
                vec![strip(&files[4]), strip(&files[5])],
            ),
        ];

        let groups = merge_similar_videos(&files, &fps, exact);

        assert_eq!(groups.len(), 2);
        let sim = groups
            .iter()
            .find(|g| g.match_kind == MatchKind::Similar)
            .unwrap();
        let names: Vec<_> = sim.files.iter().map(|f| f.path.to_str().unwrap()).collect();
        assert_eq!(names, ["a-2.mp4", "a-tiktok.mp4", "a.mp4"]);
        assert_eq!(sim.size, 100);
        assert_eq!(sim.reclaimable_bytes, 140);

        let ex = groups
            .iter()
            .find(|g| g.match_kind == MatchKind::Exact)
            .unwrap();
        assert_eq!(ex.id, "h2");
        assert!(
            ex.files.iter().all(|f| f.video.is_some()),
            "metadata filled in"
        );
    }

    #[test]
    fn leaves_image_groups_alone() {
        let img = |p: &str| FileEntry {
            kind: MediaKind::Image,
            video: None,
            ..video(p, 5, 0)
        };
        let files = vec![img("x.jpg"), img("y.jpg")];
        let exact = vec![DupGroup::new("h".into(), MatchKind::Exact, files.clone())];
        let groups = merge_similar_videos(&files, &[None, None], exact);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].match_kind, MatchKind::Exact);
    }
}
