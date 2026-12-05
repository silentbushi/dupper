use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use dupper_core::hash::{self, partial_hash_cost};
use dupper_core::{
    CachedHashes, Error, FileEntry, HashCache, MediaKind, ProgressEvent, ScanError, Stage,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchKind {
    /// Byte-identical files: any copy can go without losing anything.
    Exact,
    /// Different files showing the same content (re-encodes, resizes): needs review.
    Similar,
}

/// A set of files with the same content.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DupGroup {
    /// BLAKE3 hex for exact groups; a derived identifier for similar ones.
    pub id: String,
    pub match_kind: MatchKind,
    pub kind: MediaKind,
    /// Largest file in the group (every file, for exact groups).
    pub size: u64,
    /// Space freed by keeping only the largest file.
    pub reclaimable_bytes: u64,
    /// Sorted by path.
    pub files: Vec<FileEntry>,
}

impl DupGroup {
    pub fn new(id: String, match_kind: MatchKind, mut files: Vec<FileEntry>) -> Self {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let mut group = Self {
            id,
            match_kind,
            kind: files[0].kind,
            size: 0,
            reclaimable_bytes: 0,
            files,
        };
        group.refresh();
        group
    }

    /// Recomputes the size totals, e.g. after files left the group.
    pub fn refresh(&mut self) {
        self.size = self.files.iter().map(|f| f.size).max().unwrap_or(0);
        let total: u64 = self.files.iter().map(|f| f.size).sum();
        self.reclaimable_bytes = total - self.size;
    }
}

