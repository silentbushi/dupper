//! Indexes a folder for search by content: one vector per photo, and one per
//! sampled frame of each video (every 10 s, at most 8).
//!
//! Decoding (the slow part over a NAS) runs on the I/O pool; one thread feeds the
//! GPU in full batches and saves every few dozen files, so a cancelled run keeps
//! its work.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;

use dupper_core::{Error, FileEntry, MediaKind, ProgressEvent, ScanError, Stage};
use dupper_media::Ffmpeg;
use dupper_media::image::decode_fit;
use dupper_media::video::{color_frames, frame_times, probe};
use dupper_search::{FileItems, NewItem, SearchSink};
use rayon::prelude::*;

use crate::search::{IMAGE_BATCH, ImageEncoder, image_input};

/// Bump when sampling or the model changes so files get indexed again.
pub const SEARCH_VERSION: i64 = 1;
/// Photos and frames are decoded to fit this box: twice the model's input, enough
/// for a clean downscale.
const DECODE_SIZE: u32 = 448;
const FRAME_EVERY_MS: u64 = 10_000;
const MAX_FRAMES: usize = 8;
/// Files with their inputs ready, waiting for the GPU.
const QUEUE: usize = 16;
/// Files saved per transaction.
const SAVE_EVERY: usize = 128;

#[derive(Debug, Default)]
pub struct SearchAnalysis {
    pub images: usize,
    pub videos: usize,
    /// Files indexed in this run (the rest were up to date).
    pub analyzed: usize,
    pub cache_hits: usize,
    pub errors: Vec<ScanError>,
}

/// Model inputs of one file: the photo, or each sampled frame with its time.
type Inputs = Vec<(Option<u64>, Vec<f32>)>;

fn prepare(file: &FileEntry, ff: Option<&Ffmpeg>) -> io::Result<Inputs> {
    match file.kind {
        MediaKind::Image => {
            let decoded = decode_fit(&file.path, ff, DECODE_SIZE)?;
            Ok(vec![(None, image_input(&decoded.image.to_rgb8()))])
        }
        MediaKind::Video => {
            let ff = ff.ok_or_else(|| io::Error::other("se necesita FFmpeg para los videos"))?;
            let meta = probe(ff, &file.path)?;
            let times = frame_times(meta.duration_ms, FRAME_EVERY_MS, MAX_FRAMES);
            let frames = color_frames(ff, &file.path, meta.duration_ms, &times, DECODE_SIZE);
            if frames.is_empty() {
                return Err(io::Error::other("no se pudo leer ningún fotograma"));
            }
            Ok(frames
                .iter()
                .map(|(ms, frame)| (Some(*ms), image_input(frame)))
                .collect())
        }
    }
}

/// Indexes every photo (and, with FFmpeg, every video) in `files` not already up
/// to date in `store`. On cancellation the files finished so far are kept.
pub fn index_for_search(
    files: &[FileEntry],
    ff: Option<&Ffmpeg>,
    engine: &mut ImageEncoder,
    store: &mut dyn SearchSink,
    pool: &rayon::ThreadPool,
    cancel: &AtomicBool,
    progress: &(dyn Fn(ProgressEvent) + Sync),
) -> dupper_core::Result<SearchAnalysis> {
    let wanted: Vec<usize> = (0..files.len())
        .filter(|&i| files[i].kind == MediaKind::Image || ff.is_some())
        .collect();
    let entries: Vec<FileEntry> = wanted.iter().map(|&i| files[i].clone()).collect();
    let stale = store.stale(&entries, SEARCH_VERSION)?;
    let todo: Vec<usize> = wanted
        .iter()
        .zip(&stale)
        .filter(|(_, s)| **s)
        .map(|(&i, _)| i)
        .collect();
    let mut analysis = SearchAnalysis {
        images: wanted.iter().filter(|&&i| files[i].kind == MediaKind::Image).count(),
        videos: wanted.iter().filter(|&&i| files[i].kind == MediaKind::Video).count(),
        cache_hits: wanted.len() - todo.len(),
        ..Default::default()
    };
    progress(ProgressEvent::StageStarted {
        stage: Stage::Search,
        files: wanted.len(),
    });
    for _ in 0..analysis.cache_hits {
        progress(ProgressEvent::FileDone {
            stage: Stage::Search,
            bytes: 0,
        });
    }

    let (tx, rx) = sync_channel::<(usize, io::Result<Inputs>)>(QUEUE);
    let stop = AtomicBool::new(false);
    // Files whose inputs wait for the next batch, and files ready to save.
    let mut waiting: Vec<(usize, Inputs)> = Vec::new();
    let mut queued = 0usize;
    let mut done: Vec<(usize, Vec<NewItem>)> = Vec::new();
    let mut failure: Option<Error> = None;

    let flush = |engine: &mut ImageEncoder, waiting: &mut Vec<(usize, Inputs)>, done: &mut Vec<(usize, Vec<NewItem>)>| -> Result<(), Error> {
        let inputs: Vec<Vec<f32>> = waiting
            .iter_mut()
            .flat_map(|(_, inputs)| inputs.iter_mut().map(|(_, input)| std::mem::take(input)))
            .collect();
        let mut vectors = engine.embed_inputs(&inputs).map_err(Error::Invalid)?.into_iter();
        for (idx, inputs) in waiting.drain(..) {
            let items = inputs
                .into_iter()
                .filter_map(|(ms, _)| {
                    Some(NewItem {
                        video_ms: ms,
                        embedding: vectors.next()?,
                    })
                })
                .collect();
            done.push((idx, items));
        }
        Ok(())
    };
    let save = |store: &mut dyn SearchSink, done: &mut Vec<(usize, Vec<NewItem>)>| {
        if done.is_empty() {
            return Ok(());
        }
        store.put(
            SEARCH_VERSION,
            done.drain(..)
                .map(|(i, items)| FileItems {
                    file: files[i].clone(),
                    items,
                })
                .collect(),
        )
    };

    std::thread::scope(|s| {
        let (todo, stop) = (&todo, &stop);
        s.spawn(move || {
            pool.install(|| {
                todo.par_iter().for_each_with(tx, |tx, &i| {
                    if cancel.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let _ = tx.send((i, prepare(&files[i], ff)));
                });
            });
        });

        for (idx, msg) in rx.iter() {
            if failure.is_some() {
                continue; // drain so the decoders can finish
            }
            match msg {
                Err(e) => analysis.errors.push(ScanError {
                    path: Some(files[idx].path.clone()),
                    message: format!("no se pudo leer: {e}"),
                }),
                Ok(inputs) => {
                    queued += inputs.len();
                    waiting.push((idx, inputs));
                    analysis.analyzed += 1;
                    let step = (|| {
                        if queued >= IMAGE_BATCH {
                            flush(engine, &mut waiting, &mut done)?;
                            queued = 0;
                        }
                        if done.len() >= SAVE_EVERY {
                            save(store, &mut done)?;
                        }
                        Ok::<(), Error>(())
                    })();
                    if let Err(e) = step {
                        failure = Some(e);
                        stop.store(true, Ordering::Relaxed);
                    }
                }
            }
            progress(ProgressEvent::FileDone {
                stage: Stage::Search,
                bytes: files[idx].size,
            });
        }
    });

    // Keep what was finished, even when stopping early.
    let finished = if failure.is_none() {
        flush(engine, &mut waiting, &mut done)
    } else {
        Ok(())
    };
    let saved = save(store, &mut done);
    if let Some(e) = failure {
        return Err(e);
    }
    finished?;
    saved?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    Ok(analysis)
}
