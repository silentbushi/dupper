//! Dupper on the phone: browses and edits the library kept by `dupper-server` on
//! the NAS (at home or through Tailscale, PC on or off).
//!
//! Everything goes through the server with this device's token and the pinned
//! certificate. Pictures and videos reach the webview through the `dupper://`
//! protocol, which fetches them from the server (videos in `Range` pieces).

use std::path::PathBuf;
use std::sync::Mutex;

use dupper_core::{OpOutcome, Operation};
use dupper_faces::{FacePage, GroupKey, MediaFilter, PersonGroup};
use dupper_remote::api::{ScanSession, Status};
use dupper_remote::{Remote, SavedServer};
use dupper_search::{Hit, Media};
use serde::Serialize;
use tauri::http::{Response, StatusCode, header};
use tauri::{AppHandle, Manager, State};

/// Video pieces fetched per request: enough to play smoothly, small enough that
/// seeking answers fast over Tailscale.
const VIDEO_PIECE: u64 = 2 * 1024 * 1024;

#[derive(Default)]
struct Link {
    saved: Option<SavedServer>,
    remote: Option<Remote>,
}

struct AppState {
    file: PathBuf,
    link: Mutex<Link>,
}

type CmdResult<T> = Result<T, String>;

impl AppState {
    fn remote(&self) -> CmdResult<Remote> {
        let mut link = self.link.lock().unwrap();
        if let Some(r) = &link.remote {
            return Ok(r.clone());
        }
        let saved = link.saved.as_ref().ok_or("Este teléfono no está emparejado")?;
        let remote = saved.connect().map_err(|e| e.to_string())?;
        link.remote = Some(remote.clone());
        Ok(remote)
    }

    /// After a network change the cached address may not answer: retry from scratch.
    fn reconnect(&self) {
        self.link.lock().unwrap().remote = None;
    }
}

