//! Renaming: reads a folder's capture dates in the background, previews templates
//! against them, and applies the result as one undoable journal operation.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use dupper_core::{
    CaptureMeta, Error, FileEntry, HashCache, Journal, MediaKind, OpOutcome, ProgressEvent,
    ScanOptions, scan, storage,
};
use dupper_media::analyze_captures;
use dupper_rename::{DateSource, DirIndex, Plan, RenameOptions, Stats, Status};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::AppState;

const EMIT_INTERVAL: Duration = Duration::from_millis(100);

pub struct RenameSession {
    pub root: PathBuf,
    pub files: Vec<FileEntry>,
    /// Parallel to `files`.
    pub captures: Vec<Option<CaptureMeta>>,
    pub dirs: DirIndex,
    pub summary: RenameSummary,
}

impl RenameSession {
    pub fn plan(&mut self, opts: &RenameOptions) -> Result<Plan, String> {
        dupper_rename::plan(
            &self.root,
            &self.files,
            &self.captures,
            opts,
            &mut self.dirs,
        )
    }

    /// Follows files that were moved (renamed, or put back by an undo), and re-reads
    /// the folder listings, which changed.
    pub fn apply_moves(&mut self, moved: &[(PathBuf, PathBuf)]) {
        let map: std::collections::HashMap<&Path, &Path> = moved
            .iter()
            .map(|(from, to)| (from.as_path(), to.as_path()))
            .collect();
        for f in &mut self.files {
            if let Some(to) = map.get(f.path.as_path()) {
                f.path = to.to_path_buf();
            }
        }
        self.dirs = DirIndex::new();
        if let Ok(pool) = build_pool(&self.root) {
            self.dirs.preload(&self.files, &pool);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RenameSummary {
    pub root: PathBuf,
    pub network: bool,
    pub files: usize,
    pub images: usize,
    pub videos: usize,
    /// Videos get no metadata date without FFmpeg.
    pub ffmpeg: bool,
    pub metadata_errors: usize,
    pub elapsed_ms: u64,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    Listing,
    Metadata,
    Folders,
    Applying,
}

#[derive(Clone, Serialize)]
struct Progress {
    step: Step,
    done: u64,
    /// 0 when unknown (listing).
    total: u64,
}

#[derive(Clone, Serialize)]
struct Failed {
    message: String,
    cancelled: bool,
}

/// Lists `root` and reads every file's capture date, then keeps the result for
/// previews. Emits `rename-progress`, then `rename-ready` or `rename-failed`.
pub fn spawn_prepare(app: AppHandle, root: PathBuf, opts: ScanOptions) {
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        match prepare(&app, &state, root, opts) {
            Ok(session) => {
                let _ = app.emit("rename-ready", &session.summary);
                *state.rename.lock().unwrap() = Some(session);
            }
            Err(e) => {
                let cancelled = matches!(e, Error::Cancelled);
                let message = if cancelled {
                    "Análisis cancelado".into()
                } else {
                    e.to_string()
                };
                let _ = app.emit("rename-failed", Failed { message, cancelled });
            }
        }
        state.renaming.store(false, Ordering::SeqCst);
    });
}

fn prepare(
    app: &AppHandle,
    state: &AppState,
    root: PathBuf,
    opts: ScanOptions,
) -> dupper_core::Result<RenameSession> {
    let started = Instant::now();
    let cancel = Arc::clone(&state.rename_cancel);
    let emitter = Throttle::new(app.clone());
    let mut listed = 0u64;
    let scanned = scan(&root, &opts, &cancel, |_| {
        listed += 1;
        emitter.emit(Step::Listing, listed, 0, false);
    })?;

    let pool = build_pool(&root)?;
    let mut cache = match HashCache::default_path() {
        Some(path) => Some(HashCache::open(&path)?),
        None => None,
    };
    let done = AtomicU64::new(0);
    let total = AtomicU64::new(0);
    let progress = |event: ProgressEvent| match event {
        ProgressEvent::StageStarted { files, .. } => {
            total.store(files as u64, Ordering::Relaxed);
            emitter.emit(Step::Metadata, 0, files as u64, true);
        }
        ProgressEvent::FileDone { .. } => {
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            emitter.emit(Step::Metadata, d, total.load(Ordering::Relaxed), false);
        }
    };
    let analysis = analyze_captures(
        &scanned.files,
        state.ffmpeg.as_ref(),
        cache.as_mut(),
        &pool,
        &cancel,
        &progress,
    )?;

    emitter.emit(Step::Folders, 0, 0, true);
    let mut dirs = DirIndex::new();
    dirs.preload(&scanned.files, &pool);
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }

