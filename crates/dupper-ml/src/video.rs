//! Faces of people in videos (drawn characters are left to photos).
//!
//! A video is sampled every couple of seconds; drawn videos (anime, cartoons) are
//! skipped. Every face of every frame is embedded, then faces of the same person
//! are collapsed so each person counts once per video, kept at the frame where
//! they show best.
//!
//! Like photos, frames are extracted on an I/O pool (FFmpeg) while one thread
//! feeds the GPU; results are saved every few videos so a cancelled run keeps them.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;

use dupper_core::{Error, FileEntry, MediaKind, ProgressEvent, ScanError, Stage};
use dupper_faces::{FaceSink, FileFaces, NewFace, similarity};
use dupper_media::Ffmpeg;
use dupper_media::video::{color_frames, frame_times, probe};
use image::RgbImage;
use rayon::prelude::*;

use crate::align::align;
use crate::anime;
use crate::detect::detector_input;
use crate::engine::FaceEngine;
use crate::pipeline::{MAX_FACES, human_face, human_faces};

/// Bump when video sampling or detection changes so videos get analysed again.
/// 2: people linked across frames, kept by their most typical face.
pub const VIDEO_FACES_VERSION: i64 = 2;
/// One frame every this many milliseconds…
const FRAME_EVERY_MS: u64 = 2_000;
/// …but no more than this many per video (a long video gets them spread out).
const MAX_FRAMES: usize = 40;
/// Frames are shrunk to fit this box: a face filling a tenth of a 1080p frame is
/// still ~90 px.
const FRAME_SIDE: u32 = 960;
/// Frames checked to tell a drawn video from a filmed one.
const STYLE_FRAMES: usize = 8;
/// Two faces of one video at least this similar are the same person. Different
/// people rarely pass 0.3; the same person in hard poses often sits at 0.4–0.5
/// (measured on a feature-length video).
const SAME_PERSON: f32 = 0.4;
/// From this many frames on, a face must show in at least two of them.
const SINGLE_FACE_MAX_FRAMES: usize = 8;
/// Videos with their frames waiting for the GPU (each holds up to 40 frames).
const QUEUE: usize = 2;
/// Videos saved per transaction.
const SAVE_EVERY: usize = 16;

#[derive(Debug, Default)]
pub struct VideoFaceAnalysis {
    pub videos: usize,
    /// Videos analysed in this run (the rest were up to date).
    pub analyzed: usize,
    /// Of those, drawn (skipped).
    pub drawn: usize,
    pub cache_hits: usize,
    /// People found: one face per person and video.
    pub faces: usize,
    pub errors: Vec<ScanError>,
}

/// A video analysed and waiting to be saved: file, frame size, drawn, faces.
type Finished = (usize, (u32, u32), f32, Vec<NewFace>);

/// Frames sampled from a video: `(milliseconds, frame)`.
fn sample(ff: &Ffmpeg, file: &FileEntry) -> io::Result<Vec<(u64, RgbImage)>> {
    let meta = probe(ff, &file.path)?;
    let times = frame_times(meta.duration_ms, FRAME_EVERY_MS, MAX_FRAMES);
    let frames = color_frames(ff, &file.path, meta.duration_ms, &times, FRAME_SIDE);
    if frames.is_empty() {
        return Err(io::Error::other("no se pudo leer ningún fotograma"));
    }
    Ok(frames)
}

/// The people in a video: how likely it is drawn, and one face per person
/// (empty for drawn videos).
fn video_faces(engine: &mut FaceEngine, frames: &[(u64, RgbImage)]) -> Result<(f32, Vec<NewFace>), Error> {
    let step = frames.len().div_ceil(STYLE_FRAMES).max(1);
    let mut styles = Vec::new();
    for (_, frame) in frames.iter().step_by(step) {
        styles.push(engine.drawn_score(frame).map_err(Error::Invalid)?);
    }
    styles.sort_by(f32::total_cmp);
    let drawn = styles[styles.len() / 2];
    if drawn >= anime::DRAWN {
        return Ok((drawn, Vec::new()));
    }

    let mut found = Vec::new();
    let mut crops = Vec::new();
    for (k, (_, frame)) in frames.iter().enumerate() {
        for d in human_faces(engine, detector_input(frame))? {
            crops.push(align(frame, &d.landmarks));
            found.push((k, d));
        }
    }
    if found.is_empty() {
        return Ok((drawn, Vec::new()));
    }
    let embeddings = engine.embed(&crops).map_err(Error::Invalid)?;
    let quality: Vec<f32> = found
        .iter()
        .map(|(_, d)| d.score * d.width().min(d.height()).min(160.0))
        .collect();
    // In a long enough sample, a face seen once is usually a blur or a passer-by.
    let min_faces = if frames.len() >= SINGLE_FACE_MAX_FRAMES { 2 } else { 1 };
    let faces = distinct_people(&quality, &embeddings, SAME_PERSON, min_faces)
        .into_iter()
        .take(MAX_FACES)
        .map(|i| {
            let (k, d) = &found[i];
            let (ms, frame) = &frames[*k];
            let mut face = human_face(frame, d);
            face.embedding = embeddings[i].clone();
            face.video_ms = Some(*ms);
            face
        })
        .collect();
    Ok((drawn, faces))
}

