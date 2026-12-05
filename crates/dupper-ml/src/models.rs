//! The models, downloaded once and checked against known SHA-256 sums into
//! `%LOCALAPPDATA%\Dupper\models`:
//!
//! - InsightFace "buffalo_l" (real faces): SCRFD detector and ArcFace embedder, from
//!   the official release zip. Licensed for non-commercial use.
//! - deepghs (drawn images), pinned to exact revisions on Hugging Face: the anime vs.
//!   photo classifier and CCIP character embedder (openrail), and the anime face
//!   detector (MIT).
//! - Google SigLIP 2 base (search by content, Apache 2.0), the ONNX export pinned on
//!   Hugging Face: image encoder, quantized text encoder and tokenizer. Downloaded
//!   only when search is first used.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

const PACK_URL: &str =
    "https://github.com/deepinsight/insightface/releases/download/v0.7/buffalo_l.zip";
/// Size of the InsightFace pack, used for progress if the server doesn't say.
const PACK_BYTES: u64 = 288_621_354;

enum Source {
    /// Inside the InsightFace zip.
    Pack,
    Url(&'static str),
}

struct Model {
    name: &'static str,
    bytes: u64,
    sha256: &'static str,
    source: Source,
}

const DETECTOR: Model = Model {
    name: "det_10g.onnx",
    bytes: 16_923_827,
    sha256: "5838f7fe053675b1c7a08b633df49e7af5495cee0493c7dcf6697200b85b5b91",
    source: Source::Pack,
};
const RECOGNIZER: Model = Model {
    name: "w600k_r50.onnx",
    bytes: 174_383_860,
    sha256: "4c06341c33c2ca1f86781dab0e829f88ad5b64be9fba56e56bc9ebdefc619e43",
    source: Source::Pack,
};
const STYLE: Model = Model {
    name: "anime_real_cls.onnx",
    bytes: 16_821_153,
    sha256: "c02d68cc7f56dbcbcd4f41a10df190385c1f963f22c4eefb8d162869800ed3b0",
    source: Source::Url(
        "https://huggingface.co/deepghs/anime_real_cls/resolve/097a6c1e9e62866a435810c883a45a7cb2c7077d/mobilenetv3_v1.4_dist/model.onnx",
    ),
};
const ANIME_DETECTOR: Model = Model {
    name: "anime_face_detect.onnx",
    bytes: 44_583_229,
    sha256: "403b5bc93b6ff789b7d183418df4a1364049bac00c24acd927604a7ff6891483",
    source: Source::Url(
        "https://huggingface.co/deepghs/anime_face_detection/resolve/784dc4c0bb692351ddcdbe6131a050b17d3025d5/face_detect_v1.4_s/model.onnx",
    ),
};
const CHARACTER: Model = Model {
    name: "ccip_feat.onnx",
    bytes: 150_248_245,
    sha256: "4ea118d16496274f4f6e08d3afc768cc592389e8f7f32f8732ce2215c228ac5f",
    source: Source::Url(
        "https://huggingface.co/deepghs/ccip_onnx/resolve/eb2acdd29af1703388d3d0c04221add322bc9110/ccip-caformer-24-randaug-pruned/model_feat.onnx",
    ),
};

const ALL: [&Model; 5] = [&DETECTOR, &RECOGNIZER, &STYLE, &ANIME_DETECTOR, &CHARACTER];


const SEARCH_VISION: Model = Model {
    name: "siglip2_vision.onnx",
    bytes: 371_807_752,
    sha256: "c0573e3f4140c3a7c4e9cc5912bd6b26a033b46a6a8e8af26cbea262b163bcad",
    source: Source::Url(
        "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/ba1f3b0843f24bc5417d38e19c37b287d719b2f4/onnx/vision_model.onnx",
    ),
};
const SEARCH_TEXT: Model = Model {
    name: "siglip2_text.onnx",
    bytes: 283_438_275,
    sha256: "3a0603d3a00c05a80a6ded4743c16aaac7b1e62cdcc7e362e7ce418659b96400",
    source: Source::Url(
        "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/ba1f3b0843f24bc5417d38e19c37b287d719b2f4/onnx/text_model_quantized.onnx",
    ),
};
const SEARCH_TOKENIZER: Model = Model {
    name: "siglip2_tokenizer.json",
    bytes: 34_363_039,
    sha256: "cb9140fae3ac5122c972d37adf83e1248471a38147ad76f8215c8872c6fd8322",
    source: Source::Url(
        "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/ba1f3b0843f24bc5417d38e19c37b287d719b2f4/tokenizer.json",
    ),
};
const SEARCH: [&Model; 3] = [&SEARCH_VISION, &SEARCH_TEXT, &SEARCH_TOKENIZER];

/// The search models: SigLIP 2 image and text encoders and its tokenizer.
#[derive(Debug, Clone)]
pub struct SearchModelFiles {
    pub vision: PathBuf,
    pub text: PathBuf,
    pub tokenizer: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ModelFiles {
    pub detector: PathBuf,
    pub recognizer: PathBuf,
    /// Drawn vs. photo classifier.
    pub style: PathBuf,
    pub anime_detector: PathBuf,
    /// CCIP character embeddings.
    pub character: PathBuf,
}

/// `%LOCALAPPDATA%\Dupper\models`.
pub fn default_dir() -> Option<PathBuf> {
    dupper_core::HashCache::default_path().and_then(|p| p.parent().map(|d| d.join("models")))
}

fn present(dir: &Path, m: &Model) -> bool {
    fs::metadata(dir.join(m.name)).is_ok_and(|md| md.len() == m.bytes)
}

/// The models in `dir`, if all were downloaded completely.
pub fn locate(dir: &Path) -> Option<ModelFiles> {
    ALL.iter().all(|m| present(dir, m)).then(|| ModelFiles {
        detector: dir.join(DETECTOR.name),
        recognizer: dir.join(RECOGNIZER.name),
        style: dir.join(STYLE.name),
        anime_detector: dir.join(ANIME_DETECTOR.name),
        character: dir.join(CHARACTER.name),
    })
}

/// Bytes still to download into `dir`.
pub fn download_size(dir: &Path) -> u64 {
    let pack = ALL
        .iter()
        .any(|m| matches!(m.source, Source::Pack) && !present(dir, m));
    let direct: u64 = ALL
        .iter()
        .filter(|m| matches!(m.source, Source::Url(_)) && !present(dir, m))
        .map(|m| m.bytes)
        .sum();
    direct + if pack { PACK_BYTES } else { 0 }
}

/// Downloads whatever models are missing from `dir`. `progress` gets `(bytes
/// downloaded, total)` across all of them.
pub fn download(
    dir: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64, u64),
) -> io::Result<ModelFiles> {
    fs::create_dir_all(dir)?;
    let total = download_size(dir);
    let mut done = 0u64;
    if ALL
        .iter()
        .any(|m| matches!(m.source, Source::Pack) && !present(dir, m))
    {
        let part = dir.join("buffalo_l.zip.part");
        let result = fetch(PACK_URL, &part, None, cancel, &mut |n| {
            done += n;
            progress(done, total)
        })
        .and_then(|_| extract(&part, dir));
        let _ = fs::remove_file(&part);
        result?;
    }
    fetch_missing(dir, &ALL, cancel, &mut |n| {
        done += n;
        progress(done, total)
    })?;
    locate(dir).ok_or_else(|| io::Error::other("los modelos descargados están incompletos"))
}

/// The search models in `dir`, if all were downloaded completely.
pub fn locate_search(dir: &Path) -> Option<SearchModelFiles> {
    SEARCH.iter().all(|m| present(dir, m)).then(|| SearchModelFiles {
        vision: dir.join(SEARCH_VISION.name),
        text: dir.join(SEARCH_TEXT.name),
        tokenizer: dir.join(SEARCH_TOKENIZER.name),
    })
}

/// Bytes of search models still to download into `dir`.
pub fn search_download_size(dir: &Path) -> u64 {
    SEARCH.iter().filter(|m| !present(dir, m)).map(|m| m.bytes).sum()
}

/// Downloads whatever search models are missing from `dir`.
pub fn download_search(
    dir: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64, u64),
) -> io::Result<SearchModelFiles> {
    fs::create_dir_all(dir)?;
    let total = search_download_size(dir);
    let mut done = 0u64;
    fetch_missing(dir, &SEARCH, cancel, &mut |n| {
        done += n;
        progress(done, total)
    })?;
    locate_search(dir).ok_or_else(|| io::Error::other("los modelos descargados están incompletos"))
}

