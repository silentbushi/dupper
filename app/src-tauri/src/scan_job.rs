//! Runs a scan on a background thread, streaming progress to the UI as events.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dupper_core::{Error, HashCache, MediaKind, ScanError, ScanOptions, scan, storage};
use dupper_dedup::{
    DupGroup, MatchKind, ProgressEvent, Stage, find_exact, merge_similar_images,
    merge_similar_videos,
};
use dupper_media::{analyze_images, analyze_videos};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::AppState;

/// UI updates faster than this are wasted work for the webview.
const EMIT_INTERVAL: Duration = Duration::from_millis(100);
/// The summary carries at most this many errors; the count is always exact.
const MAX_REPORTED_ERRORS: usize = 200;

pub struct Session {
    pub root: PathBuf,
    pub groups: Vec<DupGroup>,
    pub summary: Summary,
}

impl Session {
    /// Recomputes the totals after files left the groups.
    pub fn refresh_totals(&mut self) {
        self.groups.retain(|g| g.files.len() > 1);
        self.groups.iter_mut().for_each(DupGroup::refresh);
        let s = &mut self.summary;
        s.duplicate_groups = self.groups.len();
        s.similar_groups = self
            .groups
            .iter()
            .filter(|g| g.match_kind == MatchKind::Similar)
            .count();
        s.exact_groups = s.duplicate_groups - s.similar_groups;
        s.redundant_files = self.groups.iter().map(|g| g.files.len() - 1).sum();
        s.reclaimable_bytes = self.groups.iter().map(|g| g.reclaimable_bytes).sum();
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub root: PathBuf,
    pub network: bool,
    pub files_scanned: usize,
    pub images: usize,
    pub videos: usize,
    pub bytes_scanned: u64,
    pub duplicate_groups: usize,
    pub exact_groups: usize,
    pub similar_groups: usize,
    /// Whether similar photos/videos were searched for in this scan.
    pub similar_searched: bool,
    pub redundant_files: usize,
    pub reclaimable_bytes: u64,
    pub cache_hits: usize,
    pub bytes_read: u64,
    pub elapsed_ms: u64,
    /// Unix seconds.
    pub finished_at: u64,
    pub error_count: usize,
    pub errors: Vec<ScanError>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum StageName {
    Listing,
    PartialHash,
    FullHash,
    VideoFingerprint,
    ImageFingerprint,
    Metadata,
    Faces,
}

impl From<Stage> for StageName {
    fn from(s: Stage) -> Self {
        match s {
            Stage::PartialHash => Self::PartialHash,
            Stage::FullHash => Self::FullHash,
            Stage::VideoFingerprint => Self::VideoFingerprint,
            Stage::ImageFingerprint => Self::ImageFingerprint,
            Stage::Metadata => Self::Metadata,
            Stage::Faces | Stage::VideoFaces | Stage::Search => Self::Faces,
        }
    }
}

#[derive(Clone, Serialize)]
struct Progress {
    stage: StageName,
    done: u64,
    /// 0 while listing (unknown).
    total: u64,
    bytes: u64,
}

#[derive(Clone, Serialize)]
struct Failed {
    message: String,
    cancelled: bool,
}

pub struct ScanRequest {
    pub root: PathBuf,
    pub opts: ScanOptions,
    /// Search for similar photos and videos too (videos and HEIC need FFmpeg).
    pub similar: bool,
}

pub fn spawn(app: AppHandle, request: ScanRequest) {
    std::thread::spawn(move || {
        dupper_core::storage::background_thread();
        let state = app.state::<AppState>();
        match run(&app, &state, request) {
            Ok(session) => {
                let _ = app.emit("scan-finished", &session.summary);
                // With the library on the NAS, the phone reviews this scan from there.
                if let Ok(Some(remote)) = state.remote() {
                    let upload = dupper_remote::api::ScanSession {
                        root: session.root.clone(),
                        groups: session.groups.clone(),
                        finished_at: session.summary.finished_at,
                    };
                    std::thread::spawn(move || {
                        if let Err(e) = remote.upload_session(&upload) {
                            eprintln!("no se pudo subir el escaneo al NAS: {e}");
                        }
                    });
                }
                *state.session.lock().unwrap() = Some(session);
            }
            Err(e) => {
                let cancelled = matches!(e, Error::Cancelled);
                let message = if cancelled {
                    "Escaneo cancelado".into()
                } else {
                    e.to_string()
                };
                let _ = app.emit("scan-failed", Failed { message, cancelled });
            }
        }
        state.scanning.store(false, Ordering::SeqCst);
    });
}

fn run(app: &AppHandle, state: &AppState, request: ScanRequest) -> dupper_core::Result<Session> {
    let ScanRequest {
        root,
        opts,
        similar,
    } = request;
    let started = Instant::now();
    let cancel = Arc::clone(&state.cancel);
    let mut cache = match HashCache::default_path() {
        Some(path) => Some(HashCache::open(&path)?),
        None => None,
    };
    let pool = build_pool(storage::default_io_threads(&root))?;

    let emitter = Throttle::new(app.clone());
    let mut listed = 0u64;
    let mut scanned = scan(&root, &opts, &cancel, |_| {
        listed += 1;
        emitter.emit(StageName::Listing, listed, 0, 0, false);
    })?;
    emitter.emit(StageName::Listing, listed, 0, 0, true);

    let done = AtomicU64::new(0);
    let bytes = AtomicU64::new(0);
    let total = AtomicU64::new(0);
    let stage = Mutex::new(StageName::PartialHash);
    let progress = |event: ProgressEvent| match event {
        ProgressEvent::StageStarted { stage: s, files } => {
            let s = StageName::from(s);
            *stage.lock().unwrap() = s;
            done.store(0, Ordering::Relaxed);
            bytes.store(0, Ordering::Relaxed);
            total.store(files as u64, Ordering::Relaxed);
            emitter.emit(s, 0, files as u64, 0, true);
        }
        ProgressEvent::FileDone { bytes: b, .. } => {
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            let b = bytes.fetch_add(b, Ordering::Relaxed) + b;
            let s = *stage.lock().unwrap();
            emitter.emit(s, d, total.load(Ordering::Relaxed), b, false);
        }
    };
    let result = find_exact(&scanned.files, cache.as_mut(), &pool, &cancel, &progress)?;
    let mut errors = scanned.errors;
    errors.extend(result.errors);
    let mut groups = result.groups;

    let ffmpeg = similar.then_some(state.ffmpeg.as_ref()).flatten();
    if let Some(ff) = ffmpeg {
        let video_pool = build_pool(storage::default_video_threads(&root))?;
        let analysis = analyze_videos(
            &mut scanned.files,
            ff,
            cache.as_mut(),
            &video_pool,
            &cancel,
            &progress,
        )?;
        errors.extend(analysis.errors);
        groups = merge_similar_videos(&scanned.files, &analysis.fingerprints, groups);
    }
    if similar {
        let analysis = analyze_images(
            &mut scanned.files,
            state.ffmpeg.as_ref(),
            cache.as_mut(),
            &pool,
            &cancel,
            &progress,
        )?;
        errors.extend(analysis.errors);
        groups = merge_similar_images(&scanned.files, &analysis.hashes, groups);
    }

    let images = scanned
        .files
        .iter()
        .filter(|f| f.kind == MediaKind::Image)
        .count();
    let error_count = errors.len();
    errors.truncate(MAX_REPORTED_ERRORS);

    let mut session = Session {
        summary: Summary {
            root: root.clone(),
            network: storage::is_network_path(&root),
            files_scanned: scanned.files.len(),
            images,
            videos: scanned.files.len() - images,
            bytes_scanned: scanned.files.iter().map(|f| f.size).sum(),
            duplicate_groups: 0,
            exact_groups: 0,
            similar_groups: 0,
            similar_searched: similar,
            redundant_files: 0,
            reclaimable_bytes: 0,
            cache_hits: result.stats.cache_hits,
            bytes_read: result.stats.bytes_read,
            elapsed_ms: started.elapsed().as_millis() as u64,
            finished_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            error_count,
            errors,
        },
        root,
        groups,
    };
    session.refresh_totals();
    Ok(session)
}

fn build_pool(threads: usize) -> dupper_core::Result<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .start_handler(|_| dupper_core::storage::background_thread())
        .num_threads(threads)
        .build()
        .map_err(|e| Error::Invalid(e.to_string()))
}

/// Emits `scan-progress` at most every [`EMIT_INTERVAL`], from any thread.
struct Throttle {
    app: AppHandle,
    last: Mutex<Instant>,
}

impl Throttle {
    fn new(app: AppHandle) -> Self {
        Self {
            app,
            last: Mutex::new(Instant::now() - EMIT_INTERVAL),
        }
    }

    fn emit(&self, stage: StageName, done: u64, total: u64, bytes: u64, force: bool) {
        // try_lock: hashing threads never wait on each other just to report progress.
        let Ok(mut last) = (if force {
            Ok(self.last.lock().unwrap())
        } else {
            self.last.try_lock()
        }) else {
            return;
        };
        if !force && last.elapsed() < EMIT_INTERVAL {
            return;
        }
        *last = Instant::now();
        let _ = self.app.emit(
            "scan-progress",
            Progress {
                stage,
                done,
                total,
                bytes,
            },
        );
    }
}
