mod commands;
mod faces_job;
mod nas;
mod rename_job;
mod scan_job;
mod search_job;
mod settings;
mod throttle;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use dupper_core::{HashCache, Journal};
use dupper_faces::FaceStore;
use dupper_media::Ffmpeg;
use dupper_ml::{FaceEngine, ImageEncoder, TextEncoder};
use dupper_remote::{Remote, SavedServer};
use dupper_search::SearchStore;
use tauri::Manager;
use tauri::http::{Response, header};

use crate::faces_job::FacesSummary;
use crate::rename_job::RenameSession;
use crate::scan_job::Session;
use crate::search_job::SearchSummary;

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
    /// Searching for faces.
    faces_busy: AtomicBool,
    faces_cancel: Arc<AtomicBool>,
    /// Loaded on the first search (takes a few seconds) and kept.
    faces_engine: Mutex<Option<FaceEngine>>,
    /// "GPU (DirectML)" or "CPU", once the engine is loaded.
    faces_provider: Mutex<Option<&'static str>>,
    faces_summary: Mutex<Option<FacesSummary>>,
    /// The UI's connection to the face library; the analysis opens its own.
    faces_db: Mutex<Option<FaceStore>>,
    /// Indexing a folder for search.
    search_busy: AtomicBool,
    search_cancel: Arc<AtomicBool>,
    /// Image encoder for indexing, loaded on the first run and kept.
    search_encoder: Mutex<Option<ImageEncoder>>,
    /// Text encoder for queries, loaded on the first search; separate so searching
    /// works while a folder is being indexed.
    search_text: Mutex<Option<TextEncoder>>,
    search_provider: Mutex<Option<&'static str>>,
    search_summary: Mutex<Option<SearchSummary>>,
    /// The UI's connection to the index (keeps the vectors in memory); indexing
    /// opens its own and drops this one when done.
    search_db: Mutex<Option<SearchStore>>,
    /// The library server on the NAS, when paired.
    nas: Mutex<NasLink>,
}

/// The paired library server and, once reached, a client for it.
#[derive(Default)]
pub struct NasLink {
    pub saved: Option<SavedServer>,
    pub remote: Option<Remote>,
}

impl AppState {
    /// Runs `f` on the face library, opening it on first use.
    pub fn with_faces<T>(
        &self,
        f: impl FnOnce(&mut FaceStore) -> dupper_core::Result<T>,
    ) -> Result<T, String> {
        let mut guard = self.faces_db.lock().unwrap();
        if guard.is_none() {
            let path = FaceStore::default_path().ok_or("sin carpeta de datos local")?;
            *guard = Some(FaceStore::open(&path).map_err(|e| e.to_string())?);
        }
        f(guard.as_mut().expect("opened above")).map_err(|e| e.to_string())
    }

    /// The library server when the library lives there (connecting on first use);
    /// `None` when the library is on this PC.
    pub fn remote(&self) -> Result<Option<Remote>, String> {
        let mut nas = self.nas.lock().unwrap();
        let Some(saved) = nas.saved.as_ref().filter(|s| s.active) else {
            return Ok(None);
        };
        if let Some(r) = &nas.remote {
            return Ok(Some(r.clone()));
        }
        let remote = saved.connect().map_err(|e| e.to_string())?;
        nas.remote = Some(remote.clone());
        Ok(Some(remote))
    }

    /// Runs `f` on the search index, opening it on first use.
    pub fn with_search<T>(
        &self,
        f: impl FnOnce(&mut SearchStore) -> dupper_core::Result<T>,
    ) -> Result<T, String> {
        let mut guard = self.search_db.lock().unwrap();
        if guard.is_none() {
            let path = SearchStore::default_path().ok_or("sin carpeta de datos local")?;
            *guard = Some(SearchStore::open(&path).map_err(|e| e.to_string())?);
        }
        f(guard.as_mut().expect("opened above")).map_err(|e| e.to_string())
    }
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
                faces_busy: AtomicBool::new(false),
                faces_cancel: Arc::new(AtomicBool::new(false)),
                faces_engine: Mutex::new(None),
                faces_provider: Mutex::new(None),
                faces_summary: Mutex::new(None),
                faces_db: Mutex::new(None),
                search_busy: AtomicBool::new(false),
                search_cancel: Arc::new(AtomicBool::new(false)),
                search_encoder: Mutex::new(None),
                search_text: Mutex::new(None),
                search_provider: Mutex::new(None),
                search_summary: Mutex::new(None),
                search_db: Mutex::new(None),
                nas: Mutex::new(NasLink {
                    saved: SavedServer::default_path().and_then(|p| SavedServer::load(&p)),
                    remote: None,
                }),
            });
            Ok(())
        })
        // Face thumbnails, stored in the face library: `face://localhost/<id>`
        // (`http://face.localhost/<id>` on Windows).
        .register_asynchronous_uri_scheme_protocol("face", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let id = request.uri().path().trim_start_matches('/').parse::<i64>();
            tauri::async_runtime::spawn_blocking(move || {
                let state = app.state::<AppState>();
                let thumb = id.ok().and_then(|id| match state.remote() {
                    Ok(Some(r)) => r.face_thumb(id).ok(),
                    _ => state.with_faces(|s| s.thumb(id)).ok().flatten(),
                });
                let response = match thumb {
                    Some(jpeg) => Response::builder()
                        .header(header::CONTENT_TYPE, "image/jpeg")
                        // A face ID is never reused, so its picture never changes.
                        .header(header::CACHE_CONTROL, "max-age=31536000, immutable")
                        .body(jpeg),
                    None => Response::builder().status(404).body(Vec::new()),
                };
                if let Ok(r) = response {
                    responder.respond(r);
                }
            });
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
            commands::faces_status,
            commands::faces_analyze,
            commands::faces_cancel,
            commands::people_list,
            commands::person_faces,
            commands::person_name,
            commands::person_merge,
            commands::person_hide,
            commands::person_forget,
            commands::faces_move,
            commands::faces_remove,
            commands::search_status,
            commands::search_index,
            commands::search_cancel,
            commands::search_text,
            commands::search_similar,
            nas::nas_status,
            nas::nas_pair,
            nas::nas_set_active,
            nas::nas_unpair,
            nas::nas_upload_library,
            nas::nas_devices,
            nas::nas_pairing_code,
            nas::nas_revoke,
            settings::storage_info,
            settings::clear_storage,
            settings::quarantine_expired,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Dupper");
}

/// Keeps everything that refers to files by path in step with files that moved
/// (renamed, or put back by an undo): the duplicate results, the rename session and
/// the hash cache, so renamed videos needn't be fingerprinted again, the face
/// library, so faces and their names stay with their photos, and the search index.
pub fn follow_moves(state: &AppState, moved: &[(PathBuf, PathBuf)]) {
    if moved.is_empty() {
        return;
    }
    if let Some(mut cache) = HashCache::default_path().and_then(|p| HashCache::open(&p).ok()) {
        let _ = cache.rename_paths(moved);
    }
    let _ = state.with_faces(|s| s.rename_paths(moved));
    let _ = state.with_search(|s| s.rename_paths(moved));
    if let Ok(Some(remote)) = state.remote() {
        let _ = remote.rename_paths(moved);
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
