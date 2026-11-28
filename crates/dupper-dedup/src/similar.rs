//! Files that show the same content even though their bytes differ: platform
//! re-encodes of a clip, resized or recompressed copies of a picture.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use dupper_core::{FileEntry, ImageMeta, MediaKind, VideoFingerprint};
use rayon::prelude::*;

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
/// `files[i]` (`None` for images and unanalyzable videos). See [`merge_similar`] for
/// how groups are formed.
pub fn merge_similar_videos(
    files: &[FileEntry],
    fingerprints: &[Option<VideoFingerprint>],
    exact: Vec<DupGroup>,
) -> Vec<DupGroup> {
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
    let similar = |a: usize, b: usize| match (
        &fingerprints[a],
        &fingerprints[b],
        &files[a].video,
        &files[b].video,
    ) {
        (Some(fa), Some(fb), Some(va), Some(vb)) => {
            videos_match(va.duration_ms, fa, vb.duration_ms, fb)
        }
        _ => false,
    };
    merge_similar(files, exact, MediaKind::Video, pairs, similar)
}

// Image thresholds, calibrated on a real 28,648-image NAS library (pHash distance out
// of 64 bits; always even, as every hash has the same number of set bits):
// re-saves, resizes and upscales of one picture score 0–4; consecutive AI
// generations from one workflow 2–6 at identical dimensions; burst shots and
// img2img derivatives 6+.
/// Max pHash distance for two images to count as the same picture.
const IMAGE_MAX_DISTANCE: u32 = 4;
/// Relative aspect-ratio difference allowed (a resize keeps it; a crop doesn't).
const IMAGE_ASPECT_TOLERANCE: f64 = 0.02;
/// Formats that store pixels exactly: re-saving one without resizing can't change
/// its hash.
const LOSSLESS_EXTS: &[&str] = &["png", "bmp", "tif", "tiff", "gif"];

fn aspect(m: &ImageMeta) -> Option<f64> {
    (m.width > 0 && m.height > 0).then(|| f64::from(m.width) / f64::from(m.height))
}

