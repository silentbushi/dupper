use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use dupper_core::{OpOutcome, Operation, ScanOptions, storage};
use dupper_dedup::{DupGroup, Rule};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::AppState;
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

#[tauri::command]
pub fn list_operations(state: State<'_, AppState>) -> CmdResult<Vec<Operation>> {
    state
        .journal
        .lock()
        .unwrap()
        .list(100)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn undo_operation(state: State<'_, AppState>, id: i64) -> CmdResult<OpOutcome> {
    state
        .journal
        .lock()
        .unwrap()
        .undo(id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn purge_operation(state: State<'_, AppState>, id: i64) -> CmdResult<OpOutcome> {
    state
        .journal
        .lock()
        .unwrap()
        .purge(id)
        .map_err(|e| e.to_string())
}
