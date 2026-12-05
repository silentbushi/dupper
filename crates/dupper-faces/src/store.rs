//! `faces.db`: every analysed photo, the faces found in it and the people they were
//! assigned to.
//!
//! Who a face shows is decided in three layers:
//! 1. an explicit assignment (`person_id`), made when the user names or merges a
//!    group or moves a face;
//! 2. otherwise the person who owns the face's cluster (most of its assigned faces
//!    are that person), so new photos of a named person join them automatically;
//! 3. otherwise the cluster itself, shown as an unnamed person.
//!
//! Faces the user removed (`ignored`) belong to nobody and are left out of clustering.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use dupper_core::{Error, FileEntry, MediaKind, Result};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::{ANIME_EMBEDDING_DIM, ClusterParams, EMBEDDING_DIM, cluster};

/// Real faces (ArcFace embeddings) and drawn anime characters (CCIP embeddings) are
/// grouped separately and never mixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FaceKind {
    Human,
    Anime,
}

impl FaceKind {
    pub const ALL: [FaceKind; 2] = [FaceKind::Human, FaceKind::Anime];

    fn code(self) -> i64 {
        match self {
            FaceKind::Human => 0,
            FaceKind::Anime => 1,
        }
    }

    fn from_code(code: i64) -> Self {
        if code == 1 {
            FaceKind::Anime
        } else {
            FaceKind::Human
        }
    }

    pub fn dim(self) -> usize {
        match self {
            FaceKind::Human => EMBEDDING_DIM,
            FaceKind::Anime => ANIME_EMBEDDING_DIM,
        }
    }
}

/// A face found by the detector, ready to store.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewFace {
    pub kind: FaceKind,
    /// `[x1, y1, x2, y2]` as fractions of the image's width and height.
    pub bbox: [f32; 4],
    pub score: f32,
    /// Eyes, nose and mouth corners, as fractions of width and height.
    pub landmarks: [[f32; 2]; 5],
    /// Side of the face box in decoded pixels: small faces make poor covers.
    pub pixels: f32,
    /// L2-normalised, [`FaceKind::dim`] floats.
    pub embedding: Vec<f32>,
    /// Small JPEG of the face for the UI.
    #[serde(with = "crate::sink::base64")]
    pub thumb: Vec<u8>,
    /// For a face found in a video: when it shows best, in milliseconds.
    pub video_ms: Option<u64>,
}

/// A group of faces shown as one person: a named person, or a cluster nobody named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum GroupKey {
    Person(i64),
    Cluster(i64),
}

/// Which faces of a group to list: from photos, from videos, or both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaFilter {
    #[default]
    All,
    Photos,
    Videos,
}

