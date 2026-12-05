//! `dupper buscar`: indexes a folder for search by content and ranks it against
//! descriptions. Prints which folders the best matches are in, not the files.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::RwLock;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Args;
use dupper_core::{ProgressEvent, ScanOptions, scan, storage};
use dupper_media::Ffmpeg;
use dupper_ml::{ImageEncoder, TextEncoder, index_for_search, models};
use dupper_search::{Media, SearchStore};
use indicatif::{HumanCount, HumanDuration, ProgressBar, ProgressStyle};

#[derive(Args)]
pub struct SearchArgs {
    /// Carpeta con fotos y videos
    path: PathBuf,

    /// Descripciones a buscar (una por argumento)
    #[arg(long = "texto", value_name = "TEXTO")]
    texts: Vec<String>,

    /// Cuántos resultados resumir por descripción
    #[arg(long, default_value_t = 50)]
    top: usize,

    /// Base de datos del índice [por defecto: %LOCALAPPDATA%\Dupper\search.db]
    #[arg(long, value_name = "ARCHIVO")]
    db: Option<PathBuf>,

    /// No indexa: solo busca en lo ya indexado
    #[arg(long)]
    sin_indexar: bool,
}

pub fn run(args: SearchArgs) -> Result<()> {
    let root = std::path::absolute(&args.path).with_context(|| format!("Ruta inválida: {}", args.path.display()))?;
    if !root.is_dir() {
        bail!("No es una carpeta accesible: {}", root.display());
    }
    let ffmpeg = Ffmpeg::locate();
    let dir = models::default_dir().context("sin carpeta de datos local")?;
    let files = match models::locate_search(&dir) {
        Some(f) => f,
        None => {
            println!("Descargando modelos de búsqueda (una sola vez)…");
            let bar = ProgressBar::new(models::search_download_size(&dir));
            let found = models::download_search(&dir, &AtomicBool::new(false), &|done, total| {
                bar.set_length(total);
                bar.set_position(done);
            })?;
            bar.finish_and_clear();
            found
        }
    };
    let started = Instant::now();
    let mut engine = ImageEncoder::load(&files).map_err(anyhow::Error::msg)?;
    let mut text_encoder = TextEncoder::load(&files).map_err(anyhow::Error::msg)?;
    println!("Modelos cargados en {} ms · {}", started.elapsed().as_millis(), engine.provider().label());

    let db = match args.db {
        Some(p) => p,
        None => SearchStore::default_path().context("sin carpeta de datos local")?,
    };
    let mut store = SearchStore::open(&db)?;
    if !args.sin_indexar {
        let no_cancel = AtomicBool::new(false);
        let spinner = ProgressBar::new_spinner().with_style(ProgressStyle::with_template("{spinner} Listando… {human_pos}").unwrap());
        spinner.enable_steady_tick(Duration::from_millis(100));
        let opts = ScanOptions { images: true, videos: true };
        let listed = scan(&root, &opts, &no_cancel, |_| spinner.inc(1))?.files;
        spinner.finish_and_clear();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(storage::default_io_threads(&root))
            .start_handler(|_| storage::background_thread())
            .build()?;
        let bar = RwLock::new(ProgressBar::hidden());
        let progress = |event: ProgressEvent| match event {
            ProgressEvent::StageStarted { stage, files } => *bar.write().unwrap() = super::stage_bar(stage, files as u64),
            ProgressEvent::FileDone { .. } => bar.read().unwrap().inc(1),
        };
        let t = Instant::now();
        let analysis = index_for_search(&listed, ffmpeg.as_ref(), &mut engine, &mut store, &pool, &no_cancel, &progress)?;
        bar.read().unwrap().finish_and_clear();
        let present: HashSet<PathBuf> = listed.iter().map(|f| f.path.clone()).collect();
        store.prune(&root, &present)?;
        println!(
            "✓ {} fotos y {} videos · {} indexados ahora · {} al día · {} errores · {}",
            HumanCount(analysis.images as u64),
            HumanCount(analysis.videos as u64),
            HumanCount(analysis.analyzed as u64),
            HumanCount(analysis.cache_hits as u64),
            HumanCount(analysis.errors.len() as u64),
            HumanDuration(t.elapsed())
        );
        if analysis.analyzed > 0 {
            println!("  {:.1} archivos/s", analysis.analyzed as f64 / t.elapsed().as_secs_f64());
        }
        for e in analysis.errors.iter().take(5) {
            let path = e.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            println!("  ! {path}: {}", e.message);
        }
    }
    let stats = store.stats()?;
    println!("  Índice: {} fotos, {} videos · {}", HumanCount(stats.photos as u64), HumanCount(stats.videos as u64), db.display());

    for text in &args.texts {
        let t = Instant::now();
        let query = text_encoder.embed(text).map_err(anyhow::Error::msg)?;
        let hits = store.search(&query, Media::All, 0, args.top)?;
        let elapsed = t.elapsed();
        // Folder of each hit relative to the root, to judge without opening files.
        let mut folders: BTreeMap<String, usize> = BTreeMap::new();
        for h in &hits {
            let rel = h.path.parent().and_then(|p| p.strip_prefix(&root).ok()).map_or_else(String::new, |p| p.display().to_string());
            *folders.entry(rel).or_default() += 1;
        }
        let mut folders: Vec<(String, usize)> = folders.into_iter().collect();
        folders.sort_by_key(|f| std::cmp::Reverse(f.1));
        let videos = hits.iter().filter(|h| h.video_ms.is_some()).count();
        println!(
            "\n«{text}» · {} ms · puntuación {:.3}–{:.3} · {} fotos, {} videos",
            elapsed.as_millis(),
            hits.last().map_or(0.0, |h| h.score),
            hits.first().map_or(0.0, |h| h.score),
            hits.len() - videos,
            videos
        );
        for (folder, n) in folders.iter().take(6) {
            println!("  {n:>3}  {}", if folder.is_empty() { "(raíz)" } else { folder });
        }
    }
    Ok(())
}