/// Text half of the search models (encoder and tokenizer): all a server needs to
/// turn queries into vectors, without the image encoder.
#[derive(Debug, Clone)]
pub struct TextModelFiles {
    pub text: PathBuf,
    pub tokenizer: PathBuf,
}

pub fn locate_text(dir: &Path) -> Option<TextModelFiles> {
    [&SEARCH_TEXT, &SEARCH_TOKENIZER]
        .iter()
        .all(|m| present(dir, m))
        .then(|| TextModelFiles {
            text: dir.join(SEARCH_TEXT.name),
            tokenizer: dir.join(SEARCH_TOKENIZER.name),
        })
}

/// Downloads the text encoder and tokenizer into `dir` if missing.
pub fn download_text(dir: &Path, cancel: &AtomicBool) -> io::Result<TextModelFiles> {
    fs::create_dir_all(dir)?;
    fetch_missing(dir, &[&SEARCH_TEXT, &SEARCH_TOKENIZER], cancel, &mut |_| {})?;
    locate_text(dir).ok_or_else(|| io::Error::other("los modelos descargados están incompletos"))
}

/// Downloads each model of `models` with its own URL that isn't in `dir` yet.
fn fetch_missing(dir: &Path, models: &[&Model], cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> io::Result<()> {
    for m in models.iter().filter(|m| !present(dir, m)) {
        let Source::Url(url) = m.source else { continue };
        let tmp = dir.join(format!("{}.tmp", m.name));
        match fetch(url, &tmp, Some(m), cancel, progress) {
            Ok(()) => fs::rename(&tmp, dir.join(m.name))?,
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        }
    }
    Ok(())
}

/// Streams `url` into `to`, checking the SHA-256 of `model` if given.
fn fetch(
    url: &str,
    to: &Path,
    model: Option<&Model>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> io::Result<()> {
    let mut response = ureq::get(url)
        .call()
        .map_err(|e| io::Error::other(format!("no se pudieron descargar los modelos: {e}")))?;
    let mut reader = response.body_mut().as_reader();
    let mut out = BufWriter::new(File::create(to)?);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if model.is_some() {
            hasher.update(&buf[..n]);
        }
        out.write_all(&buf[..n])?;
        progress(n as u64);
    }
    out.flush()?;
    if let Some(m) = model {
        verify(m, hasher)?;
    }
    Ok(())
}

fn verify(m: &Model, hasher: Sha256) -> io::Result<()> {
    let sum: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum == m.sha256 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} descargado no coincide con el original (SHA-256 {sum})",
            m.name
        )))
    }
}

fn extract(zip_path: &Path, dir: &Path) -> io::Result<()> {
    let mut archive = zip::ZipArchive::new(File::open(zip_path)?).map_err(io::Error::other)?;
    for model in [&DETECTOR, &RECOGNIZER] {
        let name = archive
            .file_names()
            .filter_map(Result::ok)
            .find(|n| n.rsplit('/').next() == Some(model.name))
            .map(|n| n.into_owned())
            .ok_or_else(|| io::Error::other(format!("{} no está en el paquete", model.name)))?;
        let mut entry = archive.by_name(&name).map_err(io::Error::other)?;
        let tmp = dir.join(format!("{}.tmp", model.name));
        let mut out = BufWriter::new(File::create(&tmp)?);
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])?;
        }
        out.flush()?;
        drop(out);
        if let Err(e) = verify(model, hasher) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, dir.join(model.name))?;
    }
    Ok(())
}