impl MediaFilter {
    fn allows(self, video: bool) -> bool {
        match self {
            MediaFilter::All => true,
            MediaFilter::Photos => !video,
            MediaFilter::Videos => video,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonGroup {
    pub key: GroupKey,
    pub kind: FaceKind,
    /// `None` for clusters nobody has named yet.
    pub name: Option<String>,
    pub faces: usize,
    /// Distinct photos.
    pub photos: usize,
    /// Distinct videos.
    pub videos: usize,
    /// Best face to represent the group.
    pub cover: i64,
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaceRef {
    pub id: i64,
    pub path: PathBuf,
    pub score: f32,
    /// Assigned to this person by the user (rather than inherited from its cluster).
    pub confirmed: bool,
    /// Set when `path` is a video: when the face shows, in milliseconds.
    pub video_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FacePage {
    pub total: usize,
    pub faces: Vec<FaceRef>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryStats {
    /// Photos analysed.
    pub photos: usize,
    /// Of those, drawn (anime, illustration, cartoon).
    pub drawn: usize,
    /// Videos analysed.
    pub videos: usize,
    /// Real faces found in videos (one per person and video).
    pub video_faces: usize,
    pub photos_with_faces: usize,
    /// Real faces not removed by the user.
    pub faces: usize,
    /// Anime character faces not removed by the user.
    pub anime_faces: usize,
    /// Named people.
    pub people: usize,
    /// Named characters.
    pub characters: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClusterStats {
    pub faces: usize,
    pub clusters: usize,
    /// Faces too unlike any other to form a group.
    pub unclustered: usize,
    pub elapsed_ms: u64,
}

/// A face as needed to decide its group.
struct Row {
    id: i64,
    kind: FaceKind,
    file_id: i64,
    video: bool,
    cluster: i64,
    person: Option<i64>,
    quality: f32,
}

pub struct FaceStore {
    conn: Connection,
}

impl FaceStore {
    /// `%LOCALAPPDATA%\Dupper\faces.db`, next to the hash cache.
    pub fn default_path() -> Option<PathBuf> {
        dupper_core::HashCache::default_path().and_then(|p| p.parent().map(|d| d.join("faces.db")))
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
                width   INTEGER NOT NULL,
                height  INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS people (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                name       TEXT NOT NULL,
                hidden     INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS faces (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                file_id   INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
                x1 REAL NOT NULL, y1 REAL NOT NULL, x2 REAL NOT NULL, y2 REAL NOT NULL,
                score     REAL NOT NULL,
                pixels    REAL NOT NULL,
                landmarks BLOB NOT NULL,
                embedding BLOB NOT NULL,
                thumb     BLOB NOT NULL,
                cluster   INTEGER NOT NULL DEFAULT -1,
                person_id INTEGER REFERENCES people(id) ON DELETE SET NULL,
                ignored   INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS faces_file ON faces(file_id);
            CREATE INDEX IF NOT EXISTS faces_person ON faces(person_id);
            CREATE INDEX IF NOT EXISTS faces_cluster ON faces(cluster);",
        )?;
        // v0.5 first stored real faces only.
        add_column(&conn, "files", "drawn", "REAL")?;
        add_column(&conn, "faces", "kind", "INTEGER NOT NULL DEFAULT 0")?;
        add_column(&conn, "people", "kind", "INTEGER NOT NULL DEFAULT 0")?;
        // v0.5.1: faces in videos.
        add_column(&conn, "files", "video", "INTEGER NOT NULL DEFAULT 0")?;
        add_column(&conn, "faces", "video_ms", "INTEGER")?;
        Ok(Self { conn })
    }

    /// For each file, whether it still needs analysing with algorithm `version`
    /// (never seen, changed since, or analysed by an older version).
    pub fn stale<'a>(
        &self,
        files: impl IntoIterator<Item = &'a FileEntry>,
        version: i64,
    ) -> Result<Vec<bool>> {
        let mut known: HashMap<String, (i64, i64, i64)> = HashMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT path, size, mtime, version FROM files")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?;
        for row in rows {
            let (path, v) = row?;
            known.insert(path, v);
        }
        Ok(files
            .into_iter()
            .map(|f| known.get(&path_key(&f.path)) != Some(&(f.size as i64, f.mtime, version)))
            .collect())
    }

    /// Stores the analysis of each file (dimensions of the decoded image, how likely
    /// it is drawn, and its faces), replacing any earlier one.
    pub fn put<'a>(
        &mut self,
        version: i64,
        items: impl IntoIterator<Item = (&'a FileEntry, (u32, u32), Option<f32>, &'a [NewFace])>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut delete = tx.prepare_cached("DELETE FROM files WHERE path = ?1")?;
            let mut file = tx.prepare_cached(
                "INSERT INTO files (path, size, mtime, version, width, height, drawn, video)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            let mut face = tx.prepare_cached(
                "INSERT INTO faces (file_id, x1, y1, x2, y2, score, pixels, landmarks, embedding, thumb, kind, video_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?;
            for (entry, (w, h), drawn, faces) in items {
                let key = path_key(&entry.path);
                delete.execute([&key])?;
                let video = entry.kind == MediaKind::Video;
                file.execute(params![key, entry.size as i64, entry.mtime, version, w, h, drawn, video])?;
                let file_id = tx.last_insert_rowid();
                for f in faces {
                    if f.embedding.len() != f.kind.dim() {
                        return Err(Error::Invalid(format!(
                            "embedding de {} valores (se esperaban {})",
                            f.embedding.len(),
                            f.kind.dim()
                        )));
                    }
                    let landmarks: Vec<f32> = f.landmarks.iter().flatten().copied().collect();
                    face.execute(params![
                        file_id,
                        f.bbox[0],
                        f.bbox[1],
                        f.bbox[2],
                        f.bbox[3],
                        f.score,
                        f.pixels,
                        floats_to_blob(&landmarks),
                        floats_to_blob(&f.embedding),
                        f.thumb,
                        f.kind.code(),
                        f.video_ms.map(|ms| ms as i64),
                    ])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Forgets photos under `root` that are no longer there (`present` lists the ones
    /// that are). Returns how many were forgotten.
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
        Ok(gone.len())
    }

    /// Follows renamed files (`(from, to)` pairs) so their faces and names stay.
    pub fn rename_paths(&mut self, moved: &[(PathBuf, PathBuf)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut clear = tx.prepare_cached("DELETE FROM files WHERE path = ?1")?;
            let mut update = tx.prepare_cached("UPDATE files SET path = ?2 WHERE path = ?1")?;
            for (from, to) in moved {
                if from == to {
                    continue;
                }
                // Whatever was recorded at the destination is gone: nothing overwrites.
                clear.execute([path_key(to)])?;
                update.execute([path_key(from), path_key(to)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Re-groups every face that isn't removed. Explicit assignments are kept; only
    /// the clusters (and so the unnamed people) change.
    pub fn recluster(&mut self, human: &ClusterParams, anime: &ClusterParams) -> Result<ClusterStats> {
        let started = Instant::now();
        let mut assigned: Vec<(i64, i64)> = Vec::new();
        let mut stats = ClusterStats::default();
        // Cluster numbers are shared: anime clusters continue after the human ones.
        let mut offset = 0i64;
        for (kind, params) in [(FaceKind::Human, human), (FaceKind::Anime, anime)] {
            let mut ids = Vec::new();
            let mut flat = Vec::new();
            {
                let mut stmt = self.conn.prepare(
                    "SELECT id, embedding FROM faces WHERE ignored = 0 AND kind = ?1 ORDER BY id",
                )?;
                let rows = stmt.query_map([kind.code()], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
                })?;
                for row in rows {
                    let (id, blob) = row?;
                    let emb = blob_to_floats(&blob);
                    if emb.len() == kind.dim() {
                        ids.push(id);
                        flat.extend_from_slice(&emb);
                    }
                }
            }
            let labels = cluster(&flat, kind.dim(), params);
            let count = labels.iter().filter(|&&l| l >= 0).max().map_or(0, |&m| m as i64 + 1);
            for (id, label) in ids.iter().zip(&labels) {
                if *label >= 0 {
                    assigned.push((*id, offset + i64::from(*label)));
                }
            }
            stats.faces += ids.len();
            stats.clusters += count as usize;
            stats.unclustered += labels.iter().filter(|&&l| l < 0).count();
            offset += count;
        }
        let tx = self.conn.transaction()?;
        {
            tx.execute("UPDATE faces SET cluster = -1", [])?;
            let mut stmt = tx.prepare_cached("UPDATE faces SET cluster = ?2 WHERE id = ?1")?;
            for (id, label) in &assigned {
                stmt.execute(params![id, label])?;
            }
        }
        tx.commit()?;
        stats.elapsed_ms = started.elapsed().as_millis() as u64;
        Ok(stats)
    }

    pub fn stats(&self) -> Result<LibraryStats> {
        let count = |sql: &str| -> Result<usize> {
            Ok(self.conn.query_row(sql, [], |r| r.get::<_, i64>(0))? as usize)
        };
        Ok(LibraryStats {
            photos: count("SELECT COUNT(*) FROM files WHERE video = 0")?,
            drawn: count("SELECT COUNT(*) FROM files WHERE video = 0 AND drawn >= 0.5")?,
            videos: count("SELECT COUNT(*) FROM files WHERE video = 1")?,
            video_faces: count(
                "SELECT COUNT(*) FROM faces JOIN files ON files.id = faces.file_id
                 WHERE faces.ignored = 0 AND faces.kind = 0 AND files.video = 1",
            )?,
            photos_with_faces: count(
                "SELECT COUNT(DISTINCT file_id) FROM faces WHERE ignored = 0",
            )?,
            faces: count("SELECT COUNT(*) FROM faces WHERE ignored = 0 AND kind = 0")?,
            anime_faces: count("SELECT COUNT(*) FROM faces WHERE ignored = 0 AND kind = 1")?,
            people: count("SELECT COUNT(*) FROM people WHERE kind = 0")?,
            characters: count("SELECT COUNT(*) FROM people WHERE kind = 1")?,
        })
    }

    fn rows(&self) -> Result<Vec<Row>> {
        let mut stmt = self.conn.prepare(
            "SELECT faces.id, faces.file_id, faces.cluster, faces.person_id, faces.score,
                    faces.pixels, faces.kind, files.video
             FROM faces JOIN files ON files.id = faces.file_id WHERE faces.ignored = 0",
        )?;
        let rows = stmt.query_map([], |r| {
            let score: f32 = r.get(4)?;
            let pixels: f32 = r.get(5)?;
            let video: bool = r.get(7)?;
            Ok(Row {
                kind: FaceKind::from_code(r.get(6)?),
                id: r.get(0)?,
                file_id: r.get(1)?,
                video,
                cluster: r.get(2)?,
                person: r.get(3)?,
                // Confident, reasonably large faces make the best covers; photos
                // before video frames (often blurrier).
                quality: score * pixels.min(160.0) * if video { 0.8 } else { 1.0 },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The person each cluster belongs to: the one most of its assigned faces were
    /// given to, if they're at least 3 or a third of the cluster (a single face moved
    /// by hand doesn't take a whole group with it).
    fn owners(rows: &[Row]) -> HashMap<i64, i64> {
        let mut size: HashMap<i64, usize> = HashMap::new();
        let mut votes: HashMap<i64, HashMap<i64, usize>> = HashMap::new();
        for r in rows.iter().filter(|r| r.cluster >= 0) {
            *size.entry(r.cluster).or_default() += 1;
            if let Some(p) = r.person {
                *votes.entry(r.cluster).or_default().entry(p).or_default() += 1;
            }
        }
        votes
            .into_iter()
            .filter_map(|(c, v)| {
                let (person, n) = v
                    .into_iter()
                    .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))?;
                (n >= 3 || n * 3 >= size[&c]).then_some((c, person))
            })
            .collect()
    }

    fn group_of(row: &Row, owners: &HashMap<i64, i64>) -> Option<GroupKey> {
        if let Some(p) = row.person {
            return Some(GroupKey::Person(p));
        }
        if row.cluster < 0 {
            return None;
        }
        Some(match owners.get(&row.cluster) {
            Some(&p) => GroupKey::Person(p),
            None => GroupKey::Cluster(row.cluster),
        })
    }

    /// Every person and unnamed cluster: named people first, then by size.
    pub fn people(&self, include_hidden: bool) -> Result<Vec<PersonGroup>> {
        let rows = self.rows()?;
        let owners = Self::owners(&rows);
        struct Acc {
            kind: FaceKind,
            faces: usize,
            photos: HashSet<i64>,
            videos: HashSet<i64>,
            cover: (f32, i64),
        }
        let mut groups: HashMap<GroupKey, Acc> = HashMap::new();
        for r in &rows {
            let Some(key) = Self::group_of(r, &owners) else {
                continue;
            };
            let acc = groups.entry(key).or_insert_with(|| Acc {
                kind: r.kind,
                faces: 0,
                photos: HashSet::new(),
                videos: HashSet::new(),
                cover: (f32::MIN, r.id),
            });
            acc.faces += 1;
            if r.video {
                acc.videos.insert(r.file_id);
            } else {
                acc.photos.insert(r.file_id);
            }
            if r.quality > acc.cover.0 {
                acc.cover = (r.quality, r.id);
            }
        }
        let mut names: HashMap<i64, (String, bool)> = HashMap::new();
        {
            let mut stmt = self.conn.prepare("SELECT id, name, hidden FROM people")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get::<_, i64>(2)? != 0))))?;
            for row in rows {
                let (id, v) = row?;
                names.insert(id, v);
            }
        }
        let mut out: Vec<PersonGroup> = groups
            .into_iter()
            .filter_map(|(key, acc)| {
                let (name, hidden) = match key {
                    GroupKey::Person(p) => {
                        let (n, h) = names.get(&p)?;
                        (Some(n.clone()), *h)
                    }
                    GroupKey::Cluster(_) => (None, false),
                };
                (include_hidden || !hidden).then_some(PersonGroup {
                    key,
                    kind: acc.kind,
                    name,
                    faces: acc.faces,
                    photos: acc.photos.len(),
                    videos: acc.videos.len(),
                    cover: acc.cover.1,
                    hidden,
                })
            })
            .collect();
        out.sort_by(|a, b| {
            b.name
                .is_some()
                .cmp(&a.name.is_some())
                .then(b.faces.cmp(&a.faces))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(out)
    }

    /// Faces of one group from the chosen media, best first.
    pub fn faces(&self, key: GroupKey, media: MediaFilter, offset: usize, limit: usize) -> Result<FacePage> {
        let rows = self.rows()?;
        let owners = Self::owners(&rows);
        let mut members: Vec<&Row> = rows
            .iter()
            .filter(|r| media.allows(r.video) && Self::group_of(r, &owners) == Some(key))
            .collect();
        members.sort_by(|a, b| b.quality.total_cmp(&a.quality).then(a.id.cmp(&b.id)));
        let total = members.len();
        let mut stmt = self.conn.prepare_cached(
            "SELECT files.path, faces.score, faces.video_ms FROM faces
             JOIN files ON files.id = faces.file_id WHERE faces.id = ?1",
        )?;
        let mut faces = Vec::new();
        for r in members.into_iter().skip(offset).take(limit) {
            let (path, score, video_ms): (String, f32, Option<i64>) =
                stmt.query_row([r.id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            faces.push(FaceRef {
                id: r.id,
                path: PathBuf::from(path),
                score,
                confirmed: matches!(key, GroupKey::Person(p) if r.person == Some(p)),
                video_ms: video_ms.map(|ms| ms as u64),
            });
        }
        Ok(FacePage { total, faces })
    }

    /// The face IDs shown in a group right now.
    fn members(&self, key: GroupKey) -> Result<Vec<i64>> {
        let rows = self.rows()?;
        let owners = Self::owners(&rows);
        Ok(rows
            .iter()
            .filter(|r| Self::group_of(r, &owners) == Some(key))
            .map(|r| r.id)
            .collect())
    }

    /// Every face that isn't removed: its photo and the group it shows in right now.
    pub fn face_groups(&self) -> Result<Vec<(PathBuf, Option<GroupKey>)>> {
        let rows = self.rows()?;
        let owners = Self::owners(&rows);
        let mut paths: HashMap<i64, PathBuf> = HashMap::new();
        {
            let mut stmt = self.conn.prepare("SELECT id, path FROM files")?;
            let it = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            for row in it {
                let (id, p) = row?;
                paths.insert(id, PathBuf::from(p));
            }
        }
        Ok(rows
            .iter()
            .filter_map(|r| Some((paths.get(&r.file_id)?.clone(), Self::group_of(r, &owners))))
            .collect())
    }

    pub fn thumb(&self, face: i64) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row("SELECT thumb FROM faces WHERE id = ?1", [face], |r| r.get(0))
            .optional()?)
    }

    fn person_named(&self, name: &str, kind: FaceKind) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM people WHERE name = ?1 COLLATE NOCASE AND kind = ?2 ORDER BY id LIMIT 1",
                params![name, kind.code()],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Whether a group holds real faces or anime characters.
    fn group_kind(&self, key: GroupKey) -> Result<FaceKind> {
        let code: Option<i64> = match key {
            GroupKey::Person(p) => self
                .conn
                .query_row("SELECT kind FROM people WHERE id = ?1", [p], |r| r.get(0))
                .optional()?,
            GroupKey::Cluster(c) => self
                .conn
                .query_row(
                    "SELECT kind FROM faces WHERE cluster = ?1 AND ignored = 0 LIMIT 1",
                    [c],
                    |r| r.get(0),
                )
                .optional()?,
        };
        code.map(FaceKind::from_code)
            .ok_or_else(|| Error::Invalid("Ese grupo ya no existe".into()))
    }

    /// Names a group. Naming it like an existing person merges the two. Returns the
    /// person's ID.
    pub fn name_group(&mut self, key: GroupKey, name: &str) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("El nombre no puede estar vacío".into()));
        }
        let kind = self.group_kind(key)?;
        let existing = self.person_named(name, kind)?;
        match (key, existing) {
            (GroupKey::Person(p), Some(e)) if e != p => {
                self.merge(key, e)?;
                Ok(e)
            }
            (GroupKey::Person(p), _) => {
                self.conn
                    .execute("UPDATE people SET name = ?2 WHERE id = ?1", params![p, name])?;
                Ok(p)
            }
            (GroupKey::Cluster(_), existing) => {
                let person = match existing {
                    Some(e) => e,
                    None => {
                        self.conn.execute(
                            "INSERT INTO people (name, created_at, kind) VALUES (?1, ?2, ?3)",
                            params![name, now(), kind.code()],
                        )?;
                        self.conn.last_insert_rowid()
                    }
                };
                self.merge(key, person)?;
                Ok(person)
            }
        }
    }

    /// Moves every face of `from` to person `into`; a person merged away is deleted.
    pub fn merge(&mut self, from: GroupKey, into: i64) -> Result<()> {
        if from == GroupKey::Person(into) {
            return Ok(());
        }
        if self.group_kind(from)? != self.group_kind(GroupKey::Person(into))? {
            return Err(Error::Invalid(
                "No se puede unir una persona real con un personaje dibujado".into(),
            ));
        }
        let members = self.members(from)?;
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("UPDATE faces SET person_id = ?2 WHERE id = ?1")?;
            for id in &members {
                stmt.execute(params![id, into])?;
            }
            if let GroupKey::Person(p) = from {
                tx.execute("UPDATE faces SET person_id = ?2 WHERE person_id = ?1", params![p, into])?;
                tx.execute("DELETE FROM people WHERE id = ?1", [p])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Assigns faces to a person by hand.
    pub fn move_faces(&mut self, faces: &[i64], person: i64) -> Result<()> {
        let kind = self.group_kind(GroupKey::Person(person))?;
        // Only faces of the same kind move.
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE faces SET person_id = ?2, ignored = 0 WHERE id = ?1 AND kind = ?3",
            )?;
            for id in faces {
                stmt.execute(params![id, person, kind.code()])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// "Not this person / not a face": the faces leave every group for good.
    pub fn remove_faces(&mut self, faces: &[i64]) -> Result<()> {
        self.update_faces(faces, "person_id = NULL, ignored = 1, cluster = -1", None)
    }

    fn update_faces(&mut self, faces: &[i64], set: &str, person: Option<i64>) -> Result<()> {
        let tx = self.conn.transaction()?;
        for chunk in faces.chunks(500) {
            let marks = vec!["?"; chunk.len()].join(",");
            let sql = format!("UPDATE faces SET {set} WHERE id IN ({marks})");
            let values = person.into_iter().chain(chunk.iter().copied());
            tx.execute(&sql, params_from_iter(values))?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_hidden(&mut self, person: i64, hidden: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE people SET hidden = ?2 WHERE id = ?1",
            params![person, hidden as i64],
        )?;
        Ok(())
    }

    /// Deletes a person; their faces go back to being unnamed.
    pub fn forget_person(&mut self, person: i64) -> Result<()> {
        self.conn.execute("DELETE FROM people WHERE id = ?1", [person])?;
        Ok(())
    }

}

fn add_column(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<()> {
    let exists = conn
        .prepare(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"))?
        .exists([column])?;
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
    }
    Ok(())
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn floats_to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn blob_to_floats(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::tests::Rng;

    fn entry(path: &str) -> FileEntry {
        FileEntry {
            path: PathBuf::from(path),
            size: 100,
            mtime: 1,
            kind: MediaKind::Image,
            video: None,
            image: None,
        }
    }

    fn face(embedding: Vec<f32>) -> NewFace {
        NewFace {
            kind: FaceKind::Human,
            bbox: [0.1, 0.1, 0.3, 0.4],
            score: 0.9,
            landmarks: [[0.15, 0.2]; 5],
            pixels: 80.0,
            embedding,
            thumb: vec![0xFF, 0xD8],
            video_ms: None,
        }
    }

    /// 8 photos of Alice, 5 of Bob, 1 stranger.
    fn library() -> (FaceStore, Vec<FileEntry>) {
        let mut rng = Rng::new(11);
        let (alice, bob) = (rng.unit(), rng.unit());
        let mut store = FaceStore::open_in_memory().unwrap();
        let files: Vec<FileEntry> = (0..14).map(|i| entry(&format!(r"Z:\fotos\{i}.jpg"))).collect();
        let faces: Vec<Vec<NewFace>> = (0..14)
            .map(|i| {
                let e = match i {
                    0..8 => rng.near(&alice),
                    8..13 => rng.near(&bob),
                    _ => rng.unit(),
                };
                vec![face(e)]
            })
            .collect();
        store
            .put(1, files.iter().zip(&faces).map(|(f, v)| (f, (640, 480), Some(0.0), v.as_slice())))
            .unwrap();
        store.recluster(&ClusterParams::HUMAN, &ClusterParams::ANIME).unwrap();
        (store, files)
    }

    #[test]
    fn clusters_become_unnamed_people() {
        let (store, files) = library();
        let people = store.people(false).unwrap();
        let sizes: Vec<usize> = people.iter().map(|p| p.faces).collect();
        assert_eq!(sizes, [8, 5]);
        assert!(people.iter().all(|p| p.name.is_none()));
        assert_eq!(store.stats().unwrap().faces, 14);
        assert!(store.stale(&files, 1).unwrap().iter().all(|s| !s));
        assert!(store.stale(&files, 2).unwrap().iter().all(|s| *s));
    }

    #[test]
    fn names_survive_reclustering_and_merge_on_same_name() {
        let (mut store, _) = library();
        let people = store.people(false).unwrap();
        let alice = store.name_group(people[0].key, "Alice").unwrap();
        store.recluster(&ClusterParams::HUMAN, &ClusterParams::ANIME).unwrap();

        let people = store.people(false).unwrap();
        assert_eq!(people[0].key, GroupKey::Person(alice));
        assert_eq!(people[0].name.as_deref(), Some("Alice"));
        assert_eq!(people[0].faces, 8);

        // Naming Bob's cluster "alice" by mistake merges it into Alice.
        store.name_group(people[1].key, "alice").unwrap();
        let people = store.people(false).unwrap();
        assert_eq!(people.len(), 1);
        assert_eq!(people[0].faces, 13);
    }

    #[test]
    fn moving_and_removing_faces() {
        let (mut store, _) = library();
        let people = store.people(false).unwrap();
        let alice = store.name_group(people[0].key, "Alice").unwrap();
        let bob = store.name_group(people[1].key, "Bob").unwrap();

        let page = store.faces(GroupKey::Person(bob), MediaFilter::All, 0, 100).unwrap();
        assert_eq!(page.total, 5);
        assert!(page.faces.iter().all(|f| f.confirmed));
        store.move_faces(&[page.faces[0].id], alice).unwrap();
        store.remove_faces(&[page.faces[1].id]).unwrap();

        let people = store.people(false).unwrap();
        let count = |p: i64| people.iter().find(|g| g.key == GroupKey::Person(p)).unwrap().faces;
        assert_eq!((count(alice), count(bob)), (9, 3));
        assert_eq!(store.stats().unwrap().faces, 13);

        store.set_hidden(bob, true).unwrap();
        assert_eq!(store.people(false).unwrap().len(), 1);
        assert_eq!(store.people(true).unwrap().len(), 2);

        // Forgetting Bob leaves his faces unnamed again (still clustered together).
        store.forget_person(bob).unwrap();
        let people = store.people(false).unwrap();
        assert!(people.iter().any(|p| matches!(p.key, GroupKey::Cluster(_)) && p.faces == 3));
    }

    #[test]
    fn new_photos_join_a_named_person() {
        let (mut store, _) = library();
        let people = store.people(false).unwrap();
        let alice = store.name_group(people[0].key, "Alice").unwrap();
        // Two more photos of whoever is in Alice's first photo.
        let sample = {
            let blob: Vec<u8> = store
                .conn
                .query_row("SELECT embedding FROM faces ORDER BY id LIMIT 1", [], |r| r.get(0))
                .unwrap();
            blob_to_floats(&blob)
        };
        let extra = [entry(r"Z:\nuevas\a.jpg"), entry(r"Z:\nuevas\b.jpg")];
        let faces = [vec![face(sample.clone())], vec![face(sample)]];
        store
            .put(1, extra.iter().zip(&faces).map(|(f, v)| (f, (640, 480), Some(0.0), v.as_slice())))
            .unwrap();
        store.recluster(&ClusterParams::HUMAN, &ClusterParams::ANIME).unwrap();
        let page = store.faces(GroupKey::Person(alice), MediaFilter::All, 0, 100).unwrap();
        assert_eq!(page.total, 10);
        assert_eq!(page.faces.iter().filter(|f| !f.confirmed).count(), 2);
    }

    #[test]
    fn characters_are_grouped_and_named_apart_from_people() {
        let (mut store, _) = library();
        let mut rng = Rng::new(5);
        let naruto: Vec<f32> = crate::cluster::tests::normalize(
            (0..ANIME_EMBEDDING_DIM).map(|i| ((i * 7919) % 13) as f32 - 6.0).collect(),
        );
        let near = |rng: &mut Rng| {
            let noise: Vec<f32> = (0..ANIME_EMBEDDING_DIM / EMBEDDING_DIM + 1)
                .flat_map(|_| rng.unit())
                .take(ANIME_EMBEDDING_DIM)
                .collect();
            crate::cluster::tests::normalize(naruto.iter().zip(&noise).map(|(a, n)| a + 0.35 * n).collect())
        };
        let files: Vec<FileEntry> = (0..5).map(|i| entry(&format!(r"Z:\anime\{i}.png"))).collect();
        let faces: Vec<Vec<NewFace>> = (0..5)
            .map(|_| {
                let mut f = face(near(&mut rng));
                f.kind = FaceKind::Anime;
                vec![f]
            })
            .collect();
        store
            .put(1, files.iter().zip(&faces).map(|(f, v)| (f, (640, 480), Some(0.99), v.as_slice())))
            .unwrap();
        store.recluster(&ClusterParams::HUMAN, &ClusterParams::ANIME).unwrap();

        let groups = store.people(false).unwrap();
        let anime: Vec<&PersonGroup> = groups.iter().filter(|g| g.kind == FaceKind::Anime).collect();
        assert_eq!(anime.len(), 1);
        assert_eq!(anime[0].faces, 5);
        assert_eq!(groups.iter().filter(|g| g.kind == FaceKind::Human).count(), 2);

        // Same name as a person: a separate character, not a merge.
        let human = groups.iter().find(|g| g.kind == FaceKind::Human).unwrap().key;
        let person = store.name_group(human, "Naruto").unwrap();
        let character = store.name_group(anime[0].key, "Naruto").unwrap();
        assert_ne!(person, character);
        assert!(store.merge(GroupKey::Person(character), person).is_err());
        let stats = store.stats().unwrap();
        assert_eq!((stats.people, stats.characters, stats.drawn, stats.anime_faces), (1, 1, 5, 5));
    }

    #[test]
    fn faces_in_videos_join_people_and_count_apart() {
        let (mut store, _) = library();
        let people = store.people(false).unwrap();
        let alice = store.name_group(people[0].key, "Alice").unwrap();
        let sample = store.faces(GroupKey::Person(alice), MediaFilter::All, 0, 1).unwrap().faces[0].id;
        let embedding: Vec<u8> = store
            .conn
            .query_row("SELECT embedding FROM faces WHERE id = ?1", [sample], |r| r.get(0))
            .unwrap();
        let mut clip = entry(r"Z:\videos\fiesta.mp4");
        clip.kind = MediaKind::Video;
        let mut f = face(blob_to_floats(&embedding));
        f.video_ms = Some(12_500);
        store.put(1, [(&clip, (960, 540), Some(0.0), std::slice::from_ref(&f))]).unwrap();
        store.recluster(&ClusterParams::HUMAN, &ClusterParams::ANIME).unwrap();

        let group = store
            .people(false)
            .unwrap()
            .into_iter()
            .find(|g| g.key == GroupKey::Person(alice))
            .unwrap();
        assert_eq!((group.faces, group.photos, group.videos), (9, 8, 1));
        let page = store.faces(GroupKey::Person(alice), MediaFilter::All, 0, 100).unwrap();
        let in_clip = page.faces.iter().find(|f| f.path == clip.path).unwrap();
        assert_eq!(in_clip.video_ms, Some(12_500));
        assert_ne!(page.faces[0].path, clip.path, "a photo makes the better cover");
        let only = |media| store.faces(GroupKey::Person(alice), media, 0, 100).unwrap();
        assert_eq!(only(MediaFilter::Videos).total, 1);
        assert_eq!(only(MediaFilter::Videos).faces[0].path, clip.path);
        assert_eq!(only(MediaFilter::Photos).total, 8);
        let stats = store.stats().unwrap();
        assert_eq!((stats.photos, stats.videos, stats.video_faces), (14, 1, 1));
    }

    #[test]
    fn prune_and_rename_follow_the_disk() {
        let (mut store, files) = library();
        let present: HashSet<PathBuf> = files[1..].iter().map(|f| f.path.clone()).collect();
        assert_eq!(store.prune(Path::new(r"Z:\otra"), &present).unwrap(), 0);
        assert_eq!(store.prune(Path::new(r"Z:\fotos"), &present).unwrap(), 1);
        assert_eq!(store.stats().unwrap().faces, 13);

        let to = PathBuf::from(r"Z:\fotos\2024\renombrada.jpg");
        store
            .rename_paths(&[(files[1].path.clone(), to.clone())])
            .unwrap();
        let mut moved = files[1].clone();
        moved.path = to;
        assert_eq!(store.stale(&[moved], 1).unwrap(), [false]);
    }
}