/// Runs `f` with the server on a blocking thread, reconnecting once if the
/// cached address stopped answering (moved from Wi-Fi to Tailscale…).
async fn with_remote<T: Send + 'static>(
    app: AppHandle,
    f: impl Fn(&Remote) -> Result<T, dupper_remote::RemoteError> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let remote = state.remote()?;
        match f(&remote) {
            Err(dupper_remote::RemoteError::Unreachable(_)) => {
                state.reconnect();
                f(&state.remote()?).map_err(|e| e.to_string())
            }
            other => other.map_err(|e| e.to_string()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct Connection {
    paired: bool,
    urls: Vec<String>,
    connected: bool,
    /// Which address answered.
    via: Option<String>,
    error: Option<String>,
    server: Option<Status>,
}

#[tauri::command]
async fn connection(app: AppHandle) -> CmdResult<Connection> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let saved = state.link.lock().unwrap().saved.clone();
        let Some(saved) = saved else {
            return Ok(Connection {
                paired: false,
                urls: Vec::new(),
                connected: false,
                via: None,
                error: None,
                server: None,
            });
        };
        state.reconnect();
        let result = state.remote().and_then(|r| {
            let status = r.status().map_err(|e| e.to_string())?;
            Ok((r.base().to_string(), status))
        });
        Ok(match result {
            Ok((via, server)) => Connection {
                paired: true,
                urls: saved.urls,
                connected: true,
                via: Some(via),
                error: None,
                server: Some(server),
            },
            Err(e) => Connection {
                paired: true,
                urls: saved.urls,
                connected: false,
                via: None,
                error: Some(e),
                server: None,
            },
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Pairs with the server at the first of `urls` using a code from the PC (or the
/// server's log); the other addresses are tried when it doesn't answer.
#[tauri::command]
async fn pair(app: AppHandle, urls: Vec<String>, code: String) -> CmdResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let urls: Vec<String> = urls
            .iter()
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty())
            .collect();
        let mut last = String::from("Escribe la dirección del NAS");
        for url in &urls {
            match Remote::pair(url, &code, "Teléfono") {
                Ok((remote, pair, hello)) => {
                    let saved = SavedServer {
                        urls: urls.clone(),
                        token: pair.token,
                        cert_pem: hello.cert_pem,
                        fingerprint: hello.fingerprint,
                        active: true,
                    };
                    saved.save(&state.file).map_err(|e| e.to_string())?;
                    *state.link.lock().unwrap() = Link {
                        saved: Some(saved),
                        remote: Some(remote),
                    };
                    return Ok(());
                }
                // A wrong code won't work at another address either.
                Err(e @ dupper_remote::RemoteError::Server { .. }) => return Err(e.to_string()),
                Err(e) => last = e.to_string(),
            }
        }
        Err(last)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn unpair(state: State<'_, AppState>) {
    let _ = std::fs::remove_file(&state.file);
    *state.link.lock().unwrap() = Link::default();
}

#[tauri::command]
async fn people(app: AppHandle, include_hidden: bool) -> CmdResult<Vec<PersonGroup>> {
    with_remote(app, move |r| r.people(include_hidden)).await
}

#[tauri::command]
async fn person_faces(app: AppHandle, key: GroupKey, media: MediaFilter, skip: usize, limit: usize) -> CmdResult<FacePage> {
    with_remote(app, move |r| r.faces(key, media, skip, limit)).await
}

#[tauri::command]
async fn person_name(app: AppHandle, key: GroupKey, name: String) -> CmdResult<i64> {
    with_remote(app, move |r| r.name_group(key, &name)).await
}

#[tauri::command]
async fn person_merge(app: AppHandle, from: GroupKey, into: i64) -> CmdResult<()> {
    with_remote(app, move |r| r.merge(from, into)).await
}

#[tauri::command]
async fn person_hide(app: AppHandle, person: i64, hidden: bool) -> CmdResult<()> {
    with_remote(app, move |r| r.set_hidden(person, hidden)).await
}

#[tauri::command]
async fn person_forget(app: AppHandle, person: i64) -> CmdResult<()> {
    with_remote(app, move |r| r.forget_person(person)).await
}

#[tauri::command]
async fn faces_move(app: AppHandle, faces: Vec<i64>, person: i64) -> CmdResult<()> {
    with_remote(app, move |r| r.move_faces(&faces, person)).await
}

#[tauri::command]
async fn faces_remove(app: AppHandle, faces: Vec<i64>) -> CmdResult<()> {
    with_remote(app, move |r| r.remove_faces(&faces)).await
}

#[tauri::command]
async fn search_text(app: AppHandle, query: String, media: Media, skip: usize, limit: usize) -> CmdResult<Vec<Hit>> {
    with_remote(app, move |r| r.search_text(&query, media, skip, limit)).await
}

#[tauri::command]
async fn search_similar(app: AppHandle, item: i64, media: Media, skip: usize, limit: usize) -> CmdResult<Vec<Hit>> {
    with_remote(app, move |r| r.search_similar(item, media, skip, limit)).await
}

#[tauri::command]
async fn session(app: AppHandle) -> CmdResult<Option<ScanSession>> {
    with_remote(app, |r| r.session()).await
}

#[tauri::command]
async fn quarantine(app: AppHandle, paths: Vec<PathBuf>) -> CmdResult<OpOutcome> {
    with_remote(app, move |r| r.quarantine(&paths)).await
}

#[tauri::command]
async fn operations(app: AppHandle) -> CmdResult<Vec<Operation>> {
    with_remote(app, |r| r.operations()).await
}

#[tauri::command]
async fn undo(app: AppHandle, id: i64) -> CmdResult<OpOutcome> {
    with_remote(app, move |r| r.undo(id)).await
}

#[tauri::command]
async fn purge(app: AppHandle, id: i64) -> CmdResult<OpOutcome> {
    with_remote(app, move |r| r.purge(id)).await
}

fn mime_of(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "heic" | "heif" => "image/heic",
        "avif" => "image/avif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

/// Brings a photo or video from the NAS to the phone: saved to the gallery
/// (`share` false) or offered to another app.
#[tauri::command]
async fn export_file(app: AppHandle, path: String, share: bool) -> CmdResult<()> {
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("export");
    let name = path.rsplit(['\\', '/']).next().unwrap_or("archivo").to_string();
    let local = cache.join(&name);
    let (target, local_dl) = (format!("/api/raw?{}", dupper_remote::api::file_query(&path, None)), local.clone());
    with_remote(app.clone(), move |r| {
        std::fs::create_dir_all(local_dl.parent().expect("has a parent"))
            .map_err(|e| dupper_remote::RemoteError::Invalid(e.to_string()))?;
        let mut file = std::fs::File::create(&local_dl).map_err(|e| dupper_remote::RemoteError::Invalid(e.to_string()))?;
        r.download(&target, &mut file)
    })
    .await?;
    #[cfg(target_os = "android")]
    {
        let handle = app.state::<MediaHandle>();
        let args = serde_json::json!({ "path": local.to_string_lossy(), "name": name, "mime": mime_of(&path) });
        let command = if share { "share" } else { "saveToGallery" };
        handle
            .0
            .run_mobile_plugin::<serde_json::Value>(command, args)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (share, mime_of(&path));
        Err(format!("Guardado en {}", local.display()))
    }
}

/// Calls the Kotlin side (MediaPlugin.kt) on a blocking thread: it may wait for
/// the user (permission dialogs, the trash confirmation).
async fn phone(app: AppHandle, command: &'static str, args: serde_json::Value) -> CmdResult<serde_json::Value> {
    #[cfg(target_os = "android")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            app.state::<MediaHandle>()
                .0
                .run_mobile_plugin::<serde_json::Value>(command, args)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, command, args);
        Err("Solo en el teléfono".into())
    }
}

/// The phone's photos and videos: `{ items: [{ id, video, name, size, date, width,
/// height, album, mime }] }`.
#[tauri::command]
async fn phone_media(app: AppHandle) -> CmdResult<serde_json::Value> {
    phone(app, "listMedia", serde_json::json!({})).await
}

/// SHA-256 of each item (`{ id, video }`), "" where unreadable.
#[tauri::command]
async fn phone_hashes(app: AppHandle, items: serde_json::Value) -> CmdResult<serde_json::Value> {
    phone(app, "hashFiles", serde_json::json!({ "items": items })).await
}

/// 64-bit difference hashes of photos, as hex.
#[tauri::command]
async fn phone_image_hashes(app: AppHandle, items: serde_json::Value) -> CmdResult<serde_json::Value> {
    phone(app, "imageHashes", serde_json::json!({ "items": items })).await
}

/// Moves items to Android's trash after the system's confirmation: `{ done }`.
#[tauri::command]
async fn phone_trash(app: AppHandle, items: serde_json::Value) -> CmdResult<serde_json::Value> {
    phone(app, "trash", serde_json::json!({ "items": items })).await
}

#[tauri::command]
async fn phone_open(app: AppHandle, id: i64, video: bool) -> CmdResult<serde_json::Value> {
    phone(app, "open", serde_json::json!({ "id": id, "video": video })).await
}

/// A preview of one of the phone's photos or videos (`phone/i123`, `phone/v45`).
#[cfg(target_os = "android")]
fn phone_thumb(app: &AppHandle, item: &str, size: u32) -> Result<Vec<u8>, String> {
    let video = item.starts_with('v');
    let id: i64 = item[1..].parse().map_err(|_| "id inválido".to_string())?;
    let out = app
        .state::<MediaHandle>()
        .0
        .run_mobile_plugin::<serde_json::Value>("thumbnail", serde_json::json!({ "id": id, "video": video, "size": size }))
        .map_err(|e| e.to_string())?;
    let path = out["path"].as_str().ok_or("sin vista previa")?;
    std::fs::read(path).map_err(|e| e.to_string())
}

/// The Kotlin side (MediaPlugin.kt): gallery and share sheet.
#[cfg(target_os = "android")]
struct MediaHandle(tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg(target_os = "android")]
fn media_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("media")
        .setup(|app, api| {
            let handle = api.register_android_plugin("com.dupper.mobile", "MediaPlugin")?;
            app.manage(MediaHandle(handle));
            Ok(())
        })
        .build()
}

/// `face/<id>`, `thumb?…` and `raw?…` from the server. `raw` asks for at most
/// [`VIDEO_PIECE`] at a time so a video starts and seeks without downloading it.
fn media(app: &AppHandle, uri: &tauri::http::Uri, range: Option<&str>) -> Result<Response<Vec<u8>>, String> {
    let state = app.state::<AppState>();
    let path = uri.path().trim_start_matches('/');
    let query = uri.query().unwrap_or_default();
    let (target, range) = match path {
        "thumb" => (format!("/api/thumb?{query}"), None),
        // A whole photo for the viewer.
        "file" => (format!("/api/raw?{query}"), None),
        "raw" => {
            let start = range
                .and_then(|r| r.strip_prefix("bytes="))
                .and_then(|r| r.split('-').next())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let end = range
                .and_then(|r| r.strip_prefix("bytes="))
                .and_then(|r| r.split('-').nth(1))
                .and_then(|s| s.parse::<u64>().ok())
                .map_or(start + VIDEO_PIECE - 1, |e| e.min(start + VIDEO_PIECE - 1));
            (format!("/api/raw?{query}"), Some(format!("bytes={start}-{end}")))
        }
        p if p.starts_with("face/") => (format!("/api/faces/{}/thumb", &p[5..]), None),
        #[cfg(target_os = "android")]
        p if p.starts_with("phone/") => {
            let size = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("s="))
                .and_then(|s| s.parse().ok())
                .unwrap_or(256u32)
                .clamp(64, 2048);
            let body = phone_thumb(app, &p[6..], size)?;
            return Response::builder()
                .header(header::CONTENT_TYPE, "image/jpeg")
                .header(header::CACHE_CONTROL, "private, max-age=86400")
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(body)
                .map_err(|e| e.to_string());
        }
        _ => return Err("ruta desconocida".into()),
    };
    let fetch = |r: &Remote| r.get_bytes(&target, range.as_deref());
    let remote = state.remote()?;
    let (status, content_type, content_range, body) = match fetch(&remote) {
        Err(dupper_remote::RemoteError::Unreachable(_)) => {
            state.reconnect();
            fetch(&state.remote()?)
        }
        other => other,
    }
    .map_err(|e| e.to_string())?;
    let mut builder = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, max-age=86400")
        // The page (tauri.localhost) fetches these too, not only <img>/<video>.
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "Content-Range, Content-Length");
    if let Some(cr) = content_range {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }
    builder.body(body).map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "android")]
    let builder = builder.plugin(media_plugin());
    builder
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let file = dir.join("nas.json");
            app.manage(AppState {
                link: Mutex::new(Link {
                    saved: SavedServer::load(&file),
                    remote: None,
                }),
                file,
            });
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("dupper", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            if request.method() == tauri::http::Method::OPTIONS {
                // CORS preflight of a fetch with a Range header.
                let response = Response::builder()
                    .status(StatusCode::NO_CONTENT)
                    .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                    .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range")
                    .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET")
                    .body(Vec::new())
                    .expect("static response");
                responder.respond(response);
                return;
            }
            let uri = request.uri().clone();
            let range = request
                .headers()
                .get(header::RANGE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            tauri::async_runtime::spawn_blocking(move || {
                let response = media(&app, &uri, range.as_deref()).unwrap_or_else(|e| {
                    Response::builder()
                        .status(StatusCode::BAD_GATEWAY)
                        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                        .body(format!("{e} ({uri})").into_bytes())
                        .expect("static response")
                });
                responder.respond(response);
            });
        })
        .invoke_handler(tauri::generate_handler![
            connection,
            pair,
            unpair,
            people,
            person_faces,
            person_name,
            person_merge,
            person_hide,
            person_forget,
            faces_move,
            faces_remove,
            search_text,
            search_similar,
            session,
            quarantine,
            operations,
            undo,
            purge,
            export_file,
            phone_media,
            phone_hashes,
            phone_image_hashes,
            phone_trash,
            phone_open,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Dupper");
}
