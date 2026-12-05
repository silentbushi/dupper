//! Finds and embeds the faces of every photo that changed since it was last analysed.
//!
//! Each photo is first classified as drawn or real. Real photos go through SCRFD +
//! ArcFace (people); drawn ones through the anime face detector + CCIP (characters).
//!
//! Decoding (the slow part over a NAS) and input preparation run on the I/O pool;
//! one thread feeds the GPU, embedding faces from several photos per batch, and saves
//! results every few dozen photos so a cancelled run keeps its work.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;

use dupper_core::{Error, FileEntry, MediaKind, ProgressEvent, ScanError, Stage};
use dupper_faces::{FaceKind, FaceSink, FileFaces, NewFace};
use dupper_media::Ffmpeg;
use dupper_media::image::decode_fit;
use image::RgbImage;
use rayon::prelude::*;

use crate::align::{align, thumbnail};
use crate::anime;
use crate::detect::{Detection, detector_input};
use crate::engine::{CHARACTER_BATCH, EMBED_BATCH, FaceEngine};

/// Bump when detection or embeddings change so photos get analysed again.
/// 2: drawn images and anime characters.
pub const FACES_VERSION: i64 = 2;
/// Photos are decoded to fit this box: enough detail for faces that are a small part
/// of a large photo, without holding 50-megapixel buffers.
const DECODE_SIZE: u32 = 2048;
const DETECT_THRESHOLD: f32 = 0.5;
/// Faces kept: confident and big enough to recognise.
const MIN_SCORE: f32 = 0.6;
const MIN_FACE_PIXELS: f32 = 40.0;
/// Crowds: only the most confident faces of a photo (or of a video).
pub(crate) const MAX_FACES: usize = 20;
/// Decoded photos waiting for the GPU.
const QUEUE: usize = 8;
/// Photos saved per transaction.
const SAVE_EVERY: usize = 64;

#[derive(Debug, Default)]
pub struct FaceAnalysis {
    pub images: usize,
    /// Photos analysed in this run (the rest were up to date).
    pub analyzed: usize,
    /// Of those, drawn.
    pub drawn: usize,
    pub cache_hits: usize,
    /// Real faces found in the analysed photos.
    pub faces: usize,
    /// Anime character faces found in the analysed photos.
    pub anime_faces: usize,
    pub errors: Vec<ScanError>,
}

/// A decoded photo with the inputs of every model ready.
struct Prepared {
    idx: usize,
    image: RgbImage,
    style: Vec<f32>,
    human: (Vec<f32>, f32),
    anime: (Vec<f32>, f32),
}

fn prepare(idx: usize, image: RgbImage) -> Prepared {
    Prepared {
        idx,
        style: anime::square_input(&image),
        human: detector_input(&image),
        anime: anime::detector_input(&image),
        image,
    }
}

/// A photo whose faces are detected, waiting for their embeddings.
struct Waiting {
    idx: usize,
    dims: (u32, u32),
    drawn: f32,
    faces: Vec<NewFace>,
}

/// Collects detected faces across photos so the embedders run on full batches, then
/// saves finished photos in groups.
struct Batcher<'a> {
    files: &'a [FileEntry],
    waiting: Vec<Waiting>,
    /// Aligned real faces and character crops, in the order of the waiting faces.
    human: Vec<RgbImage>,
    characters: Vec<RgbImage>,
    done: Vec<Waiting>,
    faces: usize,
    anime_faces: usize,
}

impl Batcher<'_> {
    fn push(&mut self, engine: &mut FaceEngine, store: &mut dyn FaceSink, item: Waiting, crops: Vec<RgbImage>, kind: FaceKind) -> Result<(), Error> {
        match kind {
            FaceKind::Human => self.human.extend(crops),
            FaceKind::Anime => self.characters.extend(crops),
        }
        self.waiting.push(item);
        if self.human.len() >= EMBED_BATCH || self.characters.len() >= CHARACTER_BATCH * 4 {
            self.embed(engine)?;
        }
        if self.done.len() >= SAVE_EVERY {
            self.save(store)?;
        }
        Ok(())
    }

    fn embed(&mut self, engine: &mut FaceEngine) -> Result<(), Error> {
        let human = if self.human.is_empty() {
            Vec::new()
        } else {
            engine.embed(&self.human).map_err(Error::Invalid)?
        };
        let characters = if self.characters.is_empty() {
            Vec::new()
        } else {
            engine.characters(&self.characters).map_err(Error::Invalid)?
        };
        let (mut human, mut characters) = (human.into_iter(), characters.into_iter());
        for mut w in self.waiting.drain(..) {
            for f in &mut w.faces {
                let next = match f.kind {
                    FaceKind::Human => {
                        self.faces += 1;
                        human.next()
                    }
                    FaceKind::Anime => {
                        self.anime_faces += 1;
                        characters.next()
                    }
                };
                f.embedding = next.unwrap_or_default();
            }
            self.done.push(w);
        }
        self.human.clear();
        self.characters.clear();
        Ok(())
    }

    fn save(&mut self, store: &mut dyn FaceSink) -> Result<(), Error> {
        if self.done.is_empty() {
            return Ok(());
        }
        let files = self.files;
        store.put(
            FACES_VERSION,
            self.done
                .drain(..)
                .map(|w| FileFaces {
                    file: files[w.idx].clone(),
                    dims: w.dims,
                    drawn: Some(w.drawn),
                    faces: w.faces,
                })
                .collect(),
        )
    }

    fn finish(&mut self, engine: &mut FaceEngine, store: &mut dyn FaceSink) -> Result<(), Error> {
        self.embed(engine)?;
        self.save(store)
    }
}

