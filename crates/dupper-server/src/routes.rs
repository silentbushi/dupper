//! The HTTP API. Everything but `/api/hello` and `/api/pair` needs a device token.

use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dupper_core::MediaKind;
use dupper_faces::{FacePage, FaceStore, PersonGroup};
use dupper_remote::api::*;
use dupper_search::{Hit, SearchStore};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::{Shared, TextState, VERSION, dupes, files, ingest};

pub struct ApiError(pub StatusCode, pub String);

impl ApiError {
    pub fn bad(msg: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
    pub fn internal(msg: impl std::fmt::Display) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, msg.to_string())
    }
}

impl From<dupper_core::Error> for ApiError {
    fn from(e: dupper_core::Error) -> Self {
        match e {
            dupper_core::Error::Invalid(m) => Self::bad(m),
            other => Self::internal(other),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, self.1).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// Runs database work off the async threads.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> ApiResult<T> + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(ApiError::internal)?
}

pub fn router(server: Shared) -> Router {
    let protected = Router::new()
        .route("/api/status", get(status))
        .route("/api/pair/code", post(pairing_code))
        .route("/api/devices", get(devices))
        .route("/api/devices/revoke", post(revoke))
        .route("/api/people", post(people))
        .route("/api/people/faces", post(person_faces))
        .route("/api/people/name", post(name_group))
        .route("/api/people/merge", post(merge))
        .route("/api/people/move", post(move_faces))
        .route("/api/people/remove", post(remove_faces))
        .route("/api/people/hide", post(hide))
        .route("/api/people/forget", post(forget))
        .route("/api/faces/{id}/thumb", get(face_thumb))
        .route("/api/search/text", post(search_text))
        .route("/api/search/similar", post(search_similar))
        .route("/api/thumb", get(thumb))
        .route("/api/raw", get(raw))
        .route("/api/import/{db}", post(import).layer(DefaultBodyLimit::disable()))
        .route("/api/ingest/faces/stale", post(ingest::faces_stale))
        .route("/api/ingest/faces", post(ingest::faces_put))
        .route("/api/ingest/search/stale", post(ingest::search_stale))
        .route("/api/ingest/search", post(ingest::search_put))
        .route("/api/ingest/finish", post(ingest::finish))
        .route("/api/rename-paths", post(ingest::rename_paths))
        .route("/api/session", get(dupes::get_session).post(dupes::put_session))
        .route("/api/quarantine", post(dupes::quarantine))
        .route("/api/operations", get(dupes::operations))
        .route("/api/operations/undo", post(dupes::undo))
        .route("/api/operations/purge", post(dupes::purge))
        // Uploads of analyses and scans are larger than the 2 MB default.
        .layer(DefaultBodyLimit::max(512 * 1024 * 1024))
        .route_layer(middleware::from_fn_with_state(server.clone(), require_token));
    Router::new()
        .route("/api/hello", get(hello))
        .route("/api/pair", post(pair))
        .merge(protected)
        .with_state(server)
}

async fn require_token(State(s): State<Shared>, req: Request, next: Next) -> Response {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    let ok = token.is_some_and(|t| !t.is_empty() && s.devices.lock().unwrap().check(&t));
    if !ok {
        return (StatusCode::UNAUTHORIZED, "Este equipo no está emparejado").into_response();
    }
    next.run(req).await
}

async fn hello(State(s): State<Shared>) -> Json<Hello> {
    Json(s.hello.clone())
}

async fn pair(State(s): State<Shared>, Json(req): Json<PairRequest>) -> ApiResult<Json<PairResponse>> {
    let token = s.devices.lock().unwrap().pair(&req.code, &req.device);
    match token {
        Some(token) => {
            println!("  emparejado: {}", req.device);
            Ok(Json(PairResponse { token }))
        }
        None => Err(ApiError(StatusCode::FORBIDDEN, "Código de emparejamiento incorrecto o vencido".into())),
    }
}

async fn pairing_code(State(s): State<Shared>) -> Json<PairingCode> {
    let (code, expires_at) = s.devices.lock().unwrap().one_time_code();
    Json(PairingCode { code, expires_at })
}

async fn devices(State(s): State<Shared>) -> Json<Vec<Device>> {
    Json(s.devices.lock().unwrap().list())
}

#[derive(Deserialize)]
struct DeviceId {
    id: String,
}

async fn revoke(State(s): State<Shared>, Json(req): Json<DeviceId>) -> ApiResult<Json<()>> {
    if s.devices.lock().unwrap().revoke(&req.id) {
        Ok(Json(()))
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, "Ese equipo no está emparejado".into()))
    }
}

