use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use xxhash_rust::xxh3::Xxh3;

/// Bytes read from each end of the file for the partial hash.
pub const PARTIAL_CHUNK: u64 = 64 * 1024;

/// Large sequential reads keep SMB throughput up.
const READ_BUF: usize = 1024 * 1024;

/// Number of bytes `partial_hash` reads for a file of `size` bytes.
pub fn partial_hash_cost(size: u64) -> u64 {
    size.min(2 * PARTIAL_CHUNK)
}

/// xxh3 of the first and last 64 KiB (whole file if smaller than 128 KiB).
///
/// Cheap pre-filter: two files of equal size whose partial hashes differ can't be
/// identical, so only the survivors need a full read.
pub fn partial_hash(path: &Path, size: u64) -> io::Result<u64> {
    let mut file = File::open(path)?;
    let mut hasher = Xxh3::new();
    let mut buf = Vec::with_capacity((2 * PARTIAL_CHUNK) as usize);

    if size <= 2 * PARTIAL_CHUNK {
        file.read_to_end(&mut buf)?;
        hasher.update(&buf);
    } else {
        (&mut file).take(PARTIAL_CHUNK).read_to_end(&mut buf)?;
        hasher.update(&buf);
        buf.clear();
        file.seek(SeekFrom::End(-(PARTIAL_CHUNK as i64)))?;
        file.take(PARTIAL_CHUNK).read_to_end(&mut buf)?;
        hasher.update(&buf);
    }
    Ok(hasher.digest())
}

/// BLAKE3 of the whole file content.
pub fn full_hash(path: &Path) -> io::Result<[u8; 32]> {
    let mut reader = BufReader::with_capacity(READ_BUF, File::open(path)?);
    let mut hasher = blake3::Hasher::new();
    io::copy(&mut reader, &mut hasher)?;
    Ok(*hasher.finalize().as_bytes())
}

pub fn to_hex(hash: &[u8; 32]) -> String {
    blake3::Hash::from_bytes(*hash).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn partial_hash_ignores_middle_of_large_files() {
        let dir = tempfile::tempdir().unwrap();
        let size = 3 * PARTIAL_CHUNK as usize;
        let a = vec![7u8; size];
        let mut b = a.clone();
        b[size / 2] = 8;
        fs::write(dir.path().join("a"), &a).unwrap();
        fs::write(dir.path().join("b"), &b).unwrap();

        let pa = partial_hash(&dir.path().join("a"), size as u64).unwrap();
        let pb = partial_hash(&dir.path().join("b"), size as u64).unwrap();
        assert_eq!(pa, pb);

        let fa = full_hash(&dir.path().join("a")).unwrap();
        let fb = full_hash(&dir.path().join("b")).unwrap();
        assert_ne!(fa, fb);
    }

    #[test]
    fn partial_hash_sees_tail_changes() {
        let dir = tempfile::tempdir().unwrap();
        let size = 3 * PARTIAL_CHUNK as usize;
        let a = vec![7u8; size];
        let mut b = a.clone();
        b[size - 1] = 8;
        fs::write(dir.path().join("a"), &a).unwrap();
        fs::write(dir.path().join("b"), &b).unwrap();

        let pa = partial_hash(&dir.path().join("a"), size as u64).unwrap();
        let pb = partial_hash(&dir.path().join("b"), size as u64).unwrap();
        assert_ne!(pa, pb);
    }

    #[test]
    fn full_hash_matches_blake3_reference() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), b"dupper").unwrap();
        let h = full_hash(&dir.path().join("a")).unwrap();
        assert_eq!(h, *blake3::hash(b"dupper").as_bytes());
    }
}
