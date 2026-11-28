mod commands;
mod scan_job;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use dupper_core::Journal;
use dupper_media::Ffmpeg;
use tauri::Manager;

use crate::scan_job::Session;

pub struct AppState {
    /// Result of the last completed scan; quarantining files updates it in place.
    session: Mutex<Option<Session>>,
    scanning: AtomicBool,
    cancel: Arc<AtomicBool>,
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running Dupper");
}
