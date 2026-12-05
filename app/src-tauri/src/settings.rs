//! Commands behind the settings page: what Dupper keeps on disk, emptying the
//! disposable parts, and the automatic purge of old quarantines.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use dupper_core::{HashCache, ScanError};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::commands::blocking;

type CmdResult<T> = Result<T, String>;

/// What Dupper keeps in its data folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageKind {
    /// Hashes and fingerprints: rebuilt by the next scan.
    Cache,
    /// Previews of HEIC, RAW and videos: regenerated when shown.
    Thumbs,
    /// Faces, people and their names.
    Faces,
    /// Vectors for search by content: rebuilt by preparing a folder again.
    Search,
    /// Recognition models: downloaded again by the next face search.
    Models,
    /// Undo history: never emptied from here.
    Journal,
}

#[derive(Serialize)]
pub struct StorageItem {
    kind: StorageKind,
    bytes: u64,
}

#[derive(Serialize)]
pub struct StorageInfo {
    data_dir: PathBuf,
    items: Vec<StorageItem>,
    /// Where FFmpeg was found, if it was.
    ffmpeg: Option<PathBuf>,
}

fn data_dir() -> CmdResult<PathBuf> {
    HashCache::default_path()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .ok_or_else(|| "sin carpeta de datos local".into())
}

/// A SQLite database and its write-ahead log.
fn db_files(path: &Path) -> [PathBuf; 3] {
    let with = |suffix: &str| {
        let mut s = path.as_os_str().to_owned();
        s.push(suffix);
        PathBuf::from(s)
    };
    [path.to_path_buf(), with("-wal"), with("-shm")]
}

fn paths_of(kind: StorageKind, dir: &Path) -> Vec<PathBuf> {
    match kind {
        StorageKind::Cache => db_files(&dir.join("cache.db")).to_vec(),
        StorageKind::Faces => db_files(&dir.join("faces.db")).to_vec(),
        StorageKind::Search => db_files(&dir.join("search.db")).to_vec(),
        StorageKind::Journal => db_files(&dir.join("journal.db")).to_vec(),
        StorageKind::Thumbs => vec![dir.join("thumbs")],
        StorageKind::Models => vec![dir.join("models")],
    }
}

fn size_of(path: &Path) -> u64 {
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => std::fs::read_dir(path)
            .map(|entries| entries.flatten().map(|e| size_of(&e.path())).sum())
            .unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

#[tauri::command]
pub async fn storage_info(app: AppHandle) -> CmdResult<StorageInfo> {
    blocking(app, |state| {
        let dir = data_dir()?;
        let items = [
            StorageKind::Cache,
            StorageKind::Thumbs,
            StorageKind::Faces,
            StorageKind::Search,
            StorageKind::Models,
            StorageKind::Journal,
        ]
        .into_iter()
        .map(|kind| StorageItem {
            kind,
            bytes: paths_of(kind, &dir).iter().map(|p| size_of(p)).sum(),
        })
        .collect();
        Ok(StorageInfo {
            data_dir: dir,
            items,
            ffmpeg: state.ffmpeg.as_ref().map(|f| f.path().to_path_buf()),
        })
    })
    .await
}

fn remove(path: &Path) -> std::io::Result<()> {
    let r = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match r {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// Empties one part of the data folder. The undo history can't be emptied: it's
/// the only way back for files in quarantine or renamed.
#[tauri::command]
pub async fn clear_storage(app: AppHandle, kind: StorageKind) -> CmdResult<()> {
    blocking(app, move |state| {
        let dir = data_dir()?;
        let busy = |flag: &std::sync::atomic::AtomicBool, what: &str| {
            if flag.load(Ordering::SeqCst) {
                Err(format!("Espera a que termine {what}"))
            } else {
                Ok(())
            }
        };
        match kind {
            StorageKind::Journal => return Err("El historial no se puede vaciar".into()),
            StorageKind::Cache => {
                busy(&state.scanning, "el escaneo")?;
                busy(&state.renaming, "el renombrado")?;
            }
            StorageKind::Thumbs => {}
            StorageKind::Faces => {
                busy(&state.faces_busy, "la búsqueda de caras")?;
                // Close the UI's connection so the files can go.
                *state.faces_db.lock().unwrap() = None;
                *state.faces_summary.lock().unwrap() = None;
            }
            StorageKind::Search => {
                busy(&state.search_busy, "la preparación de la búsqueda")?;
                *state.search_db.lock().unwrap() = None;
                *state.search_summary.lock().unwrap() = None;
            }
            StorageKind::Models => {
                busy(&state.faces_busy, "la búsqueda de caras")?;
                busy(&state.search_busy, "la preparación de la búsqueda")?;
                // Loaded models keep their files open.
                *state.faces_engine.lock().unwrap() = None;
                *state.faces_provider.lock().unwrap() = None;
                *state.search_encoder.lock().unwrap() = None;
                *state.search_text.lock().unwrap() = None;
                *state.search_provider.lock().unwrap() = None;
            }
        }
        for path in paths_of(kind, &dir) {
            remove(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        if kind == StorageKind::Thumbs {
            // The webview loads previews from here; it must exist.
            std::fs::create_dir_all(&state.thumbs_dir).map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await
}

#[derive(Default, Serialize)]
pub struct ExpiredQuarantine {
    operations: usize,
    files: usize,
    bytes: u64,
    /// Filled when the files were deleted.
    failed: Vec<ScanError>,
}

/// Quarantines older than `days`: with `purge`, deletes their files for good;
/// otherwise just reports what would go.
#[tauri::command]
pub async fn quarantine_expired(
    app: AppHandle,
    days: u32,
    purge: bool,
) -> CmdResult<ExpiredQuarantine> {
    blocking(app, move |state| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let before = now - i64::from(days) * 86_400;
        let mut journal = state.journal.lock().unwrap();
        let expired = journal.expired(before).map_err(|e| e.to_string())?;
        let mut out = ExpiredQuarantine::default();
        for op in expired {
            out.operations += 1;
            if purge {
                let done = journal.purge(op.id).map_err(|e| e.to_string())?;
                out.files += done.done;
                out.bytes += done.bytes;
                out.failed.extend(done.failed);
            } else {
                out.files += op.files;
                out.bytes += op.bytes;
            }
        }
        Ok(out)
    })
    .await
}
