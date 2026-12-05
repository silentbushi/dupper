use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use dupper_core::{OpOutcome, Operation, ScanOptions, storage};
use dupper_dedup::{DupGroup, Rule};
use dupper_rename::RenameOptions;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::AppState;
use crate::faces_job::{self, FacesSummary};
use crate::rename_job::{self, Filter, Preview, RenameSummary};
use crate::scan_job::{self, Summary};
use crate::search_job::{self, SearchSummary};
use dupper_ml::TextEncoder;
use dupper_search::{Hit, Media, SearchStats};
use dupper_faces::{FacePage, GroupKey, LibraryStats, MediaFilter, PersonGroup};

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
pub async fn thumbnail(
    state: State<'_, AppState>,
    path: PathBuf,
    ms: Option<u64>,
) -> CmdResult<PathBuf> {
    let dir = state.thumbs_dir.clone();
    let ff = state.ffmpeg.clone();
    tauri::async_runtime::spawn_blocking(move || {
        dupper_media::thumbs::thumbnail_at(&path, ff.as_ref(), &dir, ms)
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
    // With the library on the NAS, files move inside it (no copying over the
    // network) and the history lives there; if the NAS doesn't have this scan,
    // they move from here as before.
    let on_nas = match state.remote() {
        Ok(Some(r)) => match r.quarantine(&paths) {
            Ok(outcome) => Some(outcome),
            Err(dupper_remote::RemoteError::Server { status: 409, .. }) => None,
            Err(e) => return Err(e.to_string()),
        },
        _ => None,
    };
    let outcome = match on_nas {
        Some(outcome) => outcome,
        None => state
            .journal
            .lock()
            .unwrap()
            .quarantine(&session.root, &files)
            .map_err(|e| e.to_string())?,
    };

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
pub(crate) async fn blocking<T: Send + 'static>(
    app: AppHandle,
    f: impl FnOnce(&AppState) -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(move || f(&app.state::<AppState>()))
        .await
        .map_err(|e| e.to_string())?
}

/// Where an operation's history lives.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OpSource {
    #[default]
    Pc,
    Nas,
}

#[derive(Serialize)]
pub struct OperationView {
    #[serde(flatten)]
    op: Operation,
    source: OpSource,
}

/// This PC's operations and, with the library on the NAS, the NAS's quarantines,
/// newest first.
#[tauri::command]
pub async fn list_operations(app: AppHandle) -> CmdResult<Vec<OperationView>> {
    blocking(app, |state| {
        let mut ops: Vec<OperationView> = state
            .journal
            .lock()
            .unwrap()
            .list(100)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|op| OperationView { op, source: OpSource::Pc })
            .collect();
        if let Ok(Some(r)) = state.remote()
            && let Ok(remote_ops) = r.operations()
        {
            ops.extend(remote_ops.into_iter().map(|op| OperationView { op, source: OpSource::Nas }));
        }
        ops.sort_by_key(|o| std::cmp::Reverse(o.op.created_at));
        Ok(ops)
    })
    .await
}

fn nas(state: &AppState) -> CmdResult<dupper_remote::Remote> {
    state.remote()?.ok_or_else(|| "Este PC no está usando la biblioteca del NAS".to_string())
}