/// The real faces worth keeping in an image, best first, from an input made by
/// [`detector_input`].
pub(crate) fn human_faces(engine: &mut FaceEngine, input: (Vec<f32>, f32)) -> Result<Vec<Detection>, Error> {
    Ok(engine
        .detect(input.0, input.1, DETECT_THRESHOLD)
        .map_err(Error::Invalid)?
        .into_iter()
        .filter(|d| d.score >= MIN_SCORE && d.width().min(d.height()) >= MIN_FACE_PIXELS)
        .take(MAX_FACES)
        .collect())
}

/// A real face ready to store once its embedding is set.
pub(crate) fn human_face(image: &RgbImage, d: &Detection) -> NewFace {
    let (w, h) = image.dimensions();
    let (fw, fh) = (w as f32, h as f32);
    NewFace {
        kind: FaceKind::Human,
        bbox: normalized_box(&d.bbox, fw, fh),
        score: d.score,
        landmarks: d.landmarks.map(|[x, y]| [x / fw, y / fh]),
        pixels: d.width().min(d.height()),
        embedding: Vec::new(),
        thumb: thumbnail(image, &d.bbox),
        video_ms: None,
    }
}

fn normalized_box(b: &[f32; 4], w: f32, h: f32) -> [f32; 4] {
    [
        (b[0] / w).clamp(0.0, 1.0),
        (b[1] / h).clamp(0.0, 1.0),
        (b[2] / w).clamp(0.0, 1.0),
        (b[3] / h).clamp(0.0, 1.0),
    ]
}

/// Detects the faces of one photo (embeddings still empty) and returns them with
/// the crops to embed and their kind.
fn detect_faces(engine: &mut FaceEngine, p: Prepared) -> Result<(Waiting, Vec<RgbImage>, FaceKind), Error> {
    let drawn = engine.drawn_score_of(p.style).map_err(Error::Invalid)?;
    let (w, h) = p.image.dimensions();
    let (fw, fh) = (w as f32, h as f32);
    let big_enough = |b: &[f32; 4]| (b[2] - b[0]).min(b[3] - b[1]) >= MIN_FACE_PIXELS;

    let (faces, crops, kind) = if drawn >= anime::DRAWN {
        let found: Vec<(f32, [f32; 4])> = engine
            .anime_faces_of(p.anime.0, p.anime.1)
            .map_err(Error::Invalid)?
            .into_iter()
            .filter(|(_, b)| big_enough(b))
            .take(MAX_FACES)
            .collect();
        let crops = found
            .iter()
            .map(|(_, b)| anime::character_crop(&p.image, b))
            .collect();
        let faces = found
            .iter()
            .map(|(score, b)| NewFace {
                kind: FaceKind::Anime,
                bbox: normalized_box(b, fw, fh),
                score: *score,
                landmarks: [[0.0; 2]; 5],
                pixels: (b[2] - b[0]).min(b[3] - b[1]),
                embedding: Vec::new(),
                thumb: thumbnail(&p.image, b),
                video_ms: None,
            })
            .collect();
        (faces, crops, FaceKind::Anime)
    } else {
        let keep = human_faces(engine, p.human)?;
        let crops = keep.iter().map(|d| align(&p.image, &d.landmarks)).collect();
        let faces = keep.iter().map(|d| human_face(&p.image, d)).collect();
        (faces, crops, FaceKind::Human)
    };
    Ok((
        Waiting {
            idx: p.idx,
            dims: (w, h),
            drawn,
            faces,
        },
        crops,
        kind,
    ))
}

