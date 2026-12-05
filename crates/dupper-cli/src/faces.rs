//! `dupper faces`: finds faces and groups them by person, printing what it found.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::RwLock;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Args;
use dupper_core::{MediaKind, ProgressEvent, ScanOptions, scan, storage};
use dupper_faces::{ClusterParams, FaceKind, FaceStore};
use dupper_media::Ffmpeg;
use dupper_ml::{FaceEngine, analyze_faces, analyze_video_faces, models};
use indicatif::{HumanCount, HumanDuration, ProgressBar, ProgressStyle};

#[derive(Args)]
pub struct FacesArgs {
    /// Carpeta con fotos: local (D:\Fotos) o de red (\\NAS\Fotos)
    path: PathBuf,

    /// Base de datos de caras [por defecto: %LOCALAPPDATA%\Dupper\faces.db]
    #[arg(long, value_name = "ARCHIVO")]
    db: Option<PathBuf>,

    /// Similitud mínima (coseno, 0–1) entre caras de la misma persona
    #[arg(long, default_value_t = 0.5)]
    similitud: f32,

    /// Caras mínimas para proponer una persona
    #[arg(long, default_value_t = 3)]
    min_caras: usize,

    /// Analiza solo las primeras N fotos y videos (para pruebas)
    #[arg(long, value_name = "N")]
    limite: Option<usize>,

    /// No busca caras en los videos
    #[arg(long)]
    sin_videos: bool,

    /// Comprueba la cadena completa con N fotos: cada cara contra su reflejo
    #[arg(long, value_name = "N")]
    autoprueba: Option<usize>,
}

pub fn run(args: FacesArgs) -> Result<()> {
    let root = std::path::absolute(&args.path)
        .with_context(|| format!("Ruta inválida: {}", args.path.display()))?;
    if !root.is_dir() {
        bail!("No es una carpeta accesible: {}", root.display());
    }
    let ffmpeg = Ffmpeg::locate();
    let models = ensure_models()?;

    let started = Instant::now();
    let mut engine = FaceEngine::load(&models).map_err(anyhow::Error::msg)?;
    println!(
        "Modelos cargados en {} ms · {}",
        started.elapsed().as_millis(),
        engine.provider().label()
    );

    let no_cancel = AtomicBool::new(false);
    let spinner = ProgressBar::new_spinner().with_style(
        ProgressStyle::with_template("{spinner} Listando fotos… {human_pos}").unwrap(),
    );
    spinner.enable_steady_tick(Duration::from_millis(100));
    let opts = ScanOptions {
        images: true,
        videos: true,
    };
    let mut files = scan(&root, &opts, &no_cancel, |_| spinner.inc(1))?.files;
    spinner.finish_and_clear();
    let complete = args.limite.is_none();
    if let Some(n) = args.limite {
        files.truncate(n);
    }

    if let Some(n) = args.autoprueba {
        files.retain(|f| f.kind == MediaKind::Image);
        return self_check(&mut engine, &files, ffmpeg.as_ref(), n);
    }

    let db = match args.db {
        Some(p) => p,
        None => FaceStore::default_path().context("sin carpeta de datos local")?,
    };
    let mut store = FaceStore::open(&db)?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(storage::default_io_threads(&root))
        .build()?;
    let bar = RwLock::new(ProgressBar::hidden());
    let progress = |event: ProgressEvent| match event {
        ProgressEvent::StageStarted { stage, files } => {
            *bar.write().unwrap() = super::stage_bar(stage, files as u64);
        }
        ProgressEvent::FileDone { .. } => bar.read().unwrap().inc(1),
    };
    let analysis_started = Instant::now();
    let analysis = analyze_faces(
        &files,
        ffmpeg.as_ref(),
        &mut engine,
        &mut store,
        &pool,
        &no_cancel,
        &progress,
    )?;
    bar.read().unwrap().finish_and_clear();
    let analysis_time = analysis_started.elapsed();
    let videos_started = Instant::now();
    let videos = match ffmpeg.as_ref().filter(|_| !args.sin_videos) {
        Some(ff) => {
            let video_pool = rayon::ThreadPoolBuilder::new()
                .num_threads(storage::default_video_threads(&root).min(6))
                .build()?;
            let v = analyze_video_faces(
                &files,
                ff,
                &mut engine,
                &mut store,
                &video_pool,
                &no_cancel,
                &progress,
            )?;
            bar.read().unwrap().finish_and_clear();
            Some(v)
        }
        None => None,
    };
    let videos_time = videos_started.elapsed();

    let pruned = if complete {
        let present: HashSet<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
        store.prune(&root, &present)?
    } else {
        0
    };
    let params = ClusterParams {
        min_similarity: args.similitud,
        min_faces: args.min_caras,
        ..ClusterParams::HUMAN
    };
    let clusters = store.recluster(&params, &ClusterParams::ANIME)?;
    let stats = store.stats()?;
    let people = store.people(true)?;

    println!(
        "✓ {} fotos · {} analizadas ahora ({} dibujos; {} caras y {} personajes nuevos) · {} al día · {} errores · {}",
        HumanCount(analysis.images as u64),
        HumanCount(analysis.analyzed as u64),
        HumanCount(analysis.drawn as u64),
        HumanCount(analysis.faces as u64),
        HumanCount(analysis.anime_faces as u64),
        HumanCount(analysis.cache_hits as u64),
        HumanCount(analysis.errors.len() as u64),
        HumanDuration(analysis_time)
    );
    if analysis.analyzed > 0 {
        println!(
            "  {:.1} fotos/s",
            analysis.analyzed as f64 / analysis_time.as_secs_f64()
        );
    }
    match &videos {
        Some(v) => {
            println!(
                "✓ {} videos · {} analizados ahora ({} dibujos, omitidos; {} personas encontradas) · {} al día · {} errores · {}",
                HumanCount(v.videos as u64),
                HumanCount(v.analyzed as u64),
                HumanCount(v.drawn as u64),
                HumanCount(v.faces as u64),
                HumanCount(v.cache_hits as u64),
                HumanCount(v.errors.len() as u64),
                HumanDuration(videos_time)
            );
            if v.analyzed > 0 {
                println!("  {:.2} videos/s", v.analyzed as f64 / videos_time.as_secs_f64());
            }
            for e in v.errors.iter().take(5) {
                let path = e.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                println!("  ! {path}: {}", e.message);
            }
        }
        None if args.sin_videos => {}
        None => println!("  Videos omitidos: no se encontró FFmpeg"),
    }
    println!(
        "  Biblioteca: {} videos, {} caras en videos",
        HumanCount(stats.videos as u64),
        HumanCount(stats.video_faces as u64)
    );
    println!(
        "  Biblioteca: {} fotos ({} dibujos), {} con caras · {} caras reales, {} de personajes · {} personas y {} personajes con nombre{}",
        HumanCount(stats.photos as u64),
        HumanCount(stats.drawn as u64),
        HumanCount(stats.photos_with_faces as u64),
        HumanCount(stats.faces as u64),
        HumanCount(stats.anime_faces as u64),
        HumanCount(stats.people as u64),
        HumanCount(stats.characters as u64),
        if pruned > 0 {
            format!(" · {pruned} fotos que ya no existen olvidadas")
        } else {
            String::new()
        }
    );
    println!(
        "  Agrupado (similitud ≥ {}, ≥ {} caras): {} grupos, {} caras sueltas, {} ms",
        params.min_similarity,
        params.min_faces,
        HumanCount(clusters.clusters as u64),
        HumanCount(clusters.unclustered as u64),
        clusters.elapsed_ms
    );
    for (kind, label) in [(FaceKind::Human, "personas"), (FaceKind::Anime, "personajes")] {
        let sizes: Vec<String> = people
            .iter()
            .filter(|p| p.kind == kind)
            .take(15)
            .map(|p| p.faces.to_string())
            .collect();
        let groups = people.iter().filter(|p| p.kind == kind).count();
        if !sizes.is_empty() {
            println!("  {groups} grupos de {label}; mayores (caras): {}", sizes.join(", "));
        }
    }
    for e in analysis.errors.iter().take(5) {
        let path = e.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        println!("  ! {path}: {}", e.message);
    }
    println!("  Base de datos: {}", db.display());
    Ok(())
}