async fn status(State(s): State<Shared>) -> ApiResult<Json<Status>> {
    blocking(move || {
        Ok(Json(Status {
            version: VERSION.into(),
            faces: s.faces.lock().unwrap().stats()?,
            search: s.search.lock().unwrap().stats()?,
            text_search: s.text.lock().unwrap().public(),
            task: s.task.lock().unwrap().clone(),
        }))
    })
    .await
}

async fn people(State(s): State<Shared>, Json(q): Json<PeopleQuery>) -> ApiResult<Json<Vec<PersonGroup>>> {
    blocking(move || Ok(Json(s.faces.lock().unwrap().people(q.include_hidden)?))).await
}

async fn person_faces(State(s): State<Shared>, Json(q): Json<FacesQuery>) -> ApiResult<Json<FacePage>> {
    blocking(move || Ok(Json(s.faces.lock().unwrap().faces(q.key, q.media, q.skip, q.limit.min(500))?))).await
}

async fn name_group(State(s): State<Shared>, Json(q): Json<NameGroup>) -> ApiResult<Json<i64>> {
    blocking(move || Ok(Json(s.faces.lock().unwrap().name_group(q.key, &q.name)?))).await
}

async fn merge(State(s): State<Shared>, Json(q): Json<MergeGroup>) -> ApiResult<Json<()>> {
    blocking(move || Ok(Json(s.faces.lock().unwrap().merge(q.from, q.into)?))).await
}

async fn move_faces(State(s): State<Shared>, Json(q): Json<MoveFaces>) -> ApiResult<Json<()>> {
    blocking(move || Ok(Json(s.faces.lock().unwrap().move_faces(&q.faces, q.person)?))).await
}

async fn remove_faces(State(s): State<Shared>, Json(q): Json<FaceIds>) -> ApiResult<Json<()>> {
    blocking(move || Ok(Json(s.faces.lock().unwrap().remove_faces(&q.faces)?))).await
}

async fn hide(State(s): State<Shared>, Json(q): Json<HidePerson>) -> ApiResult<Json<()>> {
    blocking(move || Ok(Json(s.faces.lock().unwrap().set_hidden(q.person, q.hidden)?))).await
}

async fn forget(State(s): State<Shared>, Json(q): Json<PersonId>) -> ApiResult<Json<()>> {
    blocking(move || Ok(Json(s.faces.lock().unwrap().forget_person(q.person)?))).await
}

fn jpeg(bytes: Vec<u8>, max_age: u32) -> Response {
    let mut r = Response::new(Body::from(bytes));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    if let Ok(v) = HeaderValue::from_str(&format!("private, max-age={max_age}")) {
        h.insert(header::CACHE_CONTROL, v);
    }
    r
}

async fn face_thumb(State(s): State<Shared>, Path(id): Path<i64>) -> ApiResult<Response> {
    let thumb = blocking(move || Ok(s.faces.lock().unwrap().thumb(id)?)).await?;
    match thumb {
        // A face ID is never reused, so its picture never changes.
        Some(bytes) => Ok(jpeg(bytes, 31_536_000)),
        None => Err(ApiError(StatusCode::NOT_FOUND, "Esa cara ya no existe".into())),
    }
}

async fn search_text(State(s): State<Shared>, Json(q): Json<TextQuery>) -> ApiResult<Json<Vec<Hit>>> {
    blocking(move || {
        let vector = match &mut *s.text.lock().unwrap() {
            TextState::Ready(encoder) => encoder.embed(&q.query).map_err(ApiError::internal)?,
            TextState::Loading => {
                return Err(ApiError(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "La búsqueda por texto se está preparando en el NAS; prueba en un minuto".into(),
                ));
            }
            TextState::Unavailable(e) => {
                return Err(ApiError(
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("Este NAS no puede buscar por texto: {e}"),
                ));
            }
        };
        Ok(Json(s.search.lock().unwrap().search(&vector, q.media, q.skip, q.limit.min(500))?))
    })
    .await
}

