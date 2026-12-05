//! Face analysis in the background: downloads the models the first time, loads them
//! on the GPU, finds faces in every photo and video of a folder and regroups the
//! library.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use dupper_core::{Error, MediaKind, ProgressEvent, ScanOptions, Stage, scan, storage};
use dupper_faces::{ClusterParams, FaceSink, FaceStore};
use dupper_remote::RemoteFaces;
use dupper_remote::api::Finish;
use dupper_ml::{FaceEngine, analyze_faces, analyze_video_faces, models};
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
    Faces,
    Videos,
    Grouping,
}

/// Videos sampled at once: each holds up to 40 decoded frames in memory.
const VIDEO_THREADS: usize = 6;

#[derive(Debug, Clone, Serialize)]
pub struct FacesSummary {
    pub root: PathBuf,
    pub images: usize,
    pub analyzed: usize,
    pub cache_hits: usize,
    /// Real faces found in the photos analysed in this run.
    pub faces_found: usize,
    /// Anime character faces found in them.
    pub characters_found: usize,
    /// Drawn photos among them.
    pub drawn: usize,
    pub videos: usize,
    pub videos_analyzed: usize,
    /// People found in the videos analysed in this run (once per video).
    pub video_faces: usize,
    /// False when videos were skipped (turned off, or FFmpeg is missing).
    pub videos_searched: bool,
    pub errors: usize,
    pub first_error: Option<String>,
    pub clusters: usize,
    /// Results went to the NAS, which regroups them in the background.
    pub on_nas: bool,
    pub elapsed_ms: u64,
}

#[derive(Clone, Serialize)]
struct Failed {
    message: String,
    cancelled: bool,
}

/// Emits `faces-progress`, then `faces-done` (with a [`FacesSummary`]) or
/// `faces-failed`.
pub fn spawn(app: AppHandle, root: PathBuf, videos: bool) {
    std::thread::spawn(move || {
        dupper_core::storage::background_thread();
        let state = app.state::<AppState>();
        match run(&app, &state, root, videos) {
            Ok(summary) => {
                *state.faces_summary.lock().unwrap() = Some(summary.clone());
                let _ = app.emit("faces-done", &summary);
            }
            Err(e) => {
                let cancelled = matches!(e, Error::Cancelled);
                let message = if cancelled {
                    "Búsqueda de caras cancelada; lo analizado hasta ahora se conserva".into()
                } else {
                    e.to_string()
                };
                let _ = app.emit("faces-failed", Failed { message, cancelled });
            }
        }
        state.faces_busy.store(false, Ordering::SeqCst);
    });
}

