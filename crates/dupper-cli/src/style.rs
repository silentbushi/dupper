//! `dupper estilo`: measures how much of a library is drawn (anime, illustration,
//! cartoon) on a sample, how many anime faces it has, and how drawn images mix into
//! the face groups already computed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Args;
use dupper_core::{MediaKind, ScanOptions, scan, storage};
use dupper_faces::{FaceStore, GroupKey};
use dupper_media::Ffmpeg;
use dupper_media::image::decode_fit;
use dupper_ml::FaceEngine;
use indicatif::{HumanCount, HumanDuration, ProgressBar, ProgressStyle};
use rayon::prelude::*;

#[derive(Args)]
pub struct StyleArgs {
    /// Carpeta con fotos
    path: PathBuf,

    /// Fotos a analizar, repartidas por toda la carpeta
    #[arg(long, default_value_t = 3000)]
    muestra: usize,
}

struct Sample {
    path: PathBuf,
    drawn: f32,
    anime_faces: usize,
}

pub fn run(args: StyleArgs) -> Result<()> {
    let root = std::path::absolute(&args.path)?;
    if !root.is_dir() {
        bail!("No es una carpeta accesible: {}", root.display());
    }
    let mut models = FaceEngine::load(&super::faces::ensure_models()?).map_err(anyhow::Error::msg)?;
    let ff = Ffmpeg::locate();
    let no_cancel = AtomicBool::new(false);
    let opts = ScanOptions {
        images: true,
        videos: false,
    };
    let files: Vec<_> = scan(&root, &opts, &no_cancel, |_| {})?
        .files
        .into_iter()
        .filter(|f| f.kind == MediaKind::Image)
        .collect();
    let step = (files.len() as f64 / args.muestra.max(1) as f64).max(1.0);
    let picked: Vec<PathBuf> = (0..args.muestra.min(files.len()))
        .map(|k| files[(k as f64 * step) as usize].path.clone())
        .collect();

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(storage::default_io_threads(&root))
        .build()?;
    let bar = ProgressBar::new(picked.len() as u64).with_style(
        ProgressStyle::with_template("[{bar:30.cyan/blue}] {human_pos}/{human_len} · {per_sec} · ETA {eta}")
            .unwrap()
            .progress_chars("=> "),
    );
    let started = Instant::now();
    let mut samples = Vec::new();
    for chunk in picked.chunks(48) {
        let decoded: Vec<_> = pool.install(|| {
            chunk
                .par_iter()
                .map(|p| (p.clone(), decode_fit(p, ff.as_ref(), 1024).map(|d| d.image.to_rgb8())))
                .collect()
        });
        for (path, img) in decoded {
            bar.inc(1);
            let Ok(img) = img else { continue };
            let drawn = models.drawn_score(&img).map_err(anyhow::Error::msg)?;
            let anime_faces = models.anime_faces(&img).map_err(anyhow::Error::msg)?.len();
            samples.push(Sample {
                path,
                drawn,
                anime_faces,
            });
        }
    }
    bar.finish_and_clear();

    let n = samples.len();
    let pct = |k: usize| 100.0 * k as f64 / n.max(1) as f64;
    let drawn: Vec<&Sample> = samples.iter().filter(|s| s.drawn >= 0.5).collect();
    let real: Vec<&Sample> = samples.iter().filter(|s| s.drawn < 0.5).collect();
    let sure = samples.iter().filter(|s| s.drawn >= 0.9 || s.drawn <= 0.1).count();
    println!(
        "✓ {} fotos de muestra (de {}) en {}",
        HumanCount(n as u64),
        HumanCount(files.len() as u64),
        HumanDuration(started.elapsed())
    );
    println!(
        "  Dibujo/anime/ilustración: {} ({:.1} %) · foto o render realista: {} ({:.1} %) · clasificación segura (≥ 90 %): {:.0} %",
        drawn.len(),
        pct(drawn.len()),
        real.len(),
        pct(real.len()),
        pct(sure)
    );
    let with_faces = |v: &[&Sample]| v.iter().filter(|s| s.anime_faces > 0).count();
    println!(
        "  Caras de anime: en {} de los dibujos ({} caras) · en {} de las fotos realistas",
        with_faces(&drawn),
        drawn.iter().map(|s| s.anime_faces).sum::<usize>(),
        with_faces(&real)
    );

    // How drawn images show up among the human-face groups.
    let store = FaceStore::open(&FaceStore::default_path().context("sin carpeta de datos")?)?;
    let by_path: HashMap<&PathBuf, &Sample> = samples.iter().map(|s| (&s.path, s)).collect();
    let mut human_in = (0usize, 0usize); // (faces in drawn images, faces in photos)
    let mut groups: HashMap<GroupKey, (usize, usize)> = HashMap::new();
    let mut sizes: HashMap<GroupKey, usize> = HashMap::new();
    for (path, group) in store.face_groups()? {
        if let Some(g) = group {
            *sizes.entry(g).or_default() += 1;
        }
        let Some(s) = by_path.get(&path) else { continue };
        let is_drawn = s.drawn >= 0.5;
        if is_drawn {
            human_in.0 += 1;
        } else {
            human_in.1 += 1;
        }
        if let Some(g) = group {
            let e = groups.entry(g).or_default();
            if is_drawn {
                e.0 += 1;
            } else {
                e.1 += 1;
            }
        }
    }
    println!(
        "  Caras humanas (InsightFace) en la muestra: {} en dibujos · {} en fotos realistas",
        human_in.0, human_in.1
    );
    let mut top: Vec<(GroupKey, usize)> = sizes.into_iter().collect();
    top.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!("  Mayores grupos de caras → caras muestreadas en dibujos / en fotos:");
    for (g, size) in top.into_iter().take(12) {
        let (d, r) = groups.get(&g).copied().unwrap_or_default();
        let share = if d + r > 0 { 100.0 * d as f64 / (d + r) as f64 } else { 0.0 };
        println!("    {size:>5} caras: {d:>4} / {r:<4} ({share:.0} % dibujo)");
    }
    Ok(())
}
