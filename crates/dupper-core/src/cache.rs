use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::{CaptureMeta, FileEntry, ImageMeta, Result, VideoFingerprint, VideoMeta};

/// Hashes known for a file whose size and mtime haven't changed since they were computed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CachedHashes {
    pub partial: Option<u64>,
    pub full: Option<[u8; 32]>,
}

/// SQLite cache of file hashes keyed by path, valid while `(size, mtime)` match.
/// Makes re-scans of an unchanged NAS folder close to instant.
pub struct HashCache {
    conn: Connection,
}

impl HashCache {
    /// `%LOCALAPPDATA%\Dupper\cache.db` on Windows (platform equivalent elsewhere).
    pub fn default_path() -> Option<PathBuf> {
        dirs::data_local_dir().map(|d| d.join("Dupper").join("cache.db"))
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| crate::Error::Io {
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
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS hashes (
                path    TEXT PRIMARY KEY,
                size    INTEGER NOT NULL,
                mtime   INTEGER NOT NULL,
                partial INTEGER,
                full    BLOB
            );
            CREATE TABLE IF NOT EXISTS videos (
                path        TEXT PRIMARY KEY,
                size        INTEGER NOT NULL,
                mtime       INTEGER NOT NULL,
                fp_version  INTEGER NOT NULL,
                width       INTEGER NOT NULL,
                height      INTEGER NOT NULL,
                duration_ms INTEGER NOT NULL,
                bitrate     INTEGER NOT NULL,
                codec       TEXT NOT NULL,
                frames      BLOB NOT NULL,
                flat_mask   INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS images (
                path       TEXT PRIMARY KEY,
                size       INTEGER NOT NULL,
                mtime      INTEGER NOT NULL,
                fp_version INTEGER NOT NULL,
                width      INTEGER NOT NULL,
                height     INTEGER NOT NULL,
                taken_at   TEXT,
                camera     TEXT,
                phash      INTEGER
            );
            CREATE TABLE IF NOT EXISTS captures (
                path       TEXT PRIMARY KEY,
                size       INTEGER NOT NULL,
                mtime      INTEGER NOT NULL,
                version    INTEGER NOT NULL,
                taken_at   TEXT,
                camera     TEXT
            );",
        )?;
        // Up to v0.3 EXIF times were stored as `2019-06-18 14-59-14`.
        conn.execute_batch(
            "UPDATE images
             SET taken_at = substr(taken_at, 1, 13) || ':' || substr(taken_at, 15, 2) || ':' || substr(taken_at, 18, 2)
             WHERE taken_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9] [0-9][0-9]-[0-9][0-9]-[0-9][0-9]'",
        )?;
        Ok(Self { conn })
    }

