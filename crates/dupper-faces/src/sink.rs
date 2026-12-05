//! Where a face analysis stores what it finds: the local library, or (through
//! `dupper-remote`) the library server on the NAS.

use dupper_core::{FileEntry, Result};
use serde::{Deserialize, Serialize};

use crate::{FaceStore, NewFace};

/// The analysis of one photo or video.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileFaces {
    pub file: FileEntry,
    /// Size of the decoded image (or video frame).
    pub dims: (u32, u32),
    /// How likely it is drawn.
    pub drawn: Option<f32>,
    pub faces: Vec<NewFace>,
}

pub trait FaceSink {
    /// For each file, whether it still needs analysing with algorithm `version`.
    fn stale(&mut self, files: &[FileEntry], version: i64) -> Result<Vec<bool>>;
    /// Stores the analyses, replacing earlier ones of the same files.
    fn put(&mut self, version: i64, items: Vec<FileFaces>) -> Result<()>;
}

impl FaceSink for FaceStore {
    fn stale(&mut self, files: &[FileEntry], version: i64) -> Result<Vec<bool>> {
        FaceStore::stale(self, files, version)
    }

    fn put(&mut self, version: i64, items: Vec<FileFaces>) -> Result<()> {
        FaceStore::put(
            self,
            version,
            items.iter().map(|f| (&f.file, f.dims, f.drawn, f.faces.as_slice())),
        )
    }
}

/// Bytes as base64 in JSON (thumbnails), instead of an array of numbers.
pub mod base64 {
    use serde::{Deserialize, Deserializer, Serializer};

    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    pub fn decode(s: &str) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(s.len() / 4 * 3);
        let (mut acc, mut bits) = (0u32, 0);
        for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
            if c == b'=' {
                break;
            }
            let v = ALPHABET.iter().position(|&a| a == c)? as u32;
            acc = (acc << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        Some(out)
    }

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        decode(&s).ok_or_else(|| serde::de::Error::custom("base64 inválido"))
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn round_trips() {
            for data in [&b""[..], b"f", b"fo", b"foo", b"foob", &[0xFF, 0xD8, 0x00, 0x7F, 0x80]] {
                assert_eq!(super::decode(&super::encode(data)).unwrap(), data);
            }
            assert_eq!(super::encode(b"foobar"), "Zm9vYmFy");
            assert_eq!(super::encode(b"fo"), "Zm8=");
        }
    }
}
