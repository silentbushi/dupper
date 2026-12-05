//! Reversible file operations, journaled in SQLite so they can be undone.
//!
//! - Deletion: files are moved to `<root>/.dupper-trash/op-<id>/<relative path>` (a
//!   rename on the same volume: instant, even over SMB) and can later be purged for
//!   good. The Windows Recycle Bin isn't used because it doesn't exist on network
//!   shares.
//! - Renaming: every move is recorded, so the whole batch can be put back.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::scan::QUARANTINE_DIR;
use crate::{Error, FileEntry, Result, ScanError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    Quarantine,
    Rename,
}

impl OpKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Quarantine => "quarantine",
            Self::Rename => "rename",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "rename" => Self::Rename,
            _ => Self::Quarantine,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpState {
    /// Files sit in the quarantine folder; can be undone or purged.
    Quarantined,
    /// Files were renamed; can be undone.
    Applied,
    Restored,
    Purged,
}

impl OpState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Quarantined => "quarantined",
            Self::Applied => "applied",
            Self::Restored => "restored",
            Self::Purged => "purged",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "applied" => Self::Applied,
            "restored" => Self::Restored,
            "purged" => Self::Purged,
            _ => Self::Quarantined,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub id: i64,
    pub kind: OpKind,
    pub root: PathBuf,
    /// Unix seconds.
    pub created_at: i64,
    pub state: OpState,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct OpOutcome {
    /// `None` when nothing could be moved (no operation was recorded).
    pub operation_id: Option<i64>,
    pub done: usize,
    pub bytes: u64,
    pub failed: Vec<ScanError>,
    /// Every completed move as (from, to), for callers that track paths.
    #[serde(skip)]
    pub moved: Vec<(PathBuf, PathBuf)>,
}

impl OpOutcome {
    fn fail(&mut self, path: &Path, message: impl Into<String>) {
        self.failed.push(ScanError {
            path: Some(path.to_path_buf()),
            message: message.into(),
        });
    }
}

/// One file to rename or move.
#[derive(Debug, Clone)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
    pub size: u64,
    /// `(size, mtime)` seen when scanning; the file is left alone if it changed.
    /// `None` for files that weren't scanned (sidecars).
    pub expect: Option<(u64, i64)>,
}

impl Move {
    /// A move of a scanned file, checked against what the scan saw.
    pub fn of(file: &FileEntry, to: PathBuf) -> Self {
        Self {
            from: file.path.clone(),
            to,
            size: file.size,
            expect: Some((file.size, file.mtime)),
        }
    }
}

pub struct Journal {
    conn: Connection,
}