#[tauri::command]
pub async fn undo_operation(app: AppHandle, id: i64, source: Option<OpSource>) -> CmdResult<OpOutcome> {
    blocking(app, move |state| {
        if source == Some(OpSource::Nas) {
            return nas(state)?.undo(id).map_err(|e| e.to_string());
        }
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
pub async fn purge_operation(app: AppHandle, id: i64, source: Option<OpSource>) -> CmdResult<OpOutcome> {
    blocking(app, move |state| {
        if source == Some(OpSource::Nas) {
            return nas(state)?.purge(id).map_err(|e| e.to_string());
        }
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

#[derive(Serialize)]
pub struct FacesStatus {
    /// The face models are downloaded.
    models: bool,
    /// Where inference runs, once loaded: "GPU (DirectML)" or "CPU".
    provider: Option<&'static str>,
    busy: bool,
    library: LibraryStats,
    /// The last search in this session.
    summary: Option<FacesSummary>,
}

#[tauri::command]
pub async fn faces_status(app: AppHandle) -> CmdResult<FacesStatus> {
    blocking(app, |state| {
        Ok(FacesStatus {
            models: dupper_ml::models::default_dir()
                .and_then(|d| dupper_ml::models::locate(&d))
                .is_some(),
            provider: *state.faces_provider.lock().unwrap(),
            busy: state.faces_busy.load(Ordering::SeqCst),
            library: match state.remote()? {
                Some(r) => r.status().map_err(|e| e.to_string())?.faces,
                None => state.with_faces(|s| s.stats())?,
            },
            summary: state.faces_summary.lock().unwrap().clone(),
        })
    })
    .await
}

/// Starts looking for faces in the photos (and, with `videos`, the videos) of `root`; progress and the result arrive
/// as events.
#[tauri::command]
pub fn faces_analyze(
    app: AppHandle,
    state: State<'_, AppState>,
    root: PathBuf,
    videos: Option<bool>,
) -> CmdResult<()> {
    let root = std::path::absolute(&root).map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err(format!("No es una carpeta accesible: {}", root.display()));
    }
    if state.faces_busy.swap(true, Ordering::SeqCst) {
        return Err("Ya hay una búsqueda de caras en curso".into());
    }
    // Lets the webview show the photos the faces come from.
    if let Err(e) = app.asset_protocol_scope().allow_directory(&root, true) {
        state.faces_busy.store(false, Ordering::SeqCst);
        return Err(e.to_string());
    }
    state.faces_cancel.store(false, Ordering::SeqCst);
    faces_job::spawn(app, root, videos.unwrap_or(true));
    Ok(())
}

#[tauri::command]
pub fn faces_cancel(state: State<'_, AppState>) {
    state.faces_cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub async fn people_list(app: AppHandle, include_hidden: bool) -> CmdResult<Vec<PersonGroup>> {
    blocking(app, move |state| match state.remote()? {
        Some(r) => r.people(include_hidden).map_err(|e| e.to_string()),
        None => state.with_faces(|s| s.people(include_hidden)),
    })
    .await
}

#[tauri::command]
pub async fn person_faces(
    app: AppHandle,
    key: GroupKey,
    media: Option<MediaFilter>,
    offset: usize,
    limit: usize,
) -> CmdResult<FacePage> {
    let handle = app.clone();
    blocking(app, move |state| {
        let media = media.unwrap_or_default();
        let page = match state.remote()? {
            Some(r) => r.faces(key, media, offset, limit).map_err(|e| e.to_string())?,
            None => state.with_faces(|s| s.faces(key, media, offset, limit))?,
        };
        // Photos from folders analysed in an earlier session must be viewable too.
        let dirs: HashSet<&Path> = page.faces.iter().filter_map(|f| f.path.parent()).collect();
        let scope = handle.asset_protocol_scope();
        for dir in dirs {
            let _ = scope.allow_directory(dir, false);
        }
        Ok(page)
    })
    .await
}

/// Names a group (or renames a person); a name already in use merges both.
#[tauri::command]
pub async fn person_name(app: AppHandle, key: GroupKey, name: String) -> CmdResult<i64> {
    blocking(app, move |state| match state.remote()? {
        Some(r) => r.name_group(key, &name).map_err(|e| e.to_string()),
        None => state.with_faces(|s| s.name_group(key, &name)),
    })
    .await
}

#[tauri::command]
pub async fn person_merge(app: AppHandle, from: GroupKey, into: i64) -> CmdResult<()> {
    blocking(app, move |state| match state.remote()? {
        Some(r) => r.merge(from, into).map_err(|e| e.to_string()),
        None => state.with_faces(|s| s.merge(from, into)),
    })
    .await
}

#[tauri::command]
pub async fn person_hide(app: AppHandle, person: i64, hidden: bool) -> CmdResult<()> {
    blocking(app, move |state| match state.remote()? {
        Some(r) => r.set_hidden(person, hidden).map_err(|e| e.to_string()),
        None => state.with_faces(|s| s.set_hidden(person, hidden)),
    })
    .await
}

#[tauri::command]
pub async fn person_forget(app: AppHandle, person: i64) -> CmdResult<()> {
    blocking(app, move |state| match state.remote()? {
        Some(r) => r.forget_person(person).map_err(|e| e.to_string()),
        None => state.with_faces(|s| s.forget_person(person)),
    })
    .await
}

#[tauri::command]
pub async fn faces_move(app: AppHandle, faces: Vec<i64>, person: i64) -> CmdResult<()> {
    blocking(app, move |state| match state.remote()? {
        Some(r) => r.move_faces(&faces, person).map_err(|e| e.to_string()),
        None => state.with_faces(|s| s.move_faces(&faces, person)),
    })
    .await
}

/// "Not this person": the faces leave every group.
#[tauri::command]
pub async fn faces_remove(app: AppHandle, faces: Vec<i64>) -> CmdResult<()> {
    blocking(app, move |state| match state.remote()? {
        Some(r) => r.remove_faces(&faces).map_err(|e| e.to_string()),
        None => state.with_faces(|s| s.remove_faces(&faces)),
    })
    .await
}

#[derive(Serialize)]
pub struct SearchStatus {
    /// The search models are downloaded.
    models: bool,
    /// "GPU (DirectML)" or "CPU", once the image encoder is loaded.
    provider: Option<&'static str>,
    busy: bool,
    /// Videos can be indexed (FFmpeg is installed).
    ffmpeg: bool,
    index: SearchStats,
    summary: Option<SearchSummary>,
}

#[tauri::command]
pub async fn search_status(app: AppHandle) -> CmdResult<SearchStatus> {
    blocking(app, |state| {
        let models = dupper_ml::models::default_dir()
            .is_some_and(|d| dupper_ml::models::locate_search(&d).is_some());
        Ok(SearchStatus {
            models,
            provider: *state.search_provider.lock().unwrap(),
            busy: state.search_busy.load(Ordering::SeqCst),
            ffmpeg: state.ffmpeg.is_some(),
            index: match state.remote()? {
                Some(r) => r.status().map_err(|e| e.to_string())?.search,
                None => state.with_search(|s| s.stats())?,
            },
            summary: state.search_summary.lock().unwrap().clone(),
        })
    })
    .await
}

/// Starts indexing the photos and videos of `root` for search; progress and the
/// result arrive as events.
#[tauri::command]
pub fn search_index(app: AppHandle, state: State<'_, AppState>, root: PathBuf) -> CmdResult<()> {
    let root = std::path::absolute(&root).map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err(format!("No es una carpeta accesible: {}", root.display()));
    }
    if state.search_busy.swap(true, Ordering::SeqCst) {
        return Err("Ya se está preparando una carpeta".into());
    }
    if let Err(e) = app.asset_protocol_scope().allow_directory(&root, true) {
        state.search_busy.store(false, Ordering::SeqCst);
        return Err(e.to_string());
    }
    state.search_cancel.store(false, Ordering::SeqCst);
    search_job::spawn(app, root);
    Ok(())
}

#[tauri::command]
pub fn search_cancel(state: State<'_, AppState>) {
    state.search_cancel.store(true, Ordering::SeqCst);
}

/// Lets the webview show the files of a page of results.
fn allow_hits(app: &AppHandle, hits: &[Hit]) {
    let dirs: HashSet<&Path> = hits.iter().filter_map(|h| h.path.parent()).collect();
    let scope = app.asset_protocol_scope();
    for dir in dirs {
        let _ = scope.allow_directory(dir, false);
    }
}

/// Photos and videos that match a description, best first.
#[tauri::command]
pub async fn search_text(
    app: AppHandle,
    query: String,
    media: Option<Media>,
    skip: usize,
    limit: usize,
) -> CmdResult<Vec<Hit>> {
    let handle = app.clone();
    blocking(app, move |state| {
        if let Some(r) = state.remote()? {
            let hits = r
                .search_text(&query, media.unwrap_or_default(), skip, limit)
                .map_err(|e| e.to_string())?;
            allow_hits(&handle, &hits);
            return Ok(hits);
        }
        let vector = {
            let mut encoder = state.search_text.lock().unwrap();
            if encoder.is_none() {
                let models = dupper_ml::models::default_dir()
                    .and_then(|d| dupper_ml::models::locate_search(&d))
                    .ok_or("Primero prepara una carpeta para buscar")?;
                *encoder = Some(TextEncoder::load(&models)?);
            }
            encoder.as_mut().expect("loaded above").embed(&query)?
        };
        let hits = state.with_search(|s| s.search(&vector, media.unwrap_or_default(), skip, limit))?;
        allow_hits(&handle, &hits);
        Ok(hits)
    })
    .await
}

/// Photos and videos that look like the photo or frame `item`.
#[tauri::command]
pub async fn search_similar(
    app: AppHandle,
    item: i64,
    media: Option<Media>,
    skip: usize,
    limit: usize,
) -> CmdResult<Vec<Hit>> {
    let handle = app.clone();
    blocking(app, move |state| {
        let media = media.unwrap_or_default();
        let hits = match state.remote()? {
            Some(r) => r.search_similar(item, media, skip, limit).map_err(|e| e.to_string())?,
            None => state.with_search(|s| s.similar(item, media, skip, limit))?,
        };
        allow_hits(&handle, &hits);
        Ok(hits)
    })
    .await
}
