//! Indexing a folder for search by content in the background: downloads the models
//! the first time, loads the image encoder on the GPU and turns every photo (and a
//! few frames of every video) into a vector.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use dupper_core::{Error, MediaKind, ProgressEvent, ScanOptions, scan, storage};
use dupper_ml::{ImageEncoder, index_for_search, models};
use dupper_remote::RemoteSearch;
use dupper_remote::api::Finish;
use dupper_search::{SearchSink, SearchStore};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::AppState;
use crate::throttle::Throttle;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    /// Downloading the models (bytes).
    Models,
    /// Loading them on the GPU.
    Loading,
    Listing,
    Indexing,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchSummary {
    pub root: PathBuf,
    pub images: usize,
    pub videos: usize,
    /// Files indexed in this run (the rest were up to date).
    pub analyzed: usize,
    pub cache_hits: usize,
    pub errors: usize,
    pub first_error: Option<String>,
    pub elapsed_ms: u64,
}

#[derive(Clone, Serialize)]
struct Failed {
    message: String,
    cancelled: bool,
}

/// Emits `search-progress`, then `search-done` (with a [`SearchSummary`]) or
/// `search-failed`.
pub fn spawn(app: AppHandle, root: PathBuf) {
    std::thread::spawn(move || {
        storage::background_thread();
        let state = app.state::<AppState>();
        let result = run(&app, &state, root);
        // The UI's index was built before this run: rebuild it on the next search.
        *state.search_db.lock().unwrap() = None;
        match result {
            Ok(summary) => {
                *state.search_summary.lock().unwrap() = Some(summary.clone());
                let _ = app.emit("search-done", &summary);
            }
            Err(e) => {
                let cancelled = matches!(e, Error::Cancelled);
                let message = if cancelled {
                    "Indexado cancelado; lo hecho hasta ahora ya se puede buscar".into()
                } else {
                    e.to_string()
                };
                let _ = app.emit("search-failed", Failed { message, cancelled });
            }
        }
        state.search_busy.store(false, Ordering::SeqCst);
    });
}

/// The search models, downloading what's missing.
pub fn ensure_models(
    cancel: &std::sync::atomic::AtomicBool,
    progress: &dyn Fn(u64, u64),
) -> dupper_core::Result<dupper_ml::SearchModelFiles> {
    let dir = models::default_dir().ok_or_else(|| Error::Invalid("sin carpeta de datos local".into()))?;
    if let Some(m) = models::locate_search(&dir) {
        return Ok(m);
    }
    progress(0, models::search_download_size(&dir));
    models::download_search(&dir, cancel, progress).map_err(|e| match e.kind() {
        std::io::ErrorKind::Interrupted => Error::Cancelled,
        _ => Error::Invalid(e.to_string()),
    })
}

fn run(app: &AppHandle, state: &AppState, root: PathBuf) -> dupper_core::Result<SearchSummary> {
    let started = Instant::now();
    let cancel = Arc::clone(&state.search_cancel);
    let emitter = Throttle::new(app.clone(), "search-progress");

    let models = ensure_models(&cancel, &|done, total| {
        emitter.emit(Step::Models, done, total, done == 0)
    })?;
    let mut encoder = state.search_encoder.lock().unwrap();
    if encoder.is_none() {
        emitter.emit(Step::Loading, 0, 0, true);
        let loaded = ImageEncoder::load(&models).map_err(Error::Invalid)?;
        *state.search_provider.lock().unwrap() = Some(loaded.provider().label());
        *encoder = Some(loaded);
    }
    let encoder = encoder.as_mut().expect("loaded above");

    let mut listed = 0u64;
    let opts = ScanOptions {
        images: true,
        videos: true,
    };
    let files = scan(&root, &opts, &cancel, |_| {
        listed += 1;
        emitter.emit(Step::Listing, listed, 0, false);
    })?
    .files;

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(storage::default_io_threads(&root))
        .start_handler(|_| storage::background_thread())
        .build()
        .map_err(|e| Error::Invalid(e.to_string()))?;
    // The index on this PC, or on the NAS.
    let remote = state.remote().map_err(Error::Invalid)?;
    let mut local_store = match &remote {
        Some(_) => None,
        None => {
            let path = SearchStore::default_path().ok_or_else(|| Error::Invalid("sin carpeta de datos local".into()))?;
            Some(SearchStore::open(&path)?)
        }
    };
    let mut remote_sink = remote.as_ref().map(RemoteSearch);
    let store: &mut dyn SearchSink = match (&mut remote_sink, &mut local_store) {
        (Some(r), _) => r,
        (None, Some(l)) => l,
        (None, None) => unreachable!("one of them is set"),
    };
    let done = AtomicU64::new(0);
    let total = AtomicU64::new(0);
    let progress = |event: ProgressEvent| match event {
        ProgressEvent::StageStarted { files, .. } => {
            total.store(files as u64, Ordering::Relaxed);
            emitter.emit(Step::Indexing, 0, files as u64, true);
        }
        ProgressEvent::FileDone { .. } => {
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            emitter.emit(Step::Indexing, d, total.load(Ordering::Relaxed), false);
        }
    };
    let analysis = index_for_search(
        &files,
        state.ffmpeg.as_ref(),
        encoder,
        &mut *store,
        &pool,
        &cancel,
        &progress,
    )?;
    // Without FFmpeg videos weren't indexed now, but earlier vectors stay while they exist.
    match (&remote, local_store.as_mut()) {
        (Some(r), _) => r
            .finish(&Finish {
                root: root.clone(),
                present: files.iter().map(|f| f.path.clone()).collect(),
                faces: false,
                search: true,
            })
            .map_err(|e| Error::Invalid(e.to_string()))?,
        (None, Some(local)) => {
            let present: HashSet<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
            local.prune(&root, &present)?;
        }
        (None, None) => {}
    }

    Ok(SearchSummary {
        root,
        images: analysis.images,
        videos: files.iter().filter(|f| f.kind == MediaKind::Video).count(),
        analyzed: analysis.analyzed,
        cache_hits: analysis.cache_hits,
        errors: analysis.errors.len(),
        first_error: analysis.errors.first().map(|e| {
            let path = e.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            format!("{path}: {}", e.message)
        }),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
