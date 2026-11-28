mod commands;
mod scan_job;

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use dupper_core::Journal;
use tauri::Manager;

use crate::scan_job::Session;

pub struct AppState {
    /// Result of the last completed scan; quarantining files updates it in place.
    session: Mutex<Option<Session>>,
    scanning: AtomicBool,
    cancel: Arc<AtomicBool>,
    journal: Mutex<Journal>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let path = Journal::default_path().ok_or("no local data folder")?;
            let journal = Journal::open(&path)?;
            app.manage(AppState {
                session: Mutex::new(None),
                scanning: AtomicBool::new(false),
                cancel: Arc::new(AtomicBool::new(false)),
                journal: Mutex::new(journal),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::check_folder,
            commands::start_scan,
            commands::cancel_scan,
            commands::get_session,
            commands::auto_select,
            commands::quarantine,
            commands::list_operations,
            commands::undo_operation,
            commands::purge_operation,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Dupper");
}
