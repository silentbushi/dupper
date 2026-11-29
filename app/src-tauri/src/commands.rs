use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use dupper_core::{OpOutcome, Operation, ScanOptions, storage};
use dupper_dedup::{DupGroup, Rule};
use dupper_rename::RenameOptions;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::AppState;
use crate::rename_job::{self, Filter, Preview, RenameSummary};
use crate::scan_job::{self, Summary};

type CmdResult<T> = Result<T, String>;

#[derive(Serialize)]
pub struct FolderInfo {
    exists: bool,
    network: bool,
}

#[derive(Serialize)]
pub struct SessionView<'a> {
    summary: &'a Summary,
    groups: &'a [DupGroup],
}

#[tauri::command]
pub fn check_folder(path: PathBuf) -> FolderInfo {
    FolderInfo {
        exists: path.is_dir(),
        network: storage::is_network_path(&path),
    }
}

#[derive(Serialize)]
pub struct Capabilities {
    /// Similar-video search needs FFmpeg.
    ffmpeg: bool,
}

#[tauri::command]
pub fn capabilities(state: State<'_, AppState>) -> Capabilities {
    Capabilities {
        ffmpeg: state.ffmpeg.is_some(),
    }
}

#[tauri::command]
pub fn start_scan(
    app: AppHandle,
    state: State<'_, AppState>,
    root: PathBuf,
    images: bool,
    videos: bool,
    similar: bool,
) -> CmdResult<()> {
    let root = std::path::absolute(&root).map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err(format!("No es una carpeta accesible: {}", root.display()));
    }
    if !images && !videos {
        return Err("Elige al menos fotos o videos".into());
    }
    if state.scanning.swap(true, Ordering::SeqCst) {
        return Err("Ya hay un escaneo en curso".into());
    }
    // Lets the webview load previews from the scanned folder (and nothing else).
    if let Err(e) = app.asset_protocol_scope().allow_directory(&root, true) {
        state.scanning.store(false, Ordering::SeqCst);
        return Err(e.to_string());
    }
    state.cancel.store(false, Ordering::SeqCst);
    scan_job::spawn(
        app,
        scan_job::ScanRequest {
            root,
            opts: ScanOptions { images, videos },
            similar,
        },
    );
    Ok(())
}