fn run(
    app: &AppHandle,
    state: &AppState,
    root: PathBuf,
    search_videos: bool,
) -> dupper_core::Result<FacesSummary> {
    let started = Instant::now();
    let cancel = Arc::clone(&state.faces_cancel);
    let emitter = Throttle::new(app.clone(), "faces-progress");

    let dir =
        models::default_dir().ok_or_else(|| Error::Invalid("sin carpeta de datos local".into()))?;
    let models = match models::locate(&dir) {
        Some(m) => m,
        None => {
            emitter.emit(Step::Models, 0, models::download_size(&dir), true);
            models::download(&dir, &cancel, &|done, total| {
                emitter.emit(Step::Models, done, total, false)
            })
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::Interrupted => Error::Cancelled,
                _ => Error::Invalid(e.to_string()),
            })?
        }
    };

    let mut engine = state.faces_engine.lock().unwrap();
    if engine.is_none() {
        emitter.emit(Step::Loading, 0, 0, true);
        let loaded = FaceEngine::load(&models).map_err(Error::Invalid)?;
        *state.faces_provider.lock().unwrap() = Some(loaded.provider().label());
        *engine = Some(loaded);
    }
    let engine = engine.as_mut().expect("loaded above");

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
        .start_handler(|_| dupper_core::storage::background_thread())
        .num_threads(storage::default_io_threads(&root))
        .build()
        .map_err(|e| Error::Invalid(e.to_string()))?;
    // The library on this PC, or on the NAS (results go there and it regroups).
    let remote = state.remote().map_err(Error::Invalid)?;
    let mut local_store = match &remote {
        Some(_) => None,
        None => {
            let path = FaceStore::default_path()
                .ok_or_else(|| Error::Invalid("sin carpeta de datos local".into()))?;
            Some(FaceStore::open(&path)?)
        }
    };
    let mut remote_sink = remote.as_ref().map(RemoteFaces);
    let store: &mut dyn FaceSink = match (&mut remote_sink, &mut local_store) {
        (Some(r), _) => r,
        (None, Some(l)) => l,
        (None, None) => unreachable!("one of them is set"),
    };
    let done = AtomicU64::new(0);
    let total = AtomicU64::new(0);
    let step = |stage: Stage| match stage {
        Stage::VideoFaces => Step::Videos,
        _ => Step::Faces,
    };
    let progress = |event: ProgressEvent| match event {
        ProgressEvent::StageStarted { stage, files } => {
            done.store(0, Ordering::Relaxed);
            total.store(files as u64, Ordering::Relaxed);
            emitter.emit(step(stage), 0, files as u64, true);
        }
        ProgressEvent::FileDone { stage, .. } => {
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            emitter.emit(step(stage), d, total.load(Ordering::Relaxed), false);
        }
    };
    let analysis = analyze_faces(
        &files,
        state.ffmpeg.as_ref(),
        engine,
        &mut *store,
        &pool,
        &cancel,
        &progress,
    )?;
    let videos = match state.ffmpeg.as_ref().filter(|_| search_videos) {
        Some(ff) => {
            let video_pool = rayon::ThreadPoolBuilder::new()
                .start_handler(|_| dupper_core::storage::background_thread())
                .num_threads(storage::default_video_threads(&root).min(VIDEO_THREADS))
                .build()
                .map_err(|e| Error::Invalid(e.to_string()))?;
            Some(analyze_video_faces(
                &files,
                ff,
                engine,
                &mut *store,
                &video_pool,
                &cancel,
                &progress,
            )?)
        }
        None => None,
    };

    // Without FFmpeg the videos weren't analysed, but what was learnt from them
    // before stays as long as they exist.
    emitter.emit(Step::Grouping, 0, 0, true);
    let clusters = match &remote {
        Some(r) => {
            // The NAS forgets what's gone and regroups in the background.
            r.finish(&Finish {
                root: root.clone(),
                present: files.iter().map(|f| f.path.clone()).collect(),
                faces: true,
                search: false,
            })
            .map_err(|e| Error::Invalid(e.to_string()))?;
            None
        }
        None => {
            let local = local_store.as_mut().expect("opened above");
            let present: HashSet<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
            local.prune(&root, &present)?;
            Some(local.recluster(&ClusterParams::HUMAN, &ClusterParams::ANIME)?)
        }
    };

    let errors: Vec<_> = analysis
        .errors
        .iter()
        .chain(videos.iter().flat_map(|v| &v.errors))
        .collect();
    Ok(FacesSummary {
        root,
        images: analysis.images,
        analyzed: analysis.analyzed,
        cache_hits: analysis.cache_hits,
        faces_found: analysis.faces,
        characters_found: analysis.anime_faces,
        drawn: analysis.drawn,
        videos: files.iter().filter(|f| f.kind == MediaKind::Video).count(),
        videos_analyzed: videos.as_ref().map_or(0, |v| v.analyzed),
        video_faces: videos.as_ref().map_or(0, |v| v.faces),
        videos_searched: videos.is_some(),
        errors: errors.len(),
        first_error: errors.first().map(|e| {
            let path = e
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            format!("{path}: {}", e.message)
        }),
        clusters: clusters.as_ref().map_or(0, |c| c.clusters),
        on_nas: remote.is_some(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
