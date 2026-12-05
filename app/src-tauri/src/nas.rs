//! Settings › Biblioteca en el NAS: pairing with the library server, switching the
//! library between this PC and the NAS, and moving the local library there.

use std::path::{Path, PathBuf};

use dupper_remote::api::{Database, Device, PairingCode, Status};
use dupper_remote::{Remote, SavedServer};
use serde::Serialize;
use tauri::AppHandle;

use crate::commands::blocking;

type CmdResult<T> = Result<T, String>;

#[derive(Serialize)]
pub struct NasStatus {
    paired: bool,
    urls: Vec<String>,
    fingerprint: Option<String>,
    /// The library lives on the NAS.
    active: bool,
    /// The server answered just now.
    connected: bool,
    error: Option<String>,
    server: Option<Status>,
}

fn saved_path() -> CmdResult<PathBuf> {
    SavedServer::default_path().ok_or_else(|| "sin carpeta de datos local".into())
}

fn status_of(state: &crate::AppState) -> NasStatus {
    let saved = state.nas.lock().unwrap().saved.clone();
    let Some(saved) = saved else {
        return NasStatus {
            paired: false,
            urls: Vec::new(),
            fingerprint: None,
            active: false,
            connected: false,
            error: None,
            server: None,
        };
    };
    let (server, error) = match saved.connect().and_then(|r| r.status()) {
        Ok(s) => (Some(s), None),
        Err(e) => (None, Some(e.to_string())),
    };
    NasStatus {
        paired: true,
        urls: saved.urls,
        fingerprint: Some(saved.fingerprint),
        active: saved.active,
        connected: server.is_some(),
        error,
        server,
    }
}

#[tauri::command]
pub async fn nas_status(app: AppHandle) -> CmdResult<NasStatus> {
    blocking(app, |state| Ok(status_of(state))).await
}

/// Pairs with the server at the first of `urls` (the rest are tried when it
/// doesn't answer, e.g. a Tailscale address) using the code from its log.
#[tauri::command]
pub async fn nas_pair(app: AppHandle, urls: Vec<String>, code: String) -> CmdResult<NasStatus> {
    blocking(app, move |state| {
        let urls: Vec<String> = urls
            .iter()
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty())
            .collect();
        let first = urls.first().ok_or("Escribe la dirección del NAS")?;
        let device = format!("{} (PC)", std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into()));
        let (_, pair, hello) = Remote::pair(first, &code, &device).map_err(|e| e.to_string())?;
        let saved = SavedServer {
            urls,
            token: pair.token,
            cert_pem: hello.cert_pem,
            fingerprint: hello.fingerprint,
            // Switching the library is a separate, explicit step.
            active: false,
        };
        saved.save(&saved_path()?).map_err(|e| e.to_string())?;
        *state.nas.lock().unwrap() = crate::NasLink {
            saved: Some(saved),
            remote: None,
        };
        Ok(status_of(state))
    })
    .await
}

/// Uses the library on the NAS (`true`) or on this PC.
#[tauri::command]
pub async fn nas_set_active(app: AppHandle, active: bool) -> CmdResult<NasStatus> {
    blocking(app, move |state| {
        {
            let mut nas = state.nas.lock().unwrap();
            let saved = nas.saved.as_mut().ok_or("Este PC no está emparejado con el NAS")?;
            saved.active = active;
            saved.save(&saved_path()?).map_err(|e| e.to_string())?;
            nas.remote = None;
        }
        Ok(status_of(state))
    })
    .await
}

#[tauri::command]
pub async fn nas_unpair(app: AppHandle) -> CmdResult<()> {
    blocking(app, |state| {
        let _ = std::fs::remove_file(saved_path()?);
        *state.nas.lock().unwrap() = crate::NasLink::default();
        Ok(())
    })
    .await
}

#[derive(Serialize)]
pub struct Uploaded {
    faces_bytes: u64,
    search_bytes: u64,
}

/// Copies this PC's library (faces with their names, search index) to the NAS,
/// replacing what's there.
#[tauri::command]
pub async fn nas_upload_library(app: AppHandle) -> CmdResult<Uploaded> {
    blocking(app, |state| {
        let remote = {
            let nas = state.nas.lock().unwrap();
            nas.saved.clone().ok_or("Este PC no está emparejado con el NAS")?
        }
        .connect()
        .map_err(|e| e.to_string())?;
        let dir = dupper_faces::FaceStore::default_path()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .ok_or("sin carpeta de datos local")?;
        let mut out = Uploaded {
            faces_bytes: 0,
            search_bytes: 0,
        };
        for (db, file) in [(Database::Faces, "faces.db"), (Database::Search, "search.db")] {
            let source = dir.join(file);
            if !source.exists() {
                continue;
            }
            // A consistent single-file copy, even while this app has it open.
            let copy = std::env::temp_dir().join(format!("dupper-upload-{file}"));
            let _ = std::fs::remove_file(&copy);
            let conn = rusqlite::Connection::open(&source).map_err(|e| e.to_string())?;
            conn.busy_timeout(std::time::Duration::from_secs(10)).map_err(|e| e.to_string())?;
            conn.execute("VACUUM INTO ?1", [copy.to_string_lossy()])
                .map_err(|e| e.to_string())?;
            drop(conn);
            let size = std::fs::metadata(&copy).map(|m| m.len()).unwrap_or(0);
            let result = std::fs::File::open(&copy)
                .map_err(|e| e.to_string())
                .and_then(|mut f| remote.upload_database(db, &mut f).map_err(|e| e.to_string()));
            let _ = std::fs::remove_file(&copy);
            result?;
            match db {
                Database::Faces => out.faces_bytes = size,
                Database::Search => out.search_bytes = size,
            }
        }
        Ok(out)
    })
    .await
}

/// A one-time code (10 minutes) to pair a phone.
#[tauri::command]
pub async fn nas_pairing_code(app: AppHandle) -> CmdResult<PairingCode> {
    blocking(app, |state| {
        let saved = state.nas.lock().unwrap().saved.clone().ok_or("Este PC no está emparejado con el NAS")?;
        saved.connect().and_then(|r| r.pairing_code()).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn nas_devices(app: AppHandle) -> CmdResult<Vec<Device>> {
    blocking(app, |state| {
        let saved = state.nas.lock().unwrap().saved.clone().ok_or("Este PC no está emparejado con el NAS")?;
        saved.connect().and_then(|r| r.devices()).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn nas_revoke(app: AppHandle, id: String) -> CmdResult<()> {
    blocking(app, move |state| {
        let saved = state.nas.lock().unwrap().saved.clone().ok_or("Este PC no está emparejado con el NAS")?;
        saved.connect().and_then(|r| r.revoke(&id)).map_err(|e| e.to_string())
    })
    .await
}