    let images = scanned
        .files
        .iter()
        .filter(|f| f.kind == MediaKind::Image)
        .count();
    Ok(RenameSession {
        summary: RenameSummary {
            root: root.clone(),
            network: storage::is_network_path(&root),
            files: scanned.files.len(),
            images,
            videos: scanned.files.len() - images,
            ffmpeg: state.ffmpeg.is_some(),
            metadata_errors: analysis.errors.len(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        },
        root,
        files: scanned.files,
        captures: analysis.captures,
        dirs,
    })
}

/// Which rows a preview lists.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    All,
    Changes,
    Conflicts,
    Unchanged,
}

#[derive(Serialize)]
pub struct Row {
    /// Current path relative to the root.
    old: String,
    /// Files that travel with the main one (pair, sidecars), by current name.
    with: Vec<String>,
    /// New folder relative to the root, with a trailing separator ("" for the root).
    new_dir: String,
    new_name: String,
    source: DateSource,
    date: String,
    status: Status,
}

#[derive(Serialize)]
pub struct Preview {
    stats: Stats,
    /// Rows matching the filter; `rows` holds at most the requested number of them.
    matching: usize,
    rows: Vec<Row>,
}

pub fn preview(plan: &Plan, root: &Path, filter: Filter, limit: usize) -> Preview {
    let keep = |s: Status| match filter {
        Filter::All => true,
        Filter::Changes => matches!(s, Status::Rename | Status::Suffixed),
        Filter::Conflicts => matches!(s, Status::Suffixed | Status::Skipped),
        Filter::Unchanged => matches!(s, Status::Unchanged | Status::Undated),
    };
    let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
    let name = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let matching: Vec<_> = plan.units.iter().filter(|u| keep(u.status)).collect();
    let rows = matching
        .iter()
        .take(limit)
        .map(|u| {
            let main = &u.files[0];
            let new_dir = main
                .to
                .parent()
                .map(|d| {
                    let r = rel(d);
                    if r.is_empty() {
                        r
                    } else {
                        format!("{r}{}", std::path::MAIN_SEPARATOR)
                    }
                })
                .unwrap_or_default();
            Row {
                old: rel(&main.from),
                with: u.files[1..].iter().map(|f| name(&f.from)).collect(),
                new_dir,
                new_name: name(&main.to),
                source: u.source,
                date: u.date.clone(),
                status: u.status,
            }
        })
        .collect();
    Preview {
        stats: plan.stats.clone(),
        matching: matching.len(),
        rows,
    }
}

#[derive(Clone, Serialize)]
struct Applied<'a> {
    outcome: &'a OpOutcome,
    cancelled: bool,
}

/// Performs `plan`'s moves on a background thread with its own journal connection,
/// so History stays responsive. Emits `rename-progress`, then `rename-applied` or
/// `rename-failed`.
pub fn spawn_apply(app: AppHandle, root: PathBuf, plan: Plan) {
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let moves = plan.moves();
        let total = moves.len() as u64;
        let emitter = Throttle::new(app.clone());
        emitter.emit(Step::Applying, 0, total, true);
        let result = Journal::default_path()
            .ok_or_else(|| Error::Invalid("no hay carpeta de datos local".into()))
            .and_then(|p| Journal::open(&p))
            .and_then(|mut journal| {
                journal.rename(&root, &moves, &state.rename_cancel, &|done| {
                    emitter.emit(Step::Applying, done as u64, total, false);
                })
            });
        match result {
            Ok(outcome) => {
                crate::follow_moves(&state, &outcome.moved);
                let cancelled = state.rename_cancel.load(Ordering::Relaxed);
                let _ = app.emit(
                    "rename-applied",
                    Applied {
                        outcome: &outcome,
                        cancelled,
                    },
                );
            }
            Err(e) => {
                let cancelled = matches!(e, Error::Cancelled);
                let message = if cancelled {
                    "Renombrado cancelado: no se movió ningún archivo".into()
                } else {
                    e.to_string()
                };
                let _ = app.emit("rename-failed", Failed { message, cancelled });
            }
        }
        state.renaming.store(false, Ordering::SeqCst);
    });
}

fn build_pool(root: &Path) -> dupper_core::Result<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(storage::default_io_threads(root))
        .build()
        .map_err(|e| Error::Invalid(e.to_string()))
}

/// Emits `rename-progress` at most every [`EMIT_INTERVAL`], from any thread.
struct Throttle {
    app: AppHandle,
    last: std::sync::Mutex<Instant>,
}

impl Throttle {
    fn new(app: AppHandle) -> Self {
        Self {
            app,
            last: std::sync::Mutex::new(Instant::now() - EMIT_INTERVAL),
        }
    }

    fn emit(&self, step: Step, done: u64, total: u64, force: bool) {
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
        let _ = self
            .app
            .emit("rename-progress", Progress { step, done, total });
    }
}
