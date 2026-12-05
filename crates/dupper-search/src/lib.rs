//! Search index (`search.db`): one vector per photo and a few per video (one per
//! sampled frame), made by an image–text model on the desktop. Ranking a query
//! against them needs no ML runtime, so a phone could search a copied index.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use dupper_core::{Error, FileEntry, MediaKind, Result};
use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// A vector of a photo, or of one frame of a video.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewItem {
    /// For a video frame: when it shows, in milliseconds.
    pub video_ms: Option<u64>,
    /// L2-normalised.
    pub embedding: Vec<f32>,
}

/// The vectors of one file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileItems {
    pub file: FileEntry,
    pub items: Vec<NewItem>,
}

/// Where indexing stores its vectors: the local index, or (through
/// `dupper-remote`) the library server on the NAS.
pub trait SearchSink {
    /// For each file, whether it still needs indexing with algorithm `version`.
    fn stale(&mut self, files: &[FileEntry], version: i64) -> Result<Vec<bool>>;
    fn put(&mut self, version: i64, items: Vec<FileItems>) -> Result<()>;
}

impl SearchSink for SearchStore {
    fn stale(&mut self, files: &[FileEntry], version: i64) -> Result<Vec<bool>> {
        SearchStore::stale(self, files, version)
    }

    fn put(&mut self, version: i64, items: Vec<FileItems>) -> Result<()> {
        SearchStore::put(self, version, items.iter().map(|f| (&f.file, f.items.as_slice())))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Media {
    #[default]
    All,
    Photos,
    Videos,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hit {
    /// The photo, or the frame of the video that matched best.
    pub item: i64,
    pub path: PathBuf,
    pub video_ms: Option<u64>,
    /// Cosine similarity: only meaningful to compare hits of the same query.
    pub score: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchStats {
    pub photos: usize,
    pub videos: usize,
}

/// Everything ranked by a query, kept in memory between searches.
struct Index {
    dim: usize,
    /// Per vector: its item and file (index into `files`).
    items: Vec<(i64, u32, Option<u64>)>,
    flat: Vec<f32>,
    /// Path and whether it's a video.
    files: Vec<(PathBuf, bool)>,
}

pub struct SearchStore {
    conn: Connection,
    index: Option<Index>,
}

impl SearchStore {
    /// `%LOCALAPPDATA%\Dupper\search.db`.
    pub fn default_path() -> Option<PathBuf> {
        dupper_core::HashCache::default_path().and_then(|p| p.parent().map(|d| d.join("search.db")))
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| Error::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS files (
                id      INTEGER PRIMARY KEY,
                path    TEXT NOT NULL UNIQUE,
                size    INTEGER NOT NULL,
                mtime   INTEGER NOT NULL,
                version INTEGER NOT NULL,
                video   INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS items (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                file_id   INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
                video_ms  INTEGER,
                embedding BLOB NOT NULL
            );
            CREATE INDEX IF NOT EXISTS items_file ON items(file_id);",
        )?;
        Ok(Self { conn, index: None })
    }

    /// For each file, whether it still needs indexing with algorithm `version`.
    pub fn stale<'a>(&self, files: impl IntoIterator<Item = &'a FileEntry>, version: i64) -> Result<Vec<bool>> {
        let mut known = std::collections::HashMap::new();
        let mut stmt = self.conn.prepare("SELECT path, size, mtime, version FROM files")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))
        })?;
        for row in rows {
            let (path, v) = row?;
            known.insert(path, v);
        }
        Ok(files
            .into_iter()
            .map(|f| known.get(&path_key(&f.path)) != Some(&(f.size as i64, f.mtime, version)))
            .collect())
    }

    /// Stores the vectors of each file, replacing any earlier ones. A file with no
    /// vectors (unreadable frames) is still recorded so it isn't retried every time.
    pub fn put<'a>(&mut self, version: i64, items: impl IntoIterator<Item = (&'a FileEntry, &'a [NewItem])>) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut delete = tx.prepare_cached("DELETE FROM files WHERE path = ?1")?;
            let mut file = tx.prepare_cached(
                "INSERT INTO files (path, size, mtime, version, video) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            let mut item = tx.prepare_cached("INSERT INTO items (file_id, video_ms, embedding) VALUES (?1, ?2, ?3)")?;
            for (entry, vectors) in items {
                let key = path_key(&entry.path);
                delete.execute([&key])?;
                let video = entry.kind == MediaKind::Video;
                file.execute(params![key, entry.size as i64, entry.mtime, version, video])?;
                let file_id = tx.last_insert_rowid();
                for v in vectors {
                    let blob: Vec<u8> = v.embedding.iter().flat_map(|x| x.to_le_bytes()).collect();
                    item.execute(params![file_id, v.video_ms.map(|ms| ms as i64), blob])?;
                }
            }
        }
        tx.commit()?;
        self.index = None;
        Ok(())
    }

    /// Forgets files under `root` that are no longer there.
    pub fn prune(&mut self, root: &Path, present: &HashSet<PathBuf>) -> Result<usize> {
        let gone: Vec<i64> = {
            let mut stmt = self.conn.prepare("SELECT id, path FROM files")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            let mut gone = Vec::new();
            for row in rows {
                let (id, path) = row?;
                let path = PathBuf::from(path);
                if dupper_core::path_under(&path, root) && !present.contains(&path) {
                    gone.push(id);
                }
            }
            gone
        };
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("DELETE FROM files WHERE id = ?1")?;
            for id in &gone {
                stmt.execute([id])?;
            }
        }
        tx.commit()?;
        if !gone.is_empty() {
            self.index = None;
        }
        Ok(gone.len())
    }

    /// Follows renamed files (`(from, to)` pairs).
    pub fn rename_paths(&mut self, moved: &[(PathBuf, PathBuf)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut clear = tx.prepare_cached("DELETE FROM files WHERE path = ?1")?;
            let mut update = tx.prepare_cached("UPDATE files SET path = ?2 WHERE path = ?1")?;
            for (from, to) in moved.iter().filter(|(f, t)| f != t) {
                clear.execute([path_key(to)])?;
                update.execute([path_key(from), path_key(to)])?;
            }
        }
        tx.commit()?;
        self.index = None;
        Ok(())
    }

    pub fn stats(&self) -> Result<SearchStats> {
        let count = |sql: &str| -> Result<usize> { Ok(self.conn.query_row(sql, [], |r| r.get::<_, i64>(0))? as usize) };
        Ok(SearchStats {
            photos: count("SELECT COUNT(*) FROM files WHERE video = 0")?,
            videos: count("SELECT COUNT(*) FROM files WHERE video = 1")?,
        })
    }

    fn index(&mut self) -> Result<&Index> {
        if self.index.is_none() {
            let mut files: Vec<(PathBuf, bool)> = Vec::new();
            let mut position = std::collections::HashMap::new();
            {
                let mut stmt = self.conn.prepare("SELECT id, path, video FROM files")?;
                let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?)))?;
                for row in rows {
                    let (id, path, video) = row?;
                    position.insert(id, files.len() as u32);
                    files.push((PathBuf::from(path), video));
                }
            }
            let mut items = Vec::new();
            let mut flat = Vec::new();
            let mut dim = 0;
            {
                let mut stmt = self.conn.prepare("SELECT id, file_id, video_ms, embedding FROM items ORDER BY id")?;
                let rows = stmt.query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Vec<u8>>(3)?))
                })?;
                for row in rows {
                    let (id, file_id, ms, blob) = row?;
                    let v: Vec<f32> = blob.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
                    if dim == 0 {
                        dim = v.len();
                    }
                    let Some(&file) = position.get(&file_id) else { continue };
                    if v.len() != dim {
                        continue;
                    }
                    items.push((id, file, ms.map(|m| m as u64)));
                    flat.extend_from_slice(&v);
                }
            }
            self.index = Some(Index { dim, items, flat, files });
        }
        Ok(self.index.as_ref().expect("built above"))
    }

    /// Files ranked by how well they match `query` (a vector from the same model),
    /// each by its best photo or frame; `skip` leaves out the first ones.
    pub fn search(&mut self, query: &[f32], media: Media, skip: usize, limit: usize) -> Result<Vec<Hit>> {
        self.rank(query, media, None, skip, limit)
    }

    /// Files that look like the photo or frame `item`, the file itself left out.
    pub fn similar(&mut self, item: i64, media: Media, skip: usize, limit: usize) -> Result<Vec<Hit>> {
        let index = self.index()?;
        let Some(pos) = index.items.iter().position(|(id, ..)| *id == item) else {
            return Err(Error::Invalid("Esa imagen ya no está en el índice".into()));
        };
        let query = index.flat[pos * index.dim..(pos + 1) * index.dim].to_vec();
        let file = index.items[pos].1;
        self.rank(&query, media, Some(file), skip, limit)
    }

    fn rank(&mut self, query: &[f32], media: Media, exclude: Option<u32>, skip: usize, limit: usize) -> Result<Vec<Hit>> {
        let index = self.index()?;
        if index.items.is_empty() {
            return Ok(Vec::new());
        }
        if query.len() != index.dim {
            return Err(Error::Invalid(format!(
                "vector de {} valores (el índice usa {})",
                query.len(),
                index.dim
            )));
        }
        let scores: Vec<f32> = index
            .flat
            .par_chunks(index.dim)
            .map(|v| v.iter().zip(query).map(|(a, b)| a * b).sum())
            .collect();
        // Best vector of each file.
        let mut best: Vec<Option<(f32, usize)>> = vec![None; index.files.len()];
        for (k, &(_, file, _)) in index.items.iter().enumerate() {
            let video = index.files[file as usize].1;
            let wanted = match media {
                Media::All => true,
                Media::Photos => !video,
                Media::Videos => video,
            };
            if !wanted || exclude == Some(file) {
                continue;
            }
            let slot = &mut best[file as usize];
            if slot.is_none_or(|(s, _)| scores[k] > s) {
                *slot = Some((scores[k], k));
            }
        }
        let mut ranked: Vec<(f32, usize)> = best.into_iter().flatten().collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        Ok(ranked
            .into_iter()
            .skip(skip)
            .take(limit)
            .map(|(score, k)| {
                let (item, file, video_ms) = index.items[k];
                Hit {
                    item,
                    path: index.files[file as usize].0.clone(),
                    video_ms,
                    score,
                }
            })
            .collect())
    }

    /// The vector of a photo or frame.
    pub fn embedding(&self, item: i64) -> Result<Option<Vec<f32>>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT embedding FROM items WHERE id = ?1", [item], |r| r.get(0))
            .optional()?;
        Ok(blob.map(|b| b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()))
    }
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, kind: MediaKind) -> FileEntry {
        FileEntry {
            path: PathBuf::from(path),
            size: 10,
            mtime: 1,
            kind,
            video: None,
            image: None,
        }
    }

    fn unit(v: &[f32]) -> Vec<f32> {
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / n).collect()
    }

    fn item(v: &[f32], ms: Option<u64>) -> NewItem {
        NewItem { video_ms: ms, embedding: unit(v) }
    }

    /// A beach photo, a dog photo, and a video with a dog at 4 s and a beach at 8 s.
    fn library() -> (SearchStore, Vec<FileEntry>) {
        let mut store = SearchStore::open_in_memory().unwrap();
        let files = vec![
            entry(r"Z:\fotos\playa.jpg", MediaKind::Image),
            entry(r"Z:\fotos\perro.jpg", MediaKind::Image),
            entry(r"Z:\videos\paseo.mp4", MediaKind::Video),
        ];
        let items = [
            vec![item(&[1.0, 0.0, 0.1], None)],
            vec![item(&[0.0, 1.0, 0.1], None)],
            vec![item(&[0.1, 0.9, 0.2], Some(4_000)), item(&[0.8, 0.1, 0.3], Some(8_000))],
        ];
        store.put(1, files.iter().zip(&items).map(|(f, v)| (f, v.as_slice()))).unwrap();
        (store, files)
    }

    #[test]
    fn ranks_files_by_their_best_photo_or_frame() {
        let (mut store, files) = library();
        let beach = unit(&[1.0, 0.0, 0.0]);
        let hits = store.search(&beach, Media::All, 0, 10).unwrap();
        let paths: Vec<&Path> = hits.iter().map(|h| h.path.as_path()).collect();
        assert_eq!(paths, [files[0].path.as_path(), files[2].path.as_path(), files[1].path.as_path()]);
        assert_eq!(hits[1].video_ms, Some(8_000), "the beach frame of the video");

        let videos = store.search(&beach, Media::Videos, 0, 10).unwrap();
        assert_eq!(videos.len(), 1);
        let photos = store.search(&beach, Media::Photos, 1, 10).unwrap();
        assert_eq!(photos.len(), 1, "skip the first");
        assert_eq!(photos[0].path, files[1].path);
    }

    #[test]
    fn similar_leaves_the_file_itself_out() {
        let (mut store, files) = library();
        let dog = store.search(&unit(&[0.0, 1.0, 0.0]), Media::Photos, 0, 1).unwrap()[0].item;
        let hits = store.similar(dog, Media::All, 0, 10).unwrap();
        assert_eq!(hits[0].path, files[2].path);
        assert_eq!(hits[0].video_ms, Some(4_000));
        assert!(hits.iter().all(|h| h.path != files[1].path));
    }

    #[test]
    fn stale_prune_and_rename() {
        let (mut store, files) = library();
        assert!(store.stale(&files, 1).unwrap().iter().all(|s| !s));
        assert!(store.stale(&files, 2).unwrap().iter().all(|s| *s));
        assert_eq!((store.stats().unwrap().photos, store.stats().unwrap().videos), (2, 1));

        let present: HashSet<PathBuf> = files[1..].iter().map(|f| f.path.clone()).collect();
        assert_eq!(store.prune(Path::new(r"Z:\fotos"), &present).unwrap(), 1);
        let to = PathBuf::from(r"Z:\fotos\2024\perro.jpg");
        store.rename_paths(&[(files[1].path.clone(), to.clone())]).unwrap();
        let hits = store.search(&unit(&[0.0, 1.0, 0.0]), Media::Photos, 0, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, to);
    }
}