/// Largest reclaimable space first; path order breaks ties for a stable display.
pub(crate) fn sort_groups(groups: &mut [DupGroup]) {
    groups.sort_by(|a, b| {
        b.reclaimable_bytes
            .cmp(&a.reclaimable_bytes)
            .then_with(|| a.files[0].path.cmp(&b.files[0].path))
    });
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ExactStats {
    /// Files sharing their size with at least one other file.
    pub size_candidates: usize,
    /// Files still matching another after the partial hash.
    pub partial_candidates: usize,
    /// Hashes taken from the cache instead of reading the file.
    pub cache_hits: usize,
    /// Bytes actually read from disk/network for hashing.
    pub bytes_read: u64,
}

#[derive(Debug, Default)]
pub struct ExactResult {
    /// Sorted by reclaimable bytes, largest first.
    pub groups: Vec<DupGroup>,
    pub stats: ExactStats,
    /// Files that couldn't be read; they're left out of the groups.
    pub errors: Vec<ScanError>,
}

/// Finds byte-identical files, reading as little as possible:
/// 1. files with a unique size are discarded without being opened;
/// 2. the rest get a partial hash (first + last 64 KiB);
/// 3. only partial-hash collisions are fully hashed with BLAKE3.
///
/// Hashing runs on `pool` (size it for the storage: few threads for SMB, more for SSD).
/// With a `cache`, hashes of unchanged files are reused and new ones stored — also when
/// `cancel` interrupts the run, so a cancelled scan resumes where it left off.
pub fn find_exact(
    files: &[FileEntry],
    mut cache: Option<&mut HashCache>,
    pool: &rayon::ThreadPool,
    cancel: &AtomicBool,
    progress: &(dyn Fn(ProgressEvent) + Sync),
) -> dupper_core::Result<ExactResult> {
    let mut result = ExactResult::default();

    let candidates = colliding(files.iter(), |f| f.size);
    result.stats.size_candidates = candidates.len();

    let cached: Vec<CachedHashes> = match cache.as_deref() {
        Some(c) => candidates
            .iter()
            .map(|f| c.get(f).map(Option::unwrap_or_default))
            .collect::<dupper_core::Result<_>>()?,
        None => vec![CachedHashes::default(); candidates.len()],
    };
    let cache_hits = AtomicUsize::new(0);
    let bytes_read = AtomicU64::new(0);

    // Stage 2: partial hash.
    progress(ProgressEvent::StageStarted {
        stage: Stage::PartialHash,
        files: candidates.len(),
    });
    let partials: Vec<std::io::Result<u64>> = pool.install(|| {
        candidates
            .par_iter()
            .zip(&cached)
            .map(|(f, c)| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                let cost = partial_hash_cost(f.size);
                let r = match c.partial {
                    Some(p) => {
                        cache_hits.fetch_add(1, Ordering::Relaxed);
                        Ok(p)
                    }
                    None => {
                        bytes_read.fetch_add(cost, Ordering::Relaxed);
                        hash::partial_hash(&f.path, f.size)
                    }
                };
                progress(ProgressEvent::FileDone {
                    stage: Stage::PartialHash,
                    bytes: cost,
                });
                r
            })
            .collect()
    });

    let mut hashed: Vec<(&FileEntry, CachedHashes)> = Vec::with_capacity(candidates.len());
    for ((f, c), r) in candidates.iter().zip(&cached).zip(partials) {
        match r {
            Ok(p) => hashed.push((
                f,
                CachedHashes {
                    partial: Some(p),
                    ..*c
                },
            )),
            Err(e) => result.errors.push(read_error(f, e)),
        }
    }
    if let Some(c) = cache.as_deref_mut() {
        c.put_many(hashed.iter().map(|(f, h)| (*f, *h)))?;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }

    let survivors = colliding(hashed.iter(), |(f, h)| (f.size, h.partial));
    result.stats.partial_candidates = survivors.len();

    // Stage 3: full hash.
    progress(ProgressEvent::StageStarted {
        stage: Stage::FullHash,
        files: survivors.len(),
    });
    let fulls: Vec<std::io::Result<[u8; 32]>> = pool.install(|| {
        survivors
            .par_iter()
            .map(|(f, h)| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                let r = match h.full {
                    Some(full) => {
                        cache_hits.fetch_add(1, Ordering::Relaxed);
                        Ok(full)
                    }
                    None => {
                        bytes_read.fetch_add(f.size, Ordering::Relaxed);
                        hash::full_hash(&f.path)
                    }
                };
                progress(ProgressEvent::FileDone {
                    stage: Stage::FullHash,
                    bytes: f.size,
                });
                r
            })
            .collect()
    });

    let mut confirmed: Vec<(&FileEntry, CachedHashes)> = Vec::with_capacity(survivors.len());
    for ((f, h), r) in survivors.iter().zip(fulls) {
        match r {
            Ok(full) => confirmed.push((
                f,
                CachedHashes {
                    full: Some(full),
                    ..*h
                },
            )),
            Err(e) => result.errors.push(read_error(f, e)),
        }
    }
    if let Some(c) = cache {
        c.put_many(confirmed.iter().map(|(f, h)| (*f, *h)))?;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }

    let mut by_content: HashMap<(u64, [u8; 32]), Vec<&FileEntry>> = HashMap::new();
    for (f, h) in &confirmed {
        if let Some(full) = h.full {
            by_content.entry((f.size, full)).or_default().push(f);
        }
    }
    result.groups = by_content
        .into_iter()
        .filter(|(_, members)| members.len() > 1)
        .map(|((_, full), members)| {
            DupGroup::new(
                hash::to_hex(&full),
                MatchKind::Exact,
                members.into_iter().cloned().collect(),
            )
        })
        .collect();
    sort_groups(&mut result.groups);

    result.stats.cache_hits = cache_hits.into_inner();
    result.stats.bytes_read = bytes_read.into_inner();
    Ok(result)
}

/// Items whose key is shared with at least one other item, in input order.
fn colliding<T: Copy, K: Hash + Eq>(
    items: impl Iterator<Item = T>,
    key: impl Fn(&T) -> K,
) -> Vec<T> {
    let items: Vec<T> = items.collect();
    let mut counts: HashMap<K, usize> = HashMap::new();
    for item in &items {
        *counts.entry(key(item)).or_default() += 1;
    }
    items
        .into_iter()
        .filter(|item| counts[&key(item)] > 1)
        .collect()
}

fn read_error(f: &FileEntry, e: std::io::Error) -> ScanError {
    ScanError {
        path: Some(f.path.clone()),
        message: e.to_string(),
    }
}