/// One face per person. Faces linked by a chain of pairs at least `same` similar
/// are one person (across a video the same face turns, moves and changes light,
/// so frames far apart may only resemble each other through the ones between).
/// Each person is represented by their most typical face (the most similar to
/// the rest), the quality breaking ties; people seen in fewer than `min_faces`
/// faces are dropped. Most-seen first.
fn distinct_people(quality: &[f32], embeddings: &[Vec<f32>], same: f32, min_faces: usize) -> Vec<usize> {
    let n = embeddings.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut sim = vec![0f32; n * n];
    for i in 0..n {
        for j in i + 1..n {
            let s = similarity(&embeddings[i], &embeddings[j]);
            sim[i * n + j] = s;
            sim[j * n + i] = s;
            if s >= same {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut people: std::collections::HashMap<usize, Vec<usize>> = std::collections::HashMap::new();
    for i in 0..n {
        let r = root(&mut parent, i);
        people.entry(r).or_default().push(i);
    }
    let mut kept: Vec<(usize, usize)> = people
        .into_values()
        .filter(|members| members.len() >= min_faces)
        .map(|members| {
            let typical = |i: usize| members.iter().map(|&j| sim[i * n + j]).sum::<f32>();
            let rep = *members
                .iter()
                .max_by(|&&a, &&b| {
                    typical(a)
                        .total_cmp(&typical(b))
                        .then(quality[a].total_cmp(&quality[b]))
                })
                .expect("a person has faces");
            (members.len(), rep)
        })
        .collect();
    kept.sort_by(|a, b| b.0.cmp(&a.0).then(quality[b.1].total_cmp(&quality[a.1])));
    kept.into_iter().map(|(_, rep)| rep).collect()
}

/// Analyses every video in `files` not already up to date in `store`. Images are
/// skipped. On cancellation the videos finished so far are kept.
pub fn analyze_video_faces(
    files: &[FileEntry],
    ff: &Ffmpeg,
    engine: &mut FaceEngine,
    store: &mut dyn FaceSink,
    pool: &rayon::ThreadPool,
    cancel: &AtomicBool,
    progress: &(dyn Fn(ProgressEvent) + Sync),
) -> dupper_core::Result<VideoFaceAnalysis> {
    let videos: Vec<usize> = (0..files.len())
        .filter(|&i| files[i].kind == MediaKind::Video)
        .collect();
    let entries: Vec<FileEntry> = videos.iter().map(|&i| files[i].clone()).collect();
    let stale = store.stale(&entries, VIDEO_FACES_VERSION)?;
    let todo: Vec<usize> = videos
        .iter()
        .zip(&stale)
        .filter(|(_, s)| **s)
        .map(|(&i, _)| i)
        .collect();

    let mut analysis = VideoFaceAnalysis {
        videos: videos.len(),
        cache_hits: videos.len() - todo.len(),
        ..Default::default()
    };
    progress(ProgressEvent::StageStarted {
        stage: Stage::VideoFaces,
        files: videos.len(),
    });
    for _ in 0..analysis.cache_hits {
        progress(ProgressEvent::FileDone {
            stage: Stage::VideoFaces,
            bytes: 0,
        });
    }

    let (tx, rx) = sync_channel::<(usize, io::Result<Vec<(u64, RgbImage)>>)>(QUEUE);
    let stop = AtomicBool::new(false);
    let mut done: Vec<Finished> = Vec::new();
    let save = |store: &mut dyn FaceSink, done: &mut Vec<Finished>| {
        if done.is_empty() {
            return Ok(());
        }
        store.put(
            VIDEO_FACES_VERSION,
            done.drain(..)
                .map(|(i, dims, drawn, faces)| FileFaces {
                    file: files[i].clone(),
                    dims,
                    drawn: Some(drawn),
                    faces,
                })
                .collect(),
        )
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
                    let _ = tx.send((i, sample(ff, &files[i])));
                });
            });
        });

        for (idx, msg) in rx.iter() {
            if failure.is_some() {
                continue; // drain so the extractors can finish
            }
            match msg {
                Err(e) => analysis.errors.push(ScanError {
                    path: Some(files[idx].path.clone()),
                    message: format!("no se pudo leer el video: {e}"),
                }),
                Ok(frames) => {
                    let step = video_faces(engine, &frames).and_then(|(drawn, faces)| {
                        if drawn >= anime::DRAWN {
                            analysis.drawn += 1;
                        }
                        analysis.faces += faces.len();
                        done.push((idx, frames[0].1.dimensions(), drawn, faces));
                        if done.len() >= SAVE_EVERY {
                            save(store, &mut done)?;
                        }
                        Ok(())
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
                stage: Stage::VideoFaces,
                bytes: files[idx].size,
            });
        }
    });

    // Keep what was finished, even when stopping early.
    let saved = save(store, &mut done);
    if let Some(e) = failure {
        return Err(e);
    }
    saved?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    Ok(analysis)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: &[f32]) -> Vec<f32> {
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / n).collect()
    }

    #[test]
    fn each_person_counts_once_by_their_most_typical_face() {
        // Ana turning from one side to the other: the ends only resemble each
        // other through the frontal faces between them. Luis twice, and a face
        // unlike anyone.
        let ana_left = unit(&[1.0, 0.0, 0.0, -0.8]);
        let ana = unit(&[1.0, 0.0, 0.0, 0.0]);
        let ana_right = unit(&[1.0, 0.0, 0.0, 0.8]);
        let luis = unit(&[0.0, 1.0, 0.0, 0.0]);
        let luis_lit = unit(&[0.1, 1.0, 0.2, 0.0]);
        let stranger = unit(&[0.0, 0.0, 1.0, 0.0]);
        assert!(similarity(&ana_left, &ana_right) < SAME_PERSON);
        let embeddings = vec![ana_left, luis, ana_right, ana, stranger, luis_lit];
        // The sharpest faces are the turned ones, but the frontal one represents Ana.
        let quality = [90.0, 60.0, 80.0, 30.0, 70.0, 50.0];
        assert_eq!(distinct_people(&quality, &embeddings, SAME_PERSON, 1), [3, 1, 4]);
        assert_eq!(distinct_people(&quality, &embeddings, SAME_PERSON, 2), [3, 1]);
    }
}