/// Sanity check of the whole chain on a real photo: the embedding of its most
/// confident face against the same face in the mirrored photo. The same person
/// scores well above [`dupper_faces::ClusterParams::HUMAN`]'s threshold; `None`
/// if no face was found.
pub fn mirror_similarity(engine: &mut FaceEngine, image: &RgbImage) -> Result<Option<f32>, String> {
    let mut embed_best = |img: &RgbImage| -> Result<Option<Vec<f32>>, String> {
        let (input, scale) = detector_input(img);
        let Some(best) = engine.detect(input, scale, DETECT_THRESHOLD)?.into_iter().next() else {
            return Ok(None);
        };
        let crop = align(img, &best.landmarks);
        Ok(engine.embed(&[crop])?.pop())
    };
    let original = embed_best(image)?;
    let mirrored = embed_best(&image::imageops::flip_horizontal(image))?;
    Ok(original
        .zip(mirrored)
        .map(|(a, b)| dupper_faces::similarity(&a, &b)))
}

/// Analyses every photo in `files` not already up to date in `store`. Videos are
/// skipped. On cancellation the photos finished so far are kept.
pub fn analyze_faces(
    files: &[FileEntry],
    ff: Option<&Ffmpeg>,
    engine: &mut FaceEngine,
    store: &mut dyn FaceSink,
    pool: &rayon::ThreadPool,
    cancel: &AtomicBool,
    progress: &(dyn Fn(ProgressEvent) + Sync),
) -> dupper_core::Result<FaceAnalysis> {
    let images: Vec<usize> = (0..files.len())
        .filter(|&i| files[i].kind == MediaKind::Image)
        .collect();
    let entries: Vec<FileEntry> = images.iter().map(|&i| files[i].clone()).collect();
    let stale = store.stale(&entries, FACES_VERSION)?;
    let todo: Vec<usize> = images
        .iter()
        .zip(&stale)
        .filter(|(_, s)| **s)
        .map(|(&i, _)| i)
        .collect();

    let mut analysis = FaceAnalysis {
        images: images.len(),
        cache_hits: images.len() - todo.len(),
        ..Default::default()
    };
    progress(ProgressEvent::StageStarted {
        stage: Stage::Faces,
        files: images.len(),
    });
    for (&i, _) in images.iter().zip(&stale).filter(|(_, s)| !**s) {
        progress(ProgressEvent::FileDone {
            stage: Stage::Faces,
            bytes: files[i].size,
        });
    }

    let (tx, rx) = sync_channel::<Result<Prepared, (usize, io::Error)>>(QUEUE);
    let stop = AtomicBool::new(false);
    let mut batcher = Batcher {
        files,
        waiting: Vec::new(),
        human: Vec::new(),
        characters: Vec::new(),
        done: Vec::new(),
        faces: 0,
        anime_faces: 0,
    };
    let mut failure: Option<Error> = None;
    std::thread::scope(|s| {
        let (todo, stop) = (&todo, &stop);
        s.spawn(move || {
            pool.install(|| {
                todo.par_iter().for_each_with(tx, |tx, &i| {
                    if cancel.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let prepared = decode_fit(&files[i].path, ff, DECODE_SIZE)
                        .map(|d| prepare(i, d.image.to_rgb8()))
                        .map_err(|e| (i, e));
                    let _ = tx.send(prepared);
                });
            });
        });

        for msg in rx.iter() {
            if failure.is_some() {
                continue; // drain so the decoders can finish
            }
            let idx = match &msg {
                Ok(p) => p.idx,
                Err((i, _)) => *i,
            };
            match msg {
                Err((i, e)) => analysis.errors.push(ScanError {
                    path: Some(files[i].path.clone()),
                    message: format!("no se pudo leer la foto: {e}"),
                }),
                Ok(p) => {
                    let step = detect_faces(engine, p).and_then(|(item, crops, kind)| {
                        if item.drawn >= anime::DRAWN {
                            analysis.drawn += 1;
                        }
                        batcher.push(engine, store, item, crops, kind)
                    });
                    match step {
                        Ok(()) => analysis.analyzed += 1,
                        Err(e) => {
                            failure = Some(e);
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                }
            }
            progress(ProgressEvent::FileDone {
                stage: Stage::Faces,
                bytes: files[idx].size,
            });
        }
    });

    // Keep what was finished, even when stopping early.
    let saved = batcher.finish(engine, store);
    if let Some(e) = failure {
        return Err(e);
    }
    saved?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    analysis.faces = batcher.faces;
    analysis.anime_faces = batcher.anime_faces;
    Ok(analysis)
}