    /// Cached metadata and pHash (`None` for flat images) for `file`, if computed by
    /// algorithm `version` and the file hasn't changed since.
    pub fn get_image(
        &self,
        file: &FileEntry,
        version: i64,
    ) -> Result<Option<(ImageMeta, Option<u64>)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT width, height, taken_at, camera, phash FROM images
             WHERE path = ?1 AND size = ?2 AND mtime = ?3 AND fp_version = ?4",
        )?;
        let row = stmt
            .query_row(
                params![path_key(&file.path), file.size as i64, file.mtime, version],
                |r| {
                    let meta = ImageMeta {
                        width: r.get(0)?,
                        height: r.get(1)?,
                        taken_at: r.get(2)?,
                        camera: r.get(3)?,
                    };
                    Ok((meta, r.get::<_, Option<i64>>(4)?.map(|h| h as u64)))
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn put_images<'a>(
        &mut self,
        version: i64,
        items: impl IntoIterator<Item = (&'a FileEntry, &'a ImageMeta, Option<u64>)>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO images
                 (path, size, mtime, fp_version, width, height, taken_at, camera, phash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for (file, meta, phash) in items {
                stmt.execute(params![
                    path_key(&file.path),
                    file.size as i64,
                    file.mtime,
                    version,
                    meta.width,
                    meta.height,
                    meta.taken_at,
                    meta.camera,
                    phash.map(|h| h as i64),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Moves cached entries along with renamed files (`(from, to)` pairs), so a
    /// renamed video doesn't have to be fingerprinted again.
    pub fn rename_paths(&mut self, moved: &[(PathBuf, PathBuf)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for table in ["hashes", "videos", "images", "captures"] {
            let mut stmt = tx.prepare_cached(&format!(
                "UPDATE OR REPLACE {table} SET path = ?2 WHERE path = ?1"
            ))?;
            for (from, to) in moved {
                stmt.execute(params![path_key(from), path_key(to)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Cached capture metadata for `file`, if read by algorithm `version` and the file
    /// hasn't changed since.
    pub fn get_capture(&self, file: &FileEntry, version: i64) -> Result<Option<CaptureMeta>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT taken_at, camera FROM captures
             WHERE path = ?1 AND size = ?2 AND mtime = ?3 AND version = ?4",
        )?;
        let row = stmt
            .query_row(
                params![path_key(&file.path), file.size as i64, file.mtime, version],
                |r| {
                    Ok(CaptureMeta {
                        taken_at: r.get(0)?,
                        camera: r.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn put_captures<'a>(
        &mut self,
        version: i64,
        items: impl IntoIterator<Item = (&'a FileEntry, &'a CaptureMeta)>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO captures (path, size, mtime, version, taken_at, camera)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (file, meta) in items {
                stmt.execute(params![
                    path_key(&file.path),
                    file.size as i64,
                    file.mtime,
                    version,
                    meta.taken_at,
                    meta.camera,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Cached metadata and fingerprint for `file`, if computed by algorithm `version`
    /// and the file hasn't changed since.
    pub fn get_video(
        &self,
        file: &FileEntry,
        version: i64,
    ) -> Result<Option<(VideoMeta, VideoFingerprint)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT width, height, duration_ms, bitrate, codec, frames, flat_mask FROM videos
             WHERE path = ?1 AND size = ?2 AND mtime = ?3 AND fp_version = ?4",
        )?;
        let row = stmt
            .query_row(
                params![path_key(&file.path), file.size as i64, file.mtime, version],
                |r| {
                    let meta = VideoMeta {
                        width: r.get(0)?,
                        height: r.get(1)?,
                        duration_ms: r.get::<_, i64>(2)? as u64,
                        bitrate: r.get::<_, i64>(3)? as u64,
                        codec: r.get(4)?,
                    };
                    let bytes: Vec<u8> = r.get(5)?;
                    let flat = r.get::<_, i64>(6)? as u64;
                    let frames = bytes
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .enumerate()
                        .map(|(i, c)| {
                            let flat_frame = i < 64 && flat & (1 << i) != 0;
                            (!flat_frame).then(|| u64::from_le_bytes(*c))
                        })
                        .collect();
                    Ok((meta, VideoFingerprint { frames }))
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn put_videos<'a>(
        &mut self,
        version: i64,
        items: impl IntoIterator<Item = (&'a FileEntry, &'a VideoMeta, &'a VideoFingerprint)>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO videos
                 (path, size, mtime, fp_version, width, height, duration_ms, bitrate, codec, frames, flat_mask)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?;
            for (file, meta, fp) in items {
                let mut bytes = Vec::with_capacity(fp.frames.len() * 8);
                let mut flat = 0u64;
                for (i, frame) in fp.frames.iter().enumerate() {
                    bytes.extend_from_slice(&frame.unwrap_or(0).to_le_bytes());
                    if frame.is_none() && i < 64 {
                        flat |= 1 << i;
                    }
                }
                stmt.execute(params![
                    path_key(&file.path),
                    file.size as i64,
                    file.mtime,
                    version,
                    meta.width,
                    meta.height,
                    meta.duration_ms as i64,
                    meta.bitrate as i64,
                    meta.codec,
                    bytes,
                    flat as i64,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Cached hashes for `file`, or `None` if unknown or the file changed since.
    pub fn get(&self, file: &FileEntry) -> Result<Option<CachedHashes>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT size, mtime, partial, full FROM hashes WHERE path = ?1")?;
        let row = stmt
            .query_row(params![path_key(&file.path)], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<Vec<u8>>>(3)?,
                ))
            })
            .optional()?;
        Ok(row.and_then(|(size, mtime, partial, full)| {
            (size as u64 == file.size && mtime == file.mtime).then(|| CachedHashes {
                partial: partial.map(|p| p as u64),
                full: full.and_then(|b| b.try_into().ok()),
            })
        }))
    }

    /// Stores hashes in one transaction. For an unchanged file, new values are merged
    /// with the cached ones; a changed file (size or mtime differs) replaces the row.
    pub fn put_many<'a>(
        &mut self,
        items: impl IntoIterator<Item = (&'a FileEntry, CachedHashes)>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO hashes (path, size, mtime, partial, full) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(path) DO UPDATE SET
                    partial = CASE WHEN size = excluded.size AND mtime = excluded.mtime
                                   THEN COALESCE(excluded.partial, partial) ELSE excluded.partial END,
                    full    = CASE WHEN size = excluded.size AND mtime = excluded.mtime
                                   THEN COALESCE(excluded.full, full) ELSE excluded.full END,
                    size    = excluded.size,
                    mtime   = excluded.mtime",
            )?;
            for (file, hashes) in items {
                stmt.execute(params![
                    path_key(&file.path),
                    file.size as i64,
                    file.mtime,
                    hashes.partial.map(|p| p as i64),
                    hashes.full.as_ref().map(|f| f.as_slice()),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MediaKind;

    fn entry(size: u64, mtime: i64) -> FileEntry {
        FileEntry {
            path: PathBuf::from(r"\\NAS\Fotos\a.jpg"),
            size,
            mtime,
            kind: MediaKind::Image,
            video: None,
            image: None,
        }
    }

    #[test]
    fn fixes_exif_times_stored_by_older_versions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        let f = entry(10, 1);
        let meta = |taken_at: &str| ImageMeta {
            width: 1,
            height: 1,
            taken_at: Some(taken_at.into()),
            camera: None,
        };
        HashCache::open(&path)
            .unwrap()
            .put_images(1, [(&f, &meta("2019-06-18 14-59-14"), None)])
            .unwrap();
        let cache = HashCache::open(&path).unwrap();
        let (got, _) = cache.get_image(&f, 1).unwrap().unwrap();
        assert_eq!(got.taken_at.as_deref(), Some("2019-06-18 14:59:14"));
    }

    #[test]
    fn capture_round_trip_and_invalidation() {
        let mut cache = HashCache::open_in_memory().unwrap();
        let f = entry(10, 1);
        let meta = CaptureMeta {
            taken_at: Some("2023-07-14 18:22:05".into()),
            camera: Some("Pixel 7".into()),
        };
        cache.put_captures(1, [(&f, &meta)]).unwrap();
        assert_eq!(cache.get_capture(&f, 1).unwrap(), Some(meta));
        assert_eq!(cache.get_capture(&f, 2).unwrap(), None, "other version");
        assert_eq!(
            cache.get_capture(&entry(10, 2), 1).unwrap(),
            None,
            "file changed"
        );

        let mut renamed = f.clone();
        renamed.path = PathBuf::from(r"\\NAS\Fotos\2023\b.jpg");
        cache
            .rename_paths(&[(f.path.clone(), renamed.path.clone())])
            .unwrap();
        assert_eq!(cache.get_capture(&f, 1).unwrap(), None);
        assert!(
            cache.get_capture(&renamed, 1).unwrap().is_some(),
            "follows the file"
        );
    }

    #[test]
    fn merges_hashes_for_unchanged_file() {
        let mut cache = HashCache::open_in_memory().unwrap();
        let f = entry(10, 100);
        cache
            .put_many([(
                &f,
                CachedHashes {
                    partial: Some(1),
                    full: None,
                },
            )])
            .unwrap();
        cache
            .put_many([(
                &f,
                CachedHashes {
                    partial: None,
                    full: Some([9; 32]),
                },
            )])
            .unwrap();

        let got = cache.get(&f).unwrap().unwrap();
        assert_eq!(
            got,
            CachedHashes {
                partial: Some(1),
                full: Some([9; 32])
            }
        );
    }

    #[test]
    fn invalidates_when_file_changes() {
        let mut cache = HashCache::open_in_memory().unwrap();
        let old = entry(10, 100);
        cache
            .put_many([(
                &old,
                CachedHashes {
                    partial: Some(1),
                    full: Some([9; 32]),
                },
            )])
            .unwrap();

        let changed = entry(10, 200);
        assert_eq!(cache.get(&changed).unwrap(), None);

        cache
            .put_many([(
                &changed,
                CachedHashes {
                    partial: Some(2),
                    full: None,
                },
            )])
            .unwrap();
        let got = cache.get(&changed).unwrap().unwrap();
        assert_eq!(
            got,
            CachedHashes {
                partial: Some(2),
                full: None
            }
        );
    }

    #[test]
    fn persists_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sub").join("cache.db");
        let f = entry(10, 100);
        {
            let mut cache = HashCache::open(&db).unwrap();
            cache
                .put_many([(
                    &f,
                    CachedHashes {
                        partial: Some(5),
                        full: None,
                    },
                )])
                .unwrap();
        }
        let cache = HashCache::open(&db).unwrap();
        assert_eq!(cache.get(&f).unwrap().unwrap().partial, Some(5));
    }

    #[test]
    fn video_round_trip_and_invalidation() {
        let mut cache = HashCache::open_in_memory().unwrap();
        let f = entry(10, 100);
        let meta = VideoMeta {
            width: 1080,
            height: 1920,
            duration_ms: 76_992,
            bitrate: 5_098_454,
            codec: "h264".into(),
        };
        let fp = VideoFingerprint {
            frames: vec![Some(u64::MAX), None, Some(42)],
        };
        cache.put_videos(1, [(&f, &meta, &fp)]).unwrap();

        assert_eq!(cache.get_video(&f, 1).unwrap(), Some((meta, fp)));

        let img = ImageMeta {
            width: 4032,
            height: 3024,
            taken_at: Some("2024-05-01 10:00:00".into()),
            camera: None,
        };
        cache.put_images(1, [(&f, &img, Some(u64::MAX))]).unwrap();
        assert_eq!(
            cache.get_image(&f, 1).unwrap(),
            Some((img.clone(), Some(u64::MAX)))
        );
        cache.put_images(1, [(&f, &img, None)]).unwrap();
        assert_eq!(
            cache.get_image(&f, 1).unwrap(),
            Some((img, None)),
            "flat image"
        );
        assert_eq!(cache.get_image(&f, 2).unwrap(), None);
        assert_eq!(
            cache.get_video(&f, 2).unwrap(),
            None,
            "other algorithm version"
        );
        assert_eq!(
            cache.get_video(&entry(10, 200), 1).unwrap(),
            None,
            "file changed"
        );
    }
}