impl Journal {
    /// `%LOCALAPPDATA%\Dupper\journal.db`. Kept apart from the hash cache, which is
    /// disposable; the journal is the only way back for moved files.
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
        // One commit per moved file: durable across app crashes without an fsync each.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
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
        // Journals from before renaming existed hold only quarantine operations.
        let has_kind: bool = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('operations') WHERE name = 'kind'",
            [],
            |r| r.get::<_, i64>(0).map(|n| n > 0),
        )?;
        if !has_kind {
            conn.execute_batch(
                "ALTER TABLE operations ADD COLUMN kind TEXT NOT NULL DEFAULT 'quarantine'",
            )?;
        }
        Ok(Self { conn })
    }

    fn begin(&self, kind: OpKind, root: &Path, state: OpState) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO operations (kind, root, created_at, state) VALUES (?1, ?2, ?3, ?4)",
            params![kind.as_str(), path_str(root), now(), state.as_str()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    fn record(&self, op_id: i64, original: &Path, stored: &Path, size: u64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO items (op_id, original, stored, size, state) VALUES (?1, ?2, ?3, ?4, 'moved')",
            params![op_id, path_str(original), path_str(stored), size as i64],
        )?;
        Ok(())
    }

    /// Keeps the operation if anything was done, forgets it otherwise.
    fn finish(&self, op_id: i64, out: &mut OpOutcome) -> Result<()> {
        if out.done == 0 {
            self.conn
                .execute("DELETE FROM operations WHERE id = ?1", params![op_id])?;
        } else {
            out.operation_id = Some(op_id);
        }
        Ok(())
    }

    /// Moves `files` (all under `root`) into quarantine as one operation. A file that
    /// changed since it was scanned (size or mtime) is left alone and reported in
    /// `failed`, as is any file that can't be moved.
    pub fn quarantine(&mut self, root: &Path, files: &[FileEntry]) -> Result<OpOutcome> {
        if files.is_empty() {
            return Err(Error::Invalid("no hay archivos que mover".into()));
        }
        let op_id = self.begin(OpKind::Quarantine, root, OpState::Quarantined)?;
        let batch = root.join(QUARANTINE_DIR).join(format!("op-{op_id}"));
        let mut out = OpOutcome::default();

        for f in files {
            let Ok(rel) = f.path.strip_prefix(root) else {
                out.fail(&f.path, "está fuera de la carpeta escaneada");
                continue;
            };
            if let Err(msg) = check_unchanged(&f.path, Some((f.size, f.mtime))) {
                out.fail(&f.path, msg);
                continue;
            }
            let stored = batch.join(rel);
            if let Err(e) = move_file(&f.path, &stored) {
                out.fail(&f.path, e.to_string());
                continue;
            }
            self.record(op_id, &f.path, &stored, f.size)?;
            out.done += 1;
            out.bytes += f.size;
            out.moved.push((f.path.clone(), stored));
        }
        self.finish(op_id, &mut out)?;
        Ok(out)
    }

    /// Renames or moves files within `root` as one undoable operation. Targets must
    /// be free or be vacated by another move of the batch (swaps and chains are
    /// fine); nothing is ever overwritten. Directories left empty are removed.
    /// `progress` gets the number of moves done so far. On cancellation the moves
    /// done so far stay recorded.
    pub fn rename(
        &mut self,
        root: &Path,
        moves: &[Move],
        cancel: &AtomicBool,
        progress: &dyn Fn(usize),
    ) -> Result<OpOutcome> {
        if moves.is_empty() {
            return Err(Error::Invalid("no hay archivos que renombrar".into()));
        }
        let op_id = self.begin(OpKind::Rename, root, OpState::Applied)?;
        let mut out = OpOutcome::default();

        let mut valid = Vec::with_capacity(moves.len());
        for m in moves {
            if !m.from.starts_with(root) || !m.to.starts_with(root) {
                out.fail(&m.from, "está fuera de la carpeta elegida");
            } else if let Err(msg) = check_unchanged(&m.from, m.expect) {
                out.fail(&m.from, msg);
            } else {
                valid.push(m);
            }
        }
        let pairs: Vec<(PathBuf, PathBuf)> = valid
            .iter()
            .map(|m| (m.from.clone(), m.to.clone()))
            .collect();
        let mut journal_err = None;
        let results = move_all(&pairs, cancel, &mut |i, done| {
            // Recorded as each file lands so an interrupted batch can still be undone.
            if journal_err.is_none()
                && let Err(e) = self.record(op_id, &pairs[i].0, &pairs[i].1, valid[i].size)
            {
                journal_err = Some(e);
            }
            progress(done);
        });
        if let Some(e) = journal_err {
            return Err(e);
        }

        for (m, r) in valid.iter().zip(results) {
            match r {
                Some(Ok(())) => {
                    out.done += 1;
                    out.bytes += m.size;
                    out.moved.push((m.from.clone(), m.to.clone()));
                }
                Some(Err(e)) => out.fail(&m.from, e.to_string()),
                None => {} // cancelled before its turn
            }
        }
        for (from, _) in &out.moved {
            remove_empty_parents(from, root);
        }
        self.finish(op_id, &mut out)?;
        if cancel.load(Ordering::Relaxed) && out.operation_id.is_none() {
            return Err(Error::Cancelled);
        }
        Ok(out)
    }

    fn header(&self, op_id: i64) -> Result<(OpKind, PathBuf, OpState)> {
        let (kind, root, state): (String, String, String) = self
            .conn
            .query_row(
                "SELECT kind, root, state FROM operations WHERE id = ?1",
                params![op_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| Error::Invalid(format!("la operación {op_id} no existe")))?;
        Ok((
            OpKind::parse(&kind),
            PathBuf::from(root),
            OpState::parse(&state),
        ))
    }

    fn pending_items(&self, op_id: i64) -> Result<Vec<(i64, PathBuf, PathBuf, u64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT rowid, original, stored, size FROM items WHERE op_id = ?1 AND state = 'moved'",
        )?;
        let items = stmt
            .query_map(params![op_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    PathBuf::from(r.get::<_, String>(1)?),
                    PathBuf::from(r.get::<_, String>(2)?),
                    r.get::<_, i64>(3)? as u64,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(items)
    }

    fn mark(&self, rowid: i64, state: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE items SET state = ?1 WHERE rowid = ?2",
            params![state, rowid],
        )?;
        Ok(())
    }

    /// Completes the operation once every item is handled; with failures it stays
    /// open so the rest can be retried.
    fn close(&self, op_id: i64, target: OpState, out: &OpOutcome) -> Result<()> {
        if out.failed.is_empty() {
            self.conn.execute(
                "UPDATE operations SET state = ?1 WHERE id = ?2",
                params![target.as_str(), op_id],
            )?;
        }
        Ok(())
    }

    /// Moves an operation's files back to where they were. Files whose original path is
    /// taken again are skipped and reported; the operation stays undoable for them.
    pub fn undo(&mut self, op_id: i64) -> Result<OpOutcome> {
        let (kind, root, state) = self.header(op_id)?;
        if !matches!(state, OpState::Quarantined | OpState::Applied) {
            return Err(Error::Invalid(
                "la operación ya fue deshecha o vaciada".into(),
            ));
        }
        let items = self.pending_items(op_id)?;
        let pairs: Vec<(PathBuf, PathBuf)> = items
            .iter()
            .map(|(_, original, stored, _)| (stored.clone(), original.clone()))
            .collect();
        let results = move_all(&pairs, &AtomicBool::new(false), &mut |_, _| {});

        let mut out = OpOutcome {
            operation_id: Some(op_id),
            ..Default::default()
        };
        for ((rowid, original, stored, size), r) in items.into_iter().zip(results) {
            match r {
                Some(Ok(())) => {
                    self.mark(rowid, "restored")?;
                    out.done += 1;
                    out.bytes += size;
                    out.moved.push((stored, original));
                }
                Some(Err(e)) => out.fail(&original, e.to_string()),
                None => {}
            }
        }
        self.close(op_id, OpState::Restored, &out)?;
        match kind {
            OpKind::Quarantine => clean_trash(&root, op_id),
            OpKind::Rename => {
                for (stored, _) in &out.moved {
                    remove_empty_parents(stored, &root);
                }
            }
        }
        Ok(out)
    }

    /// Permanently deletes an operation's quarantined files.
    pub fn purge(&mut self, op_id: i64) -> Result<OpOutcome> {
        let (kind, root, state) = self.header(op_id)?;
        if kind != OpKind::Quarantine || state != OpState::Quarantined {
            return Err(Error::Invalid(
                "solo se puede vaciar una cuarentena pendiente".into(),
            ));
        }
        let mut out = OpOutcome {
            operation_id: Some(op_id),
            ..Default::default()
        };
        for (rowid, original, stored, size) in self.pending_items(op_id)? {
            match fs::remove_file(&stored) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => out.fail(&original, e.to_string()),
                _ => {
                    self.mark(rowid, "purged")?;
                    out.done += 1;
                    out.bytes += size;
                }
            }
        }
        self.close(op_id, OpState::Purged, &out)?;
        clean_trash(&root, op_id);
        Ok(out)
    }

    /// Most recent operations first. Files/bytes count what the operation still holds
    /// (quarantined), or what it handled once restored or purged.
    pub fn list(&self, limit: usize) -> Result<Vec<Operation>> {
        self.operations("1", params![limit as i64])
    }

    /// Quarantines still pending that were made before `before` (Unix seconds),
    /// oldest first: what an automatic purge would delete.
    pub fn expired(&self, before: i64) -> Result<Vec<Operation>> {
        let mut ops = self.operations(
            "o.kind = 'quarantine' AND o.state = 'quarantined' AND o.created_at < ?2",
            params![i64::MAX, before],
        )?;
        ops.reverse();
        Ok(ops)
    }

    fn operations(&self, filter: &str, values: impl rusqlite::Params) -> Result<Vec<Operation>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT o.id, o.kind, o.root, o.created_at, o.state, COUNT(i.rowid), COALESCE(SUM(i.size), 0)
             FROM operations o LEFT JOIN items i ON i.op_id = o.id
             WHERE {filter} GROUP BY o.id ORDER BY o.id DESC LIMIT ?1"
        ))?;
        let ops = stmt
            .query_map(values, |r| {
                Ok(Operation {
                    id: r.get(0)?,
                    kind: OpKind::parse(&r.get::<_, String>(1)?),
                    root: PathBuf::from(r.get::<_, String>(2)?),
                    created_at: r.get(3)?,
                    state: OpState::parse(&r.get::<_, String>(4)?),
                    files: r.get::<_, i64>(5)? as usize,
                    bytes: r.get::<_, i64>(6)? as u64,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ops)
    }
}

fn check_unchanged(path: &Path, expect: Option<(u64, i64)>) -> std::result::Result<(), String> {
    match (fs::metadata(path), expect) {
        (Err(e), _) => Err(e.to_string()),
        (Ok(meta), Some((size, mtime))) if meta.len() != size || mtime_of(&meta) != mtime => {
            Err("cambió desde el escaneo; vuelve a escanear".into())
        }
        (Ok(_), _) => Ok(()),
    }
}

/// Whether `a` and `b` name the same existing file, e.g. `IMG.JPG` and `img.jpg` on
/// a case-insensitive filesystem.
fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if to.exists() && !same_file(from, to) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("el destino ya existe: {}", to.display()),
        ));
    }
    fs::rename(from, to)
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Performs `moves` (from, to) in an order that never overwrites anything: a move
/// waits while its target is still occupied by a file that is itself about to move,
/// and cycles (A→B, B→A) are broken by parking one file under a temporary name.
/// `on_done(i, count)` runs after move `i` succeeds. Results are parallel to
/// `moves`; `None` means cancelled before it ran.
fn move_all(
    moves: &[(PathBuf, PathBuf)],
    cancel: &AtomicBool,
    on_done: &mut dyn FnMut(usize, usize),
) -> Vec<Option<io::Result<()>>> {
    let mut results: Vec<Option<io::Result<()>>> = (0..moves.len()).map(|_| None).collect();
    let mut current: Vec<PathBuf> = moves.iter().map(|(from, _)| from.clone()).collect();
    let mut pending: Vec<usize> = (0..moves.len()).collect();
    let mut done = 0;

    while !pending.is_empty() && !cancel.load(Ordering::Relaxed) {
        // Where pending files sit right now: their targets aren't free yet.
        let blockers: HashMap<String, usize> =
            pending.iter().map(|&i| (key(&current[i]), i)).collect();
        let mut progressed = false;
        let mut still = Vec::new();
        for &i in &pending {
            if cancel.load(Ordering::Relaxed) {
                still.push(i);
                continue;
            }
            let to = &moves[i].1;
            let blocked = blockers
                .get(&key(to))
                .is_some_and(|&j| j != i && results[j].is_none() && current[j].exists());
            if blocked {
                still.push(i);
                continue;
            }
            let r = move_file(&current[i], to);
            if r.is_ok() {
                done += 1;
                on_done(i, done);
            } else if current[i] != moves[i].0 {
                // A parked file that can't reach its target goes back home if it can.
                let _ = move_file(&current[i], &moves[i].0);
            }
            results[i] = Some(r);
            progressed = true;
        }
        pending = still;
        if progressed || pending.is_empty() {
            continue;
        }
        // Every remaining move waits on another one: a cycle. Park one file aside.
        let j = pending[0];
        let parked = temp_name(&current[j], j);
        match fs::rename(&current[j], &parked) {
            Ok(()) => current[j] = parked,
            Err(e) => {
                results[j] = Some(Err(e));
                pending.remove(0);
            }
        }
    }
    results
}