async fn search_similar(State(s): State<Shared>, Json(q): Json<SimilarQuery>) -> ApiResult<Json<Vec<Hit>>> {
    blocking(move || Ok(Json(s.search.lock().unwrap().similar(q.item, q.media, q.skip, q.limit.min(500))?))).await
}

#[derive(Deserialize)]
struct FileQuery {
    path: String,
    ms: Option<u64>,
}

/// The local file of a desktop path, if it's a photo or video of the library.
fn library_file(s: &Shared, desktop: &str) -> ApiResult<PathBuf> {
    let local = s
        .paths
        .to_local(desktop)
        .ok_or_else(|| ApiError(StatusCode::FORBIDDEN, "Esa ruta no es de la biblioteca".into()))?;
    if MediaKind::from_path(&local).is_none() {
        return Err(ApiError(StatusCode::FORBIDDEN, "Solo se sirven fotos y videos".into()));
    }
    Ok(local)
}

async fn thumb(State(s): State<Shared>, Query(q): Query<FileQuery>) -> ApiResult<Response> {
    let local = library_file(&s, &q.path)?;
    let bytes = blocking(move || {
        let path = dupper_media::thumbs::thumbnail_at(&local, s.ffmpeg.as_ref(), &s.thumbs, q.ms)
            .map_err(|e| ApiError(StatusCode::NOT_FOUND, format!("No se pudo generar la vista previa: {e}")))?;
        std::fs::read(path).map_err(ApiError::internal)
    })
    .await?;
    Ok(jpeg(bytes, 86_400))
}

async fn raw(State(s): State<Shared>, Query(q): Query<FileQuery>, headers: HeaderMap) -> ApiResult<Response> {
    let local = library_file(&s, &q.path)?;
    Ok(files::serve(&local, &headers).await)
}

/// Replaces a database with an uploaded SQLite file (moving the desktop's
/// library here). The upload goes to a temporary file first and is checked by
/// opening it, so a broken upload never replaces the library.
async fn import(State(s): State<Shared>, Path(db): Path<String>, body: Body) -> ApiResult<Json<()>> {
    let db = match db.as_str() {
        "faces" => Database::Faces,
        "search" => Database::Search,
        _ => return Err(ApiError::bad("Base de datos desconocida")),
    };
    let final_path = s.data.join(format!("{}.db", db.name()));
    let tmp = s.data.join(format!("{}.upload", db.name()));
    {
        let mut out = tokio::fs::File::create(&tmp).await.map_err(ApiError::internal)?;
        let mut stream = body.into_data_stream();
        use futures_lite::StreamExt;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| ApiError::bad(e.to_string()))?;
            out.write_all(&chunk).await.map_err(ApiError::internal)?;
        }
        out.flush().await.map_err(ApiError::internal)?;
    }
    blocking(move || {
        match db {
            Database::Faces => {
                FaceStore::open(&tmp)?.stats()?;
                let mut guard = s.faces.lock().unwrap();
                // Close the old database before its files go.
                *guard = FaceStore::open_in_memory()?;
                replace_db_file(&tmp, &final_path)?;
                *guard = FaceStore::open(&final_path)?;
                let stats = guard.stats()?;
                println!("  biblioteca de caras importada: {} caras, {} personas", stats.faces, stats.people);
            }
            Database::Search => {
                SearchStore::open(&tmp)?.stats()?;
                let mut guard = s.search.lock().unwrap();
                *guard = SearchStore::open_in_memory()?;
                replace_db_file(&tmp, &final_path)?;
                *guard = SearchStore::open(&final_path)?;
                let stats = guard.stats()?;
                println!("  índice de búsqueda importado: {} fotos, {} videos", stats.photos, stats.videos);
            }
        }
        Ok(Json(()))
    })    .await
}

/// Puts a checked upload in place of a database and its write-ahead log.
fn replace_db_file(upload: &std::path::Path, db: &std::path::Path) -> ApiResult<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut p = db.as_os_str().to_owned();
        p.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
    std::fs::rename(upload, db).map_err(ApiError::internal)
}
