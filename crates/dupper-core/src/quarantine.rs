//! Reversible deletion. Files are moved to `<root>/.dupper-trash/op-<id>/<relative path>`
//! (a rename on the same volume: instant, even over SMB) and every move is journaled in
//! SQLite so the operation can be undone or, later, purged for good.
//!
//! The Windows Recycle Bin isn't used because it doesn't exist on network shares.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::scan::QUARANTINE_DIR;
use crate::{Error, FileEntry, Result, ScanError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OpState {
    /// Files sit in the quarantine folder; can be undone or purged.
    Quarantined,
    Restored,
    Purged,
}

impl OpState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Quarantined => "quarantined",
            Self::Restored => "restored",
            Self::Purged => "purged",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "restored" => Self::Restored,
            "purged" => Self::Purged,
            _ => Self::Quarantined,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Operation {
    pub id: i64,
    pub root: PathBuf,
    /// Unix seconds.
    pub created_at: i64,
    pub state: OpState,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct OpOutcome {
    /// `None` when nothing could be moved (no operation was recorded).
    pub operation_id: Option<i64>,
    pub done: usize,
    pub bytes: u64,
    pub failed: Vec<ScanError>,
}

impl OpOutcome {
    fn fail(&mut self, path: &Path, message: impl Into<String>) {
        self.failed.push(ScanError {
            path: Some(path.to_path_buf()),
            message: message.into(),
        });
    }
}

pub struct Journal {
    conn: Connection,
}

impl Journal {
    /// `%LOCALAPPDATA%\Dupper\journal.db`. Kept apart from the hash cache, which is
    /// disposable; the journal is the only way back for quarantined files.
    pub fn default_path() -> Option<PathBuf> {
        dirs::data_local_dir().map(|d| d.join("Dupper").join("journal.db"))
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| Error::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS operations (
                id         INTEGER PRIMARY KEY,
                root       TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                state      TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS items (
                op_id    INTEGER NOT NULL REFERENCES operations(id),
                original TEXT NOT NULL,
                stored   TEXT NOT NULL,
                size     INTEGER NOT NULL,
                state    TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS items_op ON items(op_id);",
        )?;
        Ok(Self { conn })
    }

    /// Moves `files` (all under `root`) into quarantine as one operation. A file that
    /// changed since it was scanned (size or mtime) is left alone and reported in
    /// `failed`, as is any file that can't be moved.
    pub fn quarantine(&mut self, root: &Path, files: &[FileEntry]) -> Result<OpOutcome> {
        if files.is_empty() {
            return Err(Error::Invalid("no hay archivos que mover".into()));
        }
        self.conn.execute(
            "INSERT INTO operations (root, created_at, state) VALUES (?1, ?2, ?3)",
            params![path_str(root), now(), OpState::Quarantined.as_str()],
        )?;
        let op_id = self.conn.last_insert_rowid();
        let batch = root.join(QUARANTINE_DIR).join(format!("op-{op_id}"));
        let mut out = OpOutcome::default();

        for f in files {
            let Ok(rel) = f.path.strip_prefix(root) else {
                out.fail(&f.path, "está fuera de la carpeta escaneada");
                continue;
            };
            match fs::metadata(&f.path) {
                Ok(meta) if meta.len() == f.size && mtime_of(&meta) == f.mtime => {}
                Ok(_) => {
                    out.fail(&f.path, "cambió desde el escaneo; vuelve a escanear");
                    continue;
                }
                Err(e) => {
                    out.fail(&f.path, e.to_string());
                    continue;
                }
            }
            let stored = batch.join(rel);
            if let Err(e) = move_file(&f.path, &stored) {
                out.fail(&f.path, e.to_string());
                continue;
            }
            self.conn.execute(
                "INSERT INTO items (op_id, original, stored, size, state) VALUES (?1, ?2, ?3, ?4, 'moved')",
                params![op_id, path_str(&f.path), path_str(&stored), f.size as i64],
            )?;
            out.done += 1;
            out.bytes += f.size;
        }

        if out.done == 0 {
            self.conn
                .execute("DELETE FROM operations WHERE id = ?1", params![op_id])?;
        } else {
            out.operation_id = Some(op_id);
        }
        Ok(out)
    }

    /// Moves an operation's files back to where they were. Files whose original path is
    /// taken again are skipped and reported; the operation stays undoable for them.
    pub fn undo(&mut self, op_id: i64) -> Result<OpOutcome> {
        self.finish_items(op_id, OpState::Restored, |original, stored| {
            if original.exists() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "ya existe un archivo en la ruta original",
                ));
            }
            move_file(stored, original)
        })
    }

    /// Permanently deletes an operation's quarantined files.
    pub fn purge(&mut self, op_id: i64) -> Result<OpOutcome> {
        self.finish_items(op_id, OpState::Purged, |_, stored| {
            match fs::remove_file(stored) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                r => r,
            }
        })
    }

    fn finish_items(
        &mut self,
        op_id: i64,
        target: OpState,
        action: impl Fn(&Path, &Path) -> std::io::Result<()>,
    ) -> Result<OpOutcome> {
        let (root, state): (String, String) = self
            .conn
            .query_row(
                "SELECT root, state FROM operations WHERE id = ?1",
                params![op_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| Error::Invalid(format!("la operación {op_id} no existe")))?;
        if OpState::parse(&state) != OpState::Quarantined {
            return Err(Error::Invalid(
                "la operación ya fue restaurada o vaciada".into(),
            ));
        }

        let items: Vec<(i64, String, String, i64)> = {
            let mut stmt = self.conn.prepare(
                "SELECT rowid, original, stored, size FROM items WHERE op_id = ?1 AND state = 'moved'",
            )?;
            stmt.query_map(params![op_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };

        let item_state = match target {
            OpState::Restored => "restored",
            _ => "purged",
        };
        let mut out = OpOutcome {
            operation_id: Some(op_id),
            ..Default::default()
        };
        for (rowid, original, stored, size) in items {
            let (original, stored) = (PathBuf::from(original), PathBuf::from(stored));
            match action(&original, &stored) {
                Ok(()) => {
                    self.conn.execute(
                        "UPDATE items SET state = ?1 WHERE rowid = ?2",
                        params![item_state, rowid],
                    )?;
                    out.done += 1;
                    out.bytes += size as u64;
                }
                Err(e) => out.fail(&original, e.to_string()),
            }
        }

        if out.failed.is_empty() {
            self.conn.execute(
                "UPDATE operations SET state = ?1 WHERE id = ?2",
                params![target.as_str(), op_id],
            )?;
        }
        let trash = Path::new(&root).join(QUARANTINE_DIR);
        remove_empty_dirs(&trash.join(format!("op-{op_id}")));
        let _ = fs::remove_dir(&trash); // only succeeds when empty
        Ok(out)
    }

    /// Most recent operations first. Files/bytes count what the operation still holds
    /// (quarantined), or what it handled once restored or purged.
    pub fn list(&self, limit: usize) -> Result<Vec<Operation>> {
        let mut stmt = self.conn.prepare(
            "SELECT o.id, o.root, o.created_at, o.state, COUNT(i.rowid), COALESCE(SUM(i.size), 0)
             FROM operations o LEFT JOIN items i ON i.op_id = o.id
             GROUP BY o.id ORDER BY o.id DESC LIMIT ?1",
        )?;
        let ops = stmt
            .query_map(params![limit as i64], |r| {
                Ok(Operation {
                    id: r.get(0)?,
                    root: PathBuf::from(r.get::<_, String>(1)?),
                    created_at: r.get(2)?,
                    state: OpState::parse(&r.get::<_, String>(3)?),
                    files: r.get::<_, i64>(4)? as usize,
                    bytes: r.get::<_, i64>(5)? as u64,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ops)
    }
}

fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if to.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("el destino ya existe: {}", to.display()),
        ));
    }
    fs::rename(from, to)
}

/// Deletes `dir` and its subdirectories if they contain no files. Best-effort.
fn remove_empty_dirs(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                remove_empty_dirs(&entry.path());
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

fn mtime_of(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i64)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MediaKind;

    fn entry(path: PathBuf) -> FileEntry {
        let meta = fs::metadata(&path).unwrap();
        FileEntry {
            size: meta.len(),
            mtime: mtime_of(&meta),
            kind: MediaKind::Image,
            video: None,
            image: None,
            path,
        }
    }

    fn setup() -> (tempfile::TempDir, PathBuf, FileEntry) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fs::create_dir_all(root.join("2023")).unwrap();
        let file = root.join("2023/IMG_1 (1).jpg");
        fs::write(&file, b"copy").unwrap();
        let e = entry(file);
        (dir, root, e)
    }

    #[test]
    fn quarantine_then_undo_restores_file() {
        let (_dir, root, f) = setup();
        let mut j = Journal::open_in_memory().unwrap();

        let out = j.quarantine(&root, std::slice::from_ref(&f)).unwrap();
        let op = out.operation_id.unwrap();
        assert_eq!((out.done, out.bytes), (1, 4));
        assert!(!f.path.exists());
        let stored = root
            .join(QUARANTINE_DIR)
            .join(format!("op-{op}/2023/IMG_1 (1).jpg"));
        assert_eq!(fs::read(&stored).unwrap(), b"copy");

        let ops = j.list(10).unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].state, OpState::Quarantined);
        assert_eq!((ops[0].files, ops[0].bytes), (1, 4));

        let undo = j.undo(op).unwrap();
        assert_eq!(undo.done, 1);
        assert_eq!(fs::read(&f.path).unwrap(), b"copy");
        assert!(
            !root.join(QUARANTINE_DIR).exists(),
            "empty trash is cleaned up"
        );
        assert_eq!(j.list(10).unwrap()[0].state, OpState::Restored);
        assert!(j.undo(op).is_err(), "can't undo twice");
    }

    #[test]
    fn purge_deletes_quarantined_files() {
        let (_dir, root, f) = setup();
        let mut j = Journal::open_in_memory().unwrap();
        let op = j
            .quarantine(&root, std::slice::from_ref(&f))
            .unwrap()
            .operation_id
            .unwrap();

        let out = j.purge(op).unwrap();
        assert_eq!(out.done, 1);
        assert!(!f.path.exists());
        assert!(!root.join(QUARANTINE_DIR).exists());
        assert_eq!(j.list(10).unwrap()[0].state, OpState::Purged);
    }

    #[test]
    fn refuses_files_changed_since_scan() {
        let (_dir, root, f) = setup();
        fs::write(&f.path, b"edited after scan").unwrap();
        let mut j = Journal::open_in_memory().unwrap();

        let out = j.quarantine(&root, std::slice::from_ref(&f)).unwrap();
        assert_eq!(out.done, 0);
        assert_eq!(out.operation_id, None);
        assert_eq!(out.failed.len(), 1);
        assert!(f.path.exists());
        assert!(j.list(10).unwrap().is_empty());
    }

    #[test]
    fn refuses_files_outside_root() {
        let (_dir, _root, f) = setup();
        let other = tempfile::tempdir().unwrap();
        let mut j = Journal::open_in_memory().unwrap();

        let out = j
            .quarantine(other.path(), std::slice::from_ref(&f))
            .unwrap();
        assert_eq!(out.done, 0);
        assert!(f.path.exists());
    }

    #[test]
    fn undo_skips_reoccupied_paths() {
        let (_dir, root, f) = setup();
        let mut j = Journal::open_in_memory().unwrap();
        let op = j
            .quarantine(&root, std::slice::from_ref(&f))
            .unwrap()
            .operation_id
            .unwrap();
        fs::write(&f.path, b"new file").unwrap();

        let out = j.undo(op).unwrap();
        assert_eq!(out.done, 0);
        assert_eq!(out.failed.len(), 1);
        assert_eq!(fs::read(&f.path).unwrap(), b"new file", "never overwritten");
        assert_eq!(j.list(10).unwrap()[0].state, OpState::Quarantined);
    }
}