pub fn ensure_models() -> Result<dupper_ml::ModelFiles> {
    let dir = models::default_dir().context("sin carpeta de datos local")?;
    if let Some(found) = models::locate(&dir) {
        return Ok(found);
    }
    println!("Descargando modelos de reconocimiento (una sola vez)…");
    let bar = ProgressBar::new(models::download_size(&dir)).with_style(
        ProgressStyle::with_template("[{bar:30.cyan/blue}] {bytes}/{total_bytes} · {bytes_per_sec}")
            .unwrap()
            .progress_chars("=> "),
    );
    let no_cancel = AtomicBool::new(false);
    let found = models::download(&dir, &no_cancel, &|done, total| {
        bar.set_length(total);
        bar.set_position(done);
    })?;
    bar.finish_and_clear();
    println!("Modelos guardados en {}", dir.display());
    Ok(found)
}

fn self_check(
    engine: &mut FaceEngine,
    files: &[dupper_core::FileEntry],
    ff: Option<&Ffmpeg>,
    n: usize,
) -> Result<()> {
    let mut sims = Vec::new();
    let mut no_face = 0;
    for f in files.iter().take(n) {
        let Ok(decoded) = dupper_media::image::decode_fit(&f.path, ff, 2048) else {
            continue;
        };
        match dupper_ml::pipeline::mirror_similarity(engine, &decoded.image.to_rgb8())
            .map_err(anyhow::Error::msg)?
        {
            Some(s) => sims.push(s),
            None => no_face += 1,
        }
    }
    sims.sort_by(f32::total_cmp);
    if sims.is_empty() {
        println!("Ninguna de las {n} fotos tiene caras");
        return Ok(());
    }
    let pct = |p: f32| sims[((sims.len() - 1) as f32 * p) as usize];
    println!(
        "Cara vs. su reflejo en {} fotos ({} sin caras): mín {:.2} · p10 {:.2} · mediana {:.2} · máx {:.2}",
        sims.len(),
        no_face,
        sims[0],
        pct(0.1),
        pct(0.5),
        sims[sims.len() - 1]
    );
    Ok(())
}