fn is_lossless(f: &FileEntry) -> bool {
    f.path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| LOSSLESS_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// pHash distance when two images show the same picture, `None` otherwise.
/// - Photos with different EXIF capture times are different shots (a burst).
/// - Two lossless files of identical dimensions must hash identically: any
///   difference means different pixels, e.g. consecutive AI generations.
pub fn image_distance(a: &FileEntry, ha: u64, b: &FileEntry, hb: u64) -> Option<u32> {
    let (ma, mb) = (a.image.as_ref()?, b.image.as_ref()?);
    let (ra, rb) = (aspect(ma)?, aspect(mb)?);
    if (ra / rb - 1.0).abs() > IMAGE_ASPECT_TOLERANCE {
        return None;
    }
    if let (Some(ta), Some(tb)) = (&ma.taken_at, &mb.taken_at)
        && ta != tb
    {
        return None;
    }
    let d = (ha ^ hb).count_ones();
    let same_dims = (ma.width, ma.height) == (mb.width, mb.height);
    let max = if same_dims && is_lossless(a) && is_lossless(b) {
        0
    } else {
        IMAGE_MAX_DISTANCE
    };
    (d <= max).then_some(d)
}

/// Folds similar images into the duplicate groups. `hashes[i]` is the pHash of
/// `files[i]` (`None` for videos, flat or unreadable images). See [`merge_similar`].
pub fn merge_similar_images(
    files: &[FileEntry],
    hashes: &[Option<u64>],
    exact: Vec<DupGroup>,
) -> Vec<DupGroup> {
    // Sorted by aspect ratio, each image only needs comparing within a narrow window.
    let mut images: Vec<(usize, f64, u64)> = files
        .iter()
        .zip(hashes)
        .enumerate()
        .filter_map(|(i, (f, h))| Some((i, aspect(f.image.as_ref()?)?, (*h)?)))
        .collect();
    images.sort_by(|a, b| a.1.total_cmp(&b.1));
    let pairs: Vec<(f64, usize, usize)> = images
        .par_iter()
        .enumerate()
        .flat_map_iter(|(k, &(i, ri, hi))| {
            images[k + 1..]
                .iter()
                .take_while(move |(_, rj, _)| rj / ri - 1.0 <= IMAGE_ASPECT_TOLERANCE)
                .filter_map(move |&(j, _, hj)| {
                    image_distance(&files[i], hi, &files[j], hj).map(|d| (f64::from(d), i, j))
                })
        })
        .collect();
    let similar = |a: usize, b: usize| match (hashes[a], hashes[b]) {
        (Some(ha), Some(hb)) => image_distance(&files[a], ha, &files[b], hb).is_some(),
        _ => false,
    };
    merge_similar(files, exact, MediaKind::Image, pairs, similar)
}

/// Groups files of `kind` connected by similarity (`pairs`, with a distance) or by
/// being exact copies, so every file appears exactly once: a group stays `Exact` when
/// it is precisely one exact group, and becomes `Similar` when it mixes different
/// encodings. A file only joins a group when `similar` holds against every member
/// (no chains where A≈B and B≈C but A and C differ). Groups of other kinds pass
/// through; files in the returned groups carry their metadata from `files`.
fn merge_similar(
    files: &[FileEntry],
    exact: Vec<DupGroup>,
    kind: MediaKind,
    mut pairs: Vec<(f64, usize, usize)>,
    similar: impl Fn(usize, usize) -> bool,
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
        if group.kind == kind {
            for pair in members.windows(2) {
                sets.union(pair[0], pair[1]);
            }
        }
    }

    // Closest pairs first, so groups form around the strongest matches; a merge only
    // happens when every cross pair matches too.
    let matches =
        |a: usize, b: usize| (exact_of[a].is_some() && exact_of[a] == exact_of[b]) || similar(a, b);
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, i, j) in pairs {
        sets.union_if_all(i, j, matches);
    }

    let mut components: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        if f.kind == kind {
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
            image: None,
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

    fn photo(path: &str, size: u64, w: u32, h: u32, taken_at: Option<&str>) -> FileEntry {
        FileEntry {
            path: PathBuf::from(path),
            size,
            mtime: 0,
            kind: MediaKind::Image,
            video: None,
            image: Some(ImageMeta {
                width: w,
                height: h,
                taken_at: taken_at.map(str::to_string),
                camera: None,
            }),
        }
    }

    const H: u64 = 0x0123_4567_89ab_cdef;

    #[test]
    fn resized_image_matches() {
        let a = photo("a.png", 0, 2048, 2048, None);
        let b = photo("b.jpg", 0, 1024, 1024, None);
        assert_eq!(image_distance(&a, H, &b, H ^ 0b11), Some(2));
        assert_eq!(image_distance(&a, H, &b, H ^ 0b1111), Some(4));
    }

    #[test]
    fn crop_or_distant_hash_does_not_match() {
        let a = photo("a.jpg", 0, 1024, 1024, None);
        let wide = photo("b.jpg", 0, 1216, 832, None);
        assert_eq!(
            image_distance(&a, H, &wide, H),
            None,
            "different aspect ratio"
        );
        assert_eq!(
            image_distance(&a, H, &a, H ^ 0b11_1111),
            None,
            "6 bits apart"
        );
    }

    #[test]
    fn lossless_same_size_images_must_be_identical() {
        // Consecutive outputs of one AI workflow: same size, slightly different pixels.
        let a = photo("IMGX__00003_.png", 0, 1080, 1920, None);
        let b = photo("IMGX__00004_.png", 0, 1080, 1920, None);
        assert_eq!(image_distance(&a, H, &b, H ^ 0b11), None);
        assert_eq!(
            image_distance(&a, H, &b, H),
            Some(0),
            "same pixels, other metadata"
        );
        let jpg = photo("IMGX__00003_.jpg", 0, 1080, 1920, None);
        assert_eq!(
            image_distance(&a, H, &jpg, H ^ 0b11),
            Some(2),
            "re-encoded as JPEG"
        );
        let upscaled = photo("SeedVR2_00001_.png", 0, 2160, 3840, None);
        assert_eq!(
            image_distance(&a, H, &upscaled, H ^ 0b11),
            Some(2),
            "upscaled"
        );
    }

    #[test]
    fn burst_shots_are_not_duplicates() {
        let a = photo("IMG_1.jpg", 0, 4032, 3024, Some("2024-05-01 10:00:00"));
        let b = photo("IMG_2.jpg", 0, 4032, 3024, Some("2024-05-01 10:00:01"));
        let resent = photo("IMG-WA0001.jpg", 0, 1600, 1200, None);
        assert_eq!(image_distance(&a, H, &b, H), None, "different capture time");
        assert_eq!(
            image_distance(&a, H, &resent, H ^ 1),
            Some(1),
            "WhatsApp copy without EXIF"
        );
    }

    #[test]
    fn groups_resized_copies_with_exact_ones() {
        let files = vec![
            photo("orig.png", 300, 2048, 2048, None),
            photo("orig (1).png", 300, 2048, 2048, None),
            photo("small.jpg", 50, 512, 512, None),
            photo("other.png", 300, 2048, 2048, None),
            {
                let mut v = video("clip.mp4", 10, 60_000);
                v.image = None;
                v
            },
        ];
        let hashes = vec![Some(H), Some(H), Some(H ^ 0b11), Some(!H), None];
        let exact = vec![DupGroup::new(
            "h".into(),
            MatchKind::Exact,
            vec![files[0].clone(), files[1].clone()],
        )];

        let groups = merge_similar_images(&files, &hashes, exact);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].match_kind, MatchKind::Similar);
        assert_eq!(groups[0].files.len(), 3);
        assert_eq!(groups[0].reclaimable_bytes, 350);
    }
}
