//! End-to-end check against real FFmpeg. Skipped when FFmpeg isn't installed.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;

use dupper_core::{HashCache, ScanOptions, scan};
use dupper_dedup::{MatchKind, find_exact, merge_similar_videos};
use dupper_media::{Ffmpeg, analyze_videos};

fn ffmpeg(args: &[&str], out: &Path) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .args(["-pix_fmt", "yuv420p", "-c:v", "libx264"])
        .arg(out)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
}

/// A 20 s synthetic clip: longer than the short-clip cut-off, like a typical download.
fn make_video(source: &str, out: &Path) {
    let input = format!("{source}=duration=20:size=640x360:rate=25");
    ffmpeg(&["-f", "lavfi", "-i", &input, "-crf", "18"], out);
}

#[test]
fn finds_reencoded_copy_and_ignores_other_video() {
    let Some(ff) = Ffmpeg::locate() else {
        eprintln!("FFmpeg not found; skipping");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_video("testsrc2", &root.join("original.mp4"));
    make_video("testsrc", &root.join("other.mp4"));
    // Re-encode the original at half the resolution and lower quality, the way
    // platforms re-encode uploads.
    let original = root.join("original.mp4");
    ffmpeg(
        &[
            "-i",
            original.to_str().unwrap(),
            "-vf",
            "scale=320:180",
            "-crf",
            "28",
        ],
        &root.join("reencoded_small.mp4"),
    );
    std::fs::copy(&original, root.join("original-2.mp4")).unwrap();

    let no_cancel = AtomicBool::new(false);
    let mut files = scan(root, &ScanOptions::default(), &no_cancel, |_| {})
        .unwrap()
        .files;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    let mut cache = HashCache::open_in_memory().unwrap();
    let exact = find_exact(&files, Some(&mut cache), &pool, &no_cancel, &|_| {}).unwrap();
    assert_eq!(exact.groups.len(), 1, "original + its byte copy");

    let analysis = analyze_videos(
        &mut files,
        &ff,
        Some(&mut cache),
        &pool,
        &no_cancel,
        &|_| {},
    )
    .unwrap();
    assert!(analysis.errors.is_empty(), "{:?}", analysis.errors);
    let small = files
        .iter()
        .find(|f| f.path.ends_with("reencoded_small.mp4"))
        .unwrap();
    let meta = small.video.as_ref().unwrap();
    assert_eq!(
        (meta.width, meta.height, meta.codec.as_str()),
        (320, 180, "h264")
    );
    assert!(
        (19_900..=20_100).contains(&meta.duration_ms),
        "{}",
        meta.duration_ms
    );

    let groups = merge_similar_videos(&files, &analysis.fingerprints, exact.groups);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].match_kind, MatchKind::Similar);
    let mut names: Vec<_> = groups[0]
        .files
        .iter()
        .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["original-2.mp4", "original.mp4", "reencoded_small.mp4"]
    );

    // Second run comes entirely from the cache.
    let again = analyze_videos(
        &mut files,
        &ff,
        Some(&mut cache),
        &pool,
        &no_cancel,
        &|_| {},
    )
    .unwrap();
    assert_eq!(again.cache_hits, 4);
}
