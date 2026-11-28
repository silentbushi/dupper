use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use dupper_core::hash::PARTIAL_CHUNK;
use dupper_core::{Error, HashCache, ScanOptions, scan};
use dupper_dedup::{ExactResult, find_exact};

fn pool() -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap()
}

fn run(root: &Path, cache: Option<&mut HashCache>) -> ExactResult {
    let no_cancel = AtomicBool::new(false);
    let files = scan(root, &ScanOptions::default(), &no_cancel, |_| {})
        .unwrap()
        .files;
    find_exact(&files, cache, &pool(), &no_cancel, &|_| {}).unwrap()
}

#[test]
fn cancelled_run_keeps_completed_hashes() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.jpg"), b"same photo").unwrap();
    fs::write(dir.path().join("b.jpg"), b"same photo").unwrap();
    let files = scan(
        dir.path(),
        &ScanOptions::default(),
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap()
    .files;
    let mut cache = HashCache::open_in_memory().unwrap();

    let r = find_exact(
        &files,
        Some(&mut cache),
        &pool(),
        &AtomicBool::new(true),
        &|_| {},
    );
    assert!(matches!(r, Err(Error::Cancelled)));

    let resumed = run(dir.path(), Some(&mut cache));
    assert_eq!(resumed.groups.len(), 1);
}

#[test]
fn groups_identical_files_across_folders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::write(root.join("IMG_1.jpg"), b"same photo").unwrap();
    fs::write(root.join("a/IMG_1 (1).jpg"), b"same photo").unwrap();
    fs::write(root.join("a/b/copy.JPG"), b"same photo").unwrap();
    fs::write(root.join("other.jpg"), b"diff photo").unwrap(); // same size, other content
    fs::write(root.join("unique.jpg"), b"unique size").unwrap();

    let r = run(root, None);

    assert_eq!(r.groups.len(), 1);
    let g = &r.groups[0];
    assert_eq!(g.files.len(), 3);
    assert_eq!(g.size, 10);
    assert_eq!(g.reclaimable_bytes, 20);
    assert_eq!(r.stats.size_candidates, 4);
    assert_eq!(r.stats.partial_candidates, 3);
    assert!(r.errors.is_empty());
}

#[test]
fn full_hash_rejects_files_differing_only_in_the_middle() {
    let dir = tempfile::tempdir().unwrap();
    let size = 3 * PARTIAL_CHUNK as usize;
    let a = vec![1u8; size];
    let mut b = a.clone();
    b[size / 2] = 2;
    fs::write(dir.path().join("a.mov"), &a).unwrap();
    fs::write(dir.path().join("b.mov"), &b).unwrap();

    let r = run(dir.path(), None);

    assert_eq!(
        r.stats.partial_candidates, 2,
        "partial hash can't tell them apart"
    );
    assert!(r.groups.is_empty(), "full hash must");
}

#[test]
fn groups_are_sorted_by_reclaimable_space() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("s1.jpg"), b"small").unwrap();
    fs::write(dir.path().join("s2.jpg"), b"small").unwrap();
    fs::write(dir.path().join("b1.mp4"), vec![3u8; 1000]).unwrap();
    fs::write(dir.path().join("b2.mp4"), vec![3u8; 1000]).unwrap();

    let r = run(dir.path(), None);

    assert_eq!(r.groups.len(), 2);
    assert_eq!(r.groups[0].size, 1000);
    assert_eq!(r.groups[1].size, 5);
}

#[test]
fn second_run_is_served_from_cache() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.jpg"), b"same photo").unwrap();
    fs::write(dir.path().join("b.jpg"), b"same photo").unwrap();
    let mut cache = HashCache::open_in_memory().unwrap();

    let first = run(dir.path(), Some(&mut cache));
    assert_eq!(first.stats.cache_hits, 0);
    assert!(first.stats.bytes_read > 0);

    let second = run(dir.path(), Some(&mut cache));
    assert_eq!(second.stats.cache_hits, 4, "2 partial + 2 full hashes");
    assert_eq!(second.stats.bytes_read, 0);
    assert_eq!(second.groups.len(), 1);
}