/// A cached JPEG preview for files the webview can't show (HEIC, RAW, HEVC video).
/// Async so slow decodes over the network don't block other commands.
#[tauri::command]
pub async fn thumbnail(state: State<'_, AppState>, path: PathBuf) -> CmdResult<PathBuf> {
    let dir = state.thumbs_dir.clone();
    let ff = state.ffmpeg.clone();
    tauri::async_runtime::spawn_blocking(move || {
        dupper_media::thumbs::thumbnail(&path, ff.as_ref(), &dir)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn cancel_scan(state: State<'_, AppState>) {
    state.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub fn get_session(state: State<'_, AppState>) -> CmdResult<Option<serde_json::Value>> {
    let session = state.session.lock().unwrap();
    session
        .as_ref()
        .map(|s| {
            serde_json::to_value(SessionView {
                summary: &s.summary,
                groups: &s.groups,
            })
        })
        .transpose()
        .map_err(|e| e.to_string())
}

/// Files to delete so each exact group keeps the best copy according to `rules`.
/// Similar groups are left for manual review.
#[tauri::command]
pub fn auto_select(state: State<'_, AppState>, rules: Vec<Rule>) -> Vec<PathBuf> {
    let session = state.session.lock().unwrap();
    session
        .as_ref()
        .map_or_else(Vec::new, |s| dupper_dedup::auto_select(&s.groups, &rules))
}

/// The recommended file to keep in every group.
#[tauri::command]
pub fn keepers(state: State<'_, AppState>, rules: Vec<Rule>) -> Vec<PathBuf> {
    let session = state.session.lock().unwrap();
    session
        .as_ref()
        .map_or_else(Vec::new, |s| dupper_dedup::keepers(&s.groups, &rules))
}

#[tauri::command]
pub fn quarantine(state: State<'_, AppState>, paths: Vec<PathBuf>) -> CmdResult<OpOutcome> {
    let mut guard = state.session.lock().unwrap();
    let session = guard.as_mut().ok_or("No hay resultados de escaneo")?;
    let files = dupper_dedup::files_to_delete(&session.groups, &paths)?;
    let outcome = state
        .journal
        .lock()
        .unwrap()
        .quarantine(&session.root, &files)
        .map_err(|e| e.to_string())?;

    let failed: HashSet<&Path> = outcome
        .failed
        .iter()
        .filter_map(|e| e.path.as_deref())
        .collect();
    let moved: HashSet<&Path> = files
        .iter()
        .map(|f| f.path.as_path())
        .filter(|p| !failed.contains(p))
        .collect();
    for g in &mut session.groups {
        g.files.retain(|f| !moved.contains(f.path.as_path()));
    }
    session.refresh_totals();
    Ok(outcome)
}

/// Runs `f` on a blocking thread: journal operations over a NAS can take minutes
/// and must not freeze the window.
async fn blocking<T: Send + 'static>(
    app: AppHandle,
    f: impl FnOnce(&AppState) -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(move || f(&app.state::<AppState>()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_operations(app: AppHandle) -> CmdResult<Vec<Operation>> {
    blocking(app, |state| {
        state
            .journal
            .lock()
            .unwrap()
            .list(100)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn undo_operation(app: AppHandle, id: i64) -> CmdResult<OpOutcome> {
    blocking(app, move |state| {
        let outcome = state
            .journal
            .lock()
            .unwrap()
            .undo(id)
            .map_err(|e| e.to_string())?;
        crate::follow_moves(state, &outcome.moved);
        Ok(outcome)
    })
    .await
}

#[tauri::command]
pub async fn purge_operation(app: AppHandle, id: i64) -> CmdResult<OpOutcome> {
    blocking(app, move |state| {
        state
            .journal
            .lock()
            .unwrap()
            .purge(id)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub fn rename_prepare(
    app: AppHandle,
    state: State<'_, AppState>,
    root: PathBuf,
    images: bool,
    videos: bool,
) -> CmdResult<()> {
    let root = std::path::absolute(&root).map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err(format!("No es una carpeta accesible: {}", root.display()));
    }
    if !images && !videos {
        return Err("Elige al menos fotos o videos".into());
    }
    if state.renaming.swap(true, Ordering::SeqCst) {
        return Err("Ya hay un renombrado en curso".into());
    }
    state.rename_cancel.store(false, Ordering::SeqCst);
    rename_job::spawn_prepare(app, root, ScanOptions { images, videos });
    Ok(())
}

#[tauri::command]
pub fn rename_cancel(state: State<'_, AppState>) {
    state.rename_cancel.store(true, Ordering::SeqCst);
}

#[derive(Serialize)]
pub struct RenameStatus {
    summary: Option<RenameSummary>,
    busy: bool,
}

#[tauri::command]
pub fn rename_status(state: State<'_, AppState>) -> RenameStatus {
    RenameStatus {
        summary: state
            .rename
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.summary.clone()),
        busy: state.renaming.load(Ordering::SeqCst),
    }
}

/// The plan for `options`: totals plus up to `limit` rows matching `filter`.
#[tauri::command]
pub async fn rename_preview(
    app: AppHandle,
    options: RenameOptions,
    filter: Filter,
    limit: usize,
) -> CmdResult<Preview> {
    blocking(app, move |state| {
        let mut guard = state.rename.lock().unwrap();
        let session = guard.as_mut().ok_or("Primero analiza una carpeta")?;
        let plan = session.plan(&options)?;
        Ok(rename_job::preview(&plan, &session.root, filter, limit))
    })
    .await
}

/// Starts renaming per `options`; returns how many files will move. Progress and the
/// outcome arrive as events.
#[tauri::command]
pub async fn rename_apply(app: AppHandle, options: RenameOptions) -> CmdResult<usize> {
    let handle = app.clone();
    blocking(app, move |state| {
        if state.renaming.swap(true, Ordering::SeqCst) {
            return Err("Ya hay un renombrado en curso".into());
        }
        let planned = {
            let mut guard = state.rename.lock().unwrap();
            guard
                .as_mut()
                .ok_or_else(|| "Primero analiza una carpeta".to_string())
                .and_then(|s| Ok((s.root.clone(), s.plan(&options)?)))
        };
        let (root, plan) = match planned {
            Ok(p) if !p.1.moves().is_empty() => p,
            Ok(_) => {
                state.renaming.store(false, Ordering::SeqCst);
                return Err("No hay nada que renombrar".into());
            }
            Err(e) => {
                state.renaming.store(false, Ordering::SeqCst);
                return Err(e);
            }
        };
        let count = plan.moves().len();
        state.rename_cancel.store(false, Ordering::SeqCst);
        rename_job::spawn_apply(handle, root, plan);
        Ok(count)
    })
    .await
}