fn temp_name(path: &Path, n: usize) -> PathBuf {
    let name = format!(".dupper-tmp-{}-{n}", std::process::id());
    path.with_file_name(name)
}

/// Removes `path`'s parent directories while they're empty, stopping at `root`.
fn remove_empty_parents(path: &Path, root: &Path) {
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) || fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

fn clean_trash(root: &Path, op_id: i64) {
    let trash = root.join(QUARANTINE_DIR);
    remove_empty_dirs(&trash.join(format!("op-{op_id}")));
    let _ = fs::remove_dir(&trash); // only succeeds when empty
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

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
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
        assert_eq!(ops[0].kind, OpKind::Quarantine);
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
    fn expired_lists_only_old_pending_quarantines() {
        let (_dir, root, f) = setup();
        let mut j = Journal::open_in_memory().unwrap();
        let old = j.quarantine(&root, std::slice::from_ref(&f)).unwrap().operation_id.unwrap();
        let g = write(&root, "otra.jpg", "dos");
        let recent = j.quarantine(&root, std::slice::from_ref(&g)).unwrap().operation_id.unwrap();
        let h = write(&root, "tercera.jpg", "tres");
        let restored = j.quarantine(&root, std::slice::from_ref(&h)).unwrap().operation_id.unwrap();
        j.undo(restored).unwrap();
        let day = 86_400;
        let now = now();
        for (op, age) in [(old, 40 * day), (recent, 2 * day), (restored, 40 * day)] {
            j.conn
                .execute("UPDATE operations SET created_at = ?2 WHERE id = ?1", params![op, now - age])
                .unwrap();
        }
        let expired = j.expired(now - 30 * day).unwrap();
        assert_eq!(expired.iter().map(|o| o.id).collect::<Vec<_>>(), [old]);
        assert_eq!((expired[0].files, expired[0].bytes), (1, 4));
        assert_eq!(j.list(10).unwrap().len(), 3);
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

    fn write(root: &Path, rel: &str, body: &str) -> FileEntry {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        entry(path)
    }

    #[test]
    fn rename_moves_into_folders_and_undo_puts_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = write(root, "inbox/IMG_1.jpg", "a");
        let moves = [Move::of(&a, root.join("2023/07/2023-07-14_1822.jpg"))];
        let mut j = Journal::open_in_memory().unwrap();

        let done = std::cell::Cell::new(0);
        let out = j
            .rename(root, &moves, &no_cancel(), &|n| done.set(n))
            .unwrap();
        assert_eq!((out.done, done.get()), (1, 1));
        assert_eq!(fs::read_to_string(&moves[0].to).unwrap(), "a");
        assert!(!root.join("inbox").exists(), "emptied folder is removed");
        let op = &j.list(10).unwrap()[0];
        assert_eq!((op.kind, op.state), (OpKind::Rename, OpState::Applied));
        assert!(j.purge(op.id).is_err(), "renames can't be purged");

        let undo = j.undo(op.id).unwrap();
        assert_eq!(undo.done, 1);
        assert_eq!(fs::read_to_string(&a.path).unwrap(), "a");
        assert!(!root.join("2023").exists(), "created folders are removed");
        assert_eq!(j.list(10).unwrap()[0].state, OpState::Restored);
    }

    #[test]
    fn rename_handles_swaps_and_chains_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = write(root, "a.jpg", "A");
        let b = write(root, "b.jpg", "B");
        let c = write(root, "c.jpg", "C");
        // a and b swap names; c moves independently.
        let moves = [
            Move::of(&a, root.join("b.jpg")),
            Move::of(&b, root.join("a.jpg")),
            Move::of(&c, root.join("d.jpg")),
        ];
        let mut j = Journal::open_in_memory().unwrap();
        let out = j.rename(root, &moves, &no_cancel(), &|_| {}).unwrap();
        assert_eq!(out.done, 3, "{:?}", out.failed);
        assert_eq!(fs::read_to_string(root.join("b.jpg")).unwrap(), "A");
        assert_eq!(fs::read_to_string(root.join("a.jpg")).unwrap(), "B");
        assert_eq!(fs::read_to_string(root.join("d.jpg")).unwrap(), "C");

        let undo = j.undo(out.operation_id.unwrap()).unwrap();
        assert_eq!(undo.done, 3, "{:?}", undo.failed);
        assert_eq!(fs::read_to_string(root.join("a.jpg")).unwrap(), "A");
        assert_eq!(fs::read_to_string(root.join("b.jpg")).unwrap(), "B");
        assert_eq!(fs::read_to_string(root.join("c.jpg")).unwrap(), "C");
        let left: Vec<_> = fs::read_dir(root).unwrap().flatten().collect();
        assert_eq!(left.len(), 3, "no temporary files left behind");
    }

    #[test]
    fn rename_never_overwrites_an_unrelated_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = write(root, "a.jpg", "A");
        write(root, "taken.jpg", "keep me");
        let mut j = Journal::open_in_memory().unwrap();
        let out = j
            .rename(
                root,
                &[Move::of(&a, root.join("taken.jpg"))],
                &no_cancel(),
                &|_| {},
            )
            .unwrap();
        assert_eq!((out.done, out.failed.len()), (0, 1));
        assert_eq!(out.operation_id, None);
        assert_eq!(
            fs::read_to_string(root.join("taken.jpg")).unwrap(),
            "keep me"
        );
        assert!(a.path.exists());
    }

    #[test]
    fn rename_can_change_only_the_case() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = write(root, "IMG.JPG", "A");
        let mut j = Journal::open_in_memory().unwrap();
        let out = j
            .rename(
                root,
                &[Move::of(&a, root.join("img.jpg"))],
                &no_cancel(),
                &|_| {},
            )
            .unwrap();
        assert_eq!(out.done, 1, "{:?}", out.failed);
        let names: Vec<String> = fs::read_dir(root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["img.jpg"]);
    }

    #[test]
    fn opens_journals_from_before_renaming() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE operations (id INTEGER PRIMARY KEY, root TEXT NOT NULL,
                    created_at INTEGER NOT NULL, state TEXT NOT NULL);
                 INSERT INTO operations (root, created_at, state) VALUES ('Z:\\', 1, 'quarantined');",
            )
            .unwrap();
        }
        let j = Journal::open(&path).unwrap();
        let ops = j.list(10).unwrap();
        assert_eq!(ops[0].kind, OpKind::Quarantine);
    }
}
