mod commands;
mod rename_job;
mod scan_job;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use dupper_core::{HashCache, Journal};
use dupper_media::Ffmpeg;
use tauri::Manager;

use crate::rename_job::RenameSession;
use crate::scan_job::Session;

pub struct AppState {
    /// Result of the last completed scan; quarantining files updates it in place.
    session: Mutex<Option<Session>>,
    scanning: AtomicBool,
    cancel: Arc<AtomicBool>,
    /// Folder prepared for renaming: its files and their capture dates.
    rename: Mutex<Option<RenameSession>>,
    /// Preparing or applying a rename.
    renaming: AtomicBool,
    rename_cancel: Arc<AtomicBool>,
    journal: Mutex<Journal>,
    /// `None` when FFmpeg isn't installed: similar-video search is unavailable.
    ffmpeg: Option<Ffmpeg>,
    /// Where generated previews are cached.
    thumbs_dir: PathBuf,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let path = Journal::default_path().ok_or("no local data folder")?;
            let journal = Journal::open(&path)?;
            let thumbs_dir = dupper_media::thumbs::default_dir().ok_or("no local data folder")?;
            std::fs::create_dir_all(&thumbs_dir)?;
            // Generated previews are loaded through the asset protocol like any file.
            app.asset_protocol_scope()
                .allow_directory(&thumbs_dir, false)?;
            app.manage(AppState {
                session: Mutex::new(None),
                scanning: AtomicBool::new(false),
                cancel: Arc::new(AtomicBool::new(false)),
                rename: Mutex::new(None),
                renaming: AtomicBool::new(false),
                rename_cancel: Arc::new(AtomicBool::new(false)),
                journal: Mutex::new(journal),
                ffmpeg: Ffmpeg::locate(),
                thumbs_dir,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::check_folder,
            commands::capabilities,
            commands::start_scan,
            commands::cancel_scan,
            commands::get_session,
            commands::auto_select,
            commands::keepers,
            commands::thumbnail,
            commands::quarantine,
            commands::list_operations,
            commands::undo_operation,
            commands::purge_operation,
            commands::rename_prepare,
            commands::rename_cancel,
            commands::rename_status,
            commands::rename_preview,
            commands::rename_apply,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Dupper");
}

/// Keeps everything that refers to files by path in step with files that moved
/// (renamed, or put back by an undo): the duplicate results, the rename session and
/// the hash cache, so renamed videos needn't be fingerprinted again.
pub fn follow_moves(state: &AppState, moved: &[(PathBuf, PathBuf)]) {
    if moved.is_empty() {
        return;
    }
    if let Some(mut cache) = HashCache::default_path().and_then(|p| HashCache::open(&p).ok()) {
        let _ = cache.rename_paths(moved);
    }
    let map: HashMap<&Path, &Path> = moved
        .iter()
        .map(|(from, to)| (from.as_path(), to.as_path()))
        .collect();
    if let Some(session) = state.session.lock().unwrap().as_mut() {
        for f in session.groups.iter_mut().flat_map(|g| g.files.iter_mut()) {
            if let Some(to) = map.get(f.path.as_path()) {
                f.path = to.to_path_buf();
            }
        }
    }
    if let Some(rename) = state.rename.lock().unwrap().as_mut() {
        rename.apply_moves(moved);
    }
}
