//! Duplicates on the server: the desktop's last scan (so the phone can review it)
//! and quarantine, which moves files inside the NAS instead of over the network.
//!
//! The journal keeps paths as this disk sees them; the API speaks desktop paths.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use dupper_core::{FileEntry, OpOutcome, Operation, ScanError};
use dupper_remote::api::{OperationId, QuarantineRequest, ScanSession};

use crate::Shared;
use crate::routes::{ApiError, ApiResult, blocking};

fn session_file(s: &Shared) -> PathBuf {
    s.data.join("session.json")
}

pub fn load_session(data: &Path) -> Option<ScanSession> {
    serde_json::from_slice(&std::fs::read(data.join("session.json")).ok()?).ok()
}

fn save_session(s: &Shared, session: &Option<ScanSession>) -> ApiResult<()> {
    let path = session_file(s);
    match session {
        Some(sess) => {
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec(sess).map_err(ApiError::internal)?).map_err(ApiError::internal)?;
            std::fs::rename(tmp, path).map_err(ApiError::internal)
        }
        None => {
            let _ = std::fs::remove_file(path);
            Ok(())
        }
    }
}

pub async fn put_session(State(s): State<Shared>, Json(session): Json<ScanSession>) -> ApiResult<Json<()>> {
    blocking(move || {
        let mut guard = s.session.lock().unwrap();
        *guard = Some(session);
        save_session(&s, &guard)?;
        Ok(Json(()))
    })
    .await
}

pub async fn get_session(State(s): State<Shared>) -> Json<Option<ScanSession>> {
    Json(s.session.lock().unwrap().clone())
}

fn mtime(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i64)
}

pub async fn quarantine(State(s): State<Shared>, Json(req): Json<QuarantineRequest>) -> ApiResult<Json<OpOutcome>> {
    blocking(move || {
        let mut guard = s.session.lock().unwrap();
        let session = guard
            .as_mut()
            .ok_or_else(|| ApiError(StatusCode::CONFLICT, "No hay un escaneo en el NAS".into()))?;
        let root = s
            .paths
            .to_local(&session.root.to_string_lossy())
            .ok_or_else(|| ApiError::bad("La carpeta del escaneo no está en el NAS"))?;
        // Keeps at least one file per group, like on the desktop.
        let chosen = dupper_dedup::files_to_delete(&session.groups, &req.paths).map_err(ApiError::bad)?;

        let mut local = Vec::new();
        let mut early = OpOutcome::default();
        for f in &chosen {
            let fail = |early: &mut OpOutcome, msg: &str| {
                early.failed.push(ScanError {
                    path: Some(f.path.clone()),
                    message: msg.into(),
                })
            };
            let Some(path) = s.paths.to_local(&f.path.to_string_lossy()) else {
                fail(&mut early, "no está en el NAS");
                continue;
            };
            match std::fs::metadata(&path) {
                // Seen through SMB, times may differ by rounding: the size and a
                // close time say it's the same file.
                Ok(meta) if meta.len() == f.size && (mtime(&meta) - f.mtime).abs() < 2_000_000_000 => {
                    local.push(FileEntry {
                        path,
                        size: f.size,
                        mtime: mtime(&meta),
                        kind: f.kind,
                        video: None,
                        image: None,
                    });
                }
                Ok(_) => fail(&mut early, "cambió desde el escaneo; vuelve a escanear"),
                Err(e) => fail(&mut early, &e.to_string()),
            }
        }
        let mut out = if local.is_empty() {
            OpOutcome::default()
        } else {
            s.journal.lock().unwrap().quarantine(&root, &local)?
        };
        // Back to desktop paths for the client.
        for e in &mut out.failed {
            if let Some(p) = e.path.as_ref().and_then(|p| s.paths.to_desktop(p)) {
                e.path = Some(PathBuf::from(p));
            }
        }
        out.failed.extend(early.failed);
        let moved: HashSet<String> = out
            .moved
            .iter()
            .filter_map(|(from, _)| s.paths.to_desktop(from))
            .collect();
        for g in &mut session.groups {
            g.files.retain(|f| !moved.contains(&*f.path.to_string_lossy()));
            g.refresh();
        }
        session.groups.retain(|g| g.files.len() > 1);
        save_session(&s, &guard)?;
        println!("  cuarentena: {} archivos, {} con error", out.done, out.failed.len());
        Ok(Json(out))
    })
    .await
}

fn desktop_root(s: &Shared, mut op: Operation) -> Operation {
    if let Some(p) = s.paths.to_desktop(&op.root) {
        op.root = PathBuf::from(p);
    }
    op
}

pub async fn operations(State(s): State<Shared>) -> ApiResult<Json<Vec<Operation>>> {
    blocking(move || {
        let ops = s.journal.lock().unwrap().list(100)?;
        Ok(Json(ops.into_iter().map(|op| desktop_root(&s, op)).collect()))
    })
    .await
}

pub async fn undo(State(s): State<Shared>, Json(q): Json<OperationId>) -> ApiResult<Json<OpOutcome>> {
    blocking(move || Ok(Json(s.journal.lock().unwrap().undo(q.id)?))).await
}

pub async fn purge(State(s): State<Shared>, Json(q): Json<OperationId>) -> ApiResult<Json<OpOutcome>> {
    blocking(move || Ok(Json(s.journal.lock().unwrap().purge(q.id)?))).await
}
