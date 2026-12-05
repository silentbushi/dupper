use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use dupper_core::{HashCache, MediaKind, ScanError, ScanOptions, scan, storage};
use dupper_dedup::{
    DupGroup, ExactStats, MatchKind, ProgressEvent, Stage, find_exact, merge_similar_images,
    merge_similar_videos,
};
use dupper_media::{Ffmpeg, analyze_captures, analyze_images, analyze_videos};
use dupper_rename::{DateSource, DirIndex, RenameOptions, Status};
use indicatif::{HumanBytes, HumanCount, HumanDuration, ProgressBar, ProgressStyle};
use serde::Serialize;

mod faces;
mod nas;
mod search;
mod style;

/// Bumped whenever the JSON report layout changes incompatibly.
const REPORT_FORMAT_VERSION: u32 = 3;
const TOP_GROUPS_SHOWN: usize = 10;

#[derive(Parser)]
#[command(
    name = "dupper",
    version,
    about = "Encuentra fotos y videos duplicados"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Analiza una carpeta y reporta duplicados exactos. Solo lectura: no borra nada.
    Scan(ScanArgs),
    /// Muestra cómo quedarían los nombres con una plantilla. Solo lectura: no
    /// renombra nada (para aplicar, usa la app, que permite deshacer).
    Rename(RenameArgs),
    /// Busca caras en las fotos y las agrupa por persona (en la GPU con DirectML si
    /// está disponible). Los nombres se ponen desde la app.
    Faces(faces::FacesArgs),
    /// Mide en una muestra cuánto es dibujo/anime y cuántas caras de anime hay.
    Estilo(style::StyleArgs),
    /// Prepara la búsqueda por contenido de una carpeta y busca por texto.
    Buscar(search::SearchArgs),
    /// Empareja con el servidor del NAS, sube la biblioteca y lo prueba.
    Nas(nas::NasArgs),
}

#[derive(Args)]
struct RenameArgs {
    /// Carpeta a organizar
    path: PathBuf,

    /// Plantilla del nombre: {fecha:%Y-%m-%d_%H%M%S}, {camara}, {secuencia:03}, {original}
    #[arg(long, default_value = "{fecha:%Y-%m-%d_%H%M%S}")]
    plantilla: String,

    /// Carpetas de destino relativas a PATH, p. ej. "{fecha:%Y}/{fecha:%m}"
    #[arg(long, default_value = "")]
    carpetas: String,

    /// Deja sin tocar los archivos cuya única fecha es la de modificación
    #[arg(long)]
    solo_con_fecha: bool,

    /// Tipos de archivo a incluir
    #[arg(long, value_enum, default_value_t = Kinds::All)]
    kinds: Kinds,

    /// Ejemplos a mostrar
    #[arg(long, default_value_t = 20)]
    ejemplos: usize,

    /// Guarda el plan completo en este archivo JSON
    #[arg(short, long, value_name = "ARCHIVO")]
    out: Option<PathBuf>,
}

#[derive(Args)]
struct ScanArgs {
    /// Carpeta a analizar: local (D:\Fotos) o de red (\\NAS\Fotos)
    path: PathBuf,

    /// Guarda el reporte completo en este archivo JSON
    #[arg(short, long, value_name = "ARCHIVO")]
    out: Option<PathBuf>,

    /// Tipos de archivo a incluir
    #[arg(long, value_enum, default_value_t = Kinds::All)]
    kinds: Kinds,

    /// Hilos de lectura [por defecto: 6 en red, núcleos de CPU en local]
    #[arg(long, value_name = "N")]
    threads: Option<usize>,

    /// Ruta de la caché de hashes [por defecto: %LOCALAPPDATA%\Dupper\cache.db]
    #[arg(long, value_name = "ARCHIVO", conflicts_with = "no_cache")]
    cache: Option<PathBuf>,

    /// No usar ni actualizar la caché de hashes
    #[arg(long)]
    no_cache: bool,

    /// Busca también fotos y videos casi iguales (redimensionados, recomprimidos).
    /// Los videos y HEIC requieren FFmpeg
    #[arg(long)]
    similar: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Kinds {
    All,
    Images,
    Videos,
}

#[derive(Serialize)]
struct Report<'a> {
    format_version: u32,
    dupper_version: &'static str,
    root: &'a Path,
    generated_at_unix: u64,
    elapsed_ms: u64,
    summary: Summary,
    groups: &'a [DupGroup],
    errors: &'a [ScanError],
}

#[derive(Serialize)]
struct Summary {
    files_scanned: usize,
    images: usize,
    videos: usize,
    bytes_scanned: u64,
    duplicate_groups: usize,
    exact_groups: usize,
    similar_groups: usize,
    /// Copies that could be removed while keeping one file per group.
    redundant_files: usize,
    reclaimable_bytes: u64,
    errors: usize,
    #[serde(flatten)]
    pipeline: ExactStats,
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Scan(args) => run_scan(args),
        Command::Rename(args) => run_rename(args),
        Command::Faces(args) => faces::run(args),
        Command::Estilo(args) => style::run(args),
        Command::Buscar(args) => search::run(args),
        Command::Nas(args) => nas::run(args),
    }
}

impl Kinds {
    fn options(self) -> ScanOptions {
        match self {
            Kinds::All => ScanOptions::default(),
            Kinds::Images => ScanOptions {
                images: true,
                videos: false,
            },
            Kinds::Videos => ScanOptions {
                images: false,
                videos: true,
            },
        }
    }
}

fn run_rename(args: RenameArgs) -> Result<()> {
    let root = std::path::absolute(&args.path)
        .with_context(|| format!("Ruta inválida: {}", args.path.display()))?;
    if !root.is_dir() {
        bail!("No es una carpeta accesible: {}", root.display());
    }
    let opts = RenameOptions {
        name_template: args.plantilla,
        folder_template: args.carpetas,
        skip_undated: args.solo_con_fecha,
        ..Default::default()
    };
    // Fail on a bad template before reading anything.
    dupper_rename::plan(&root, &[], &[], &opts, &mut DirIndex::new())
        .map_err(anyhow::Error::msg)?;

    let ffmpeg = Ffmpeg::locate();
    if ffmpeg.is_none() {
        eprintln!(
            "⚠ FFmpeg no encontrado: los videos usarán la fecha del nombre o de modificación."
        );
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(storage::default_io_threads(&root))
        .build()?;
    let mut cache = HashCache::default_path()
        .map(|p| HashCache::open(&p))
        .transpose()?;
    let started = Instant::now();
    let no_cancel = AtomicBool::new(false);
    let spinner = ProgressBar::new_spinner().with_style(
        ProgressStyle::with_template("{spinner} Listando archivos… {human_pos}").unwrap(),
    );
    spinner.enable_steady_tick(Duration::from_millis(100));
    let scanned = scan(&root, &args.kinds.options(), &no_cancel, |_| spinner.inc(1))?;
    spinner.finish_and_clear();

    let bar = RwLock::new(ProgressBar::hidden());
    let progress = |event: ProgressEvent| match event {
        ProgressEvent::StageStarted { stage, files } => {
            *bar.write().unwrap() = stage_bar(stage, files as u64);
        }
        ProgressEvent::FileDone { .. } => bar.read().unwrap().inc(1),
    };
    let analysis = analyze_captures(
        &scanned.files,
        ffmpeg.as_ref(),
        cache.as_mut(),
        &pool,
        &no_cancel,
        &progress,
    )?;
    bar.read().unwrap().finish_and_clear();

    let mut dirs = DirIndex::new();
    dirs.preload(&scanned.files, &pool);
    let plan_started = Instant::now();
    let plan = dupper_rename::plan(&root, &scanned.files, &analysis.captures, &opts, &mut dirs)
        .map_err(anyhow::Error::msg)?;
    let s = &plan.stats;
    println!(
        "✓ {} archivos en {} grupos · {} metadatos desde caché · {}",
        HumanCount(s.files as u64),
        HumanCount(s.units as u64),
        HumanCount(analysis.cache_hits as u64),
        HumanDuration(started.elapsed())
    );
    println!(
        "  Fecha tomada de: EXIF {} · QuickTime {} · nombre {} · fecha de modificación {}",
        HumanCount(s.from_exif as u64),
        HumanCount(s.from_quicktime as u64),
        HumanCount(s.from_name as u64),
        HumanCount(s.from_modified as u64)
    );
    println!(
        "  Cambiarían {} archivos ({} con sufijo por conflicto) · {} ya tienen ese nombre · {} sin fecha real omitidos · plan en {} ms",
        HumanCount(s.moving as u64),
        HumanCount(s.suffixed as u64),
        HumanCount(s.unchanged as u64),
        HumanCount(s.undated as u64),
        plan_started.elapsed().as_millis()
    );
    let rel = |p: &Path| p.strip_prefix(&root).unwrap_or(p).display().to_string();
    let changing: Vec<_> = plan
        .units
        .iter()
        .filter(|u| matches!(u.status, Status::Rename | Status::Suffixed))
        .collect();
    let step = (changing.len() / args.ejemplos.max(1)).max(1);
    println!("\nEjemplos:");
    for u in changing.iter().step_by(step).take(args.ejemplos) {
        let source = match u.source {
            DateSource::Exif => "EXIF",
            DateSource::QuickTime => "QuickTime",
            DateSource::Name => "nombre",
            DateSource::Modified => "modif.",
        };
        println!(
            "  {:<9} {}  →  {}",
            source,
            rel(&u.files[0].from),
            rel(&u.files[0].to)
        );
        for f in &u.files[1..] {
            println!("  {:<9}   + {}  →  {}", "", rel(&f.from), rel(&f.to));
        }
    }
    if !analysis.errors.is_empty() {
        println!(
            "\n⚠ {} archivos sin metadatos legibles",
            analysis.errors.len()
        );
    }
    if let Some(out) = &args.out {
        let file =
            File::create(out).with_context(|| format!("No se pudo crear {}", out.display()))?;
        serde_json::to_writer_pretty(BufWriter::new(file), &plan)?;
        println!("\nPlan guardado en {}", out.display());
    }
    println!("\nNo se renombró nada: esto es solo una vista previa.");
    Ok(())
}

fn run_scan(args: ScanArgs) -> Result<()> {
    let root = std::path::absolute(&args.path)
        .with_context(|| format!("Ruta inválida: {}", args.path.display()))?;
    if !root.is_dir() {
        bail!("No es una carpeta accesible: {}", root.display());
    }
    let network = storage::is_network_path(&root);
    let ffmpeg = if args.similar { Ffmpeg::locate() } else { None };
    if args.similar && ffmpeg.is_none() {
        eprintln!(
            "⚠ FFmpeg no encontrado: solo se buscarán fotos similares (sin videos ni HEIC). \
             Instálalo con: winget install Gyan.FFmpeg"
        );
    }
    let threads = args
        .threads
        .unwrap_or_else(|| storage::default_io_threads(&root));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let mut cache = if args.no_cache {
        None
    } else {
        let path = args
            .cache
            .or_else(HashCache::default_path)
            .context("No se encontró la carpeta de datos local para la caché")?;
        let cache = HashCache::open(&path)
            .with_context(|| format!("No se pudo abrir la caché {}", path.display()))?;
        Some(cache)
    };
    let opts = args.kinds.options();

    eprintln!(
        "Analizando {} ({}, {threads} hilos)",
        root.display(),
        if network { "red" } else { "local" }
    );
    let started = Instant::now();

    let spinner = ProgressBar::new_spinner().with_style(
        ProgressStyle::with_template("{spinner} Listando archivos… {human_pos}").unwrap(),
    );
    spinner.enable_steady_tick(Duration::from_millis(100));
    let no_cancel = AtomicBool::new(false);
    let mut scanned = scan(&root, &opts, &no_cancel, |_| spinner.inc(1))?;
    spinner.finish_and_clear();

    let images = scanned
        .files
        .iter()
        .filter(|f| f.kind == MediaKind::Image)
        .count();
    let videos = scanned.files.len() - images;
    let bytes_scanned: u64 = scanned.files.iter().map(|f| f.size).sum();
    eprintln!(
        "✓ {} archivos ({} fotos, {} videos) · {}",
        HumanCount(scanned.files.len() as u64),
        HumanCount(images as u64),
        HumanCount(videos as u64),
        HumanBytes(bytes_scanned)
    );

    let bar = RwLock::new(ProgressBar::hidden());
    let progress = |event: ProgressEvent| match event {
        ProgressEvent::StageStarted { stage, files } => {
            let mut bar = bar.write().unwrap();
            bar.finish_and_clear();
            *bar = stage_bar(stage, files as u64);
        }
        ProgressEvent::FileDone { .. } => bar.read().unwrap().inc(1),
    };
    let result = find_exact(&scanned.files, cache.as_mut(), &pool, &no_cancel, &progress)?;
    let mut errors = scanned.errors;
    errors.extend(result.errors);
    let mut groups = result.groups;

    if let Some(ff) = &ffmpeg {
        let video_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(storage::default_video_threads(&root))
            .build()?;
        let analysis = analyze_videos(
            &mut scanned.files,
            ff,
            cache.as_mut(),
            &video_pool,
            &no_cancel,
            &progress,
        )?;
        errors.extend(analysis.errors);
        groups = merge_similar_videos(&scanned.files, &analysis.fingerprints, groups);
    }
    if args.similar {
        let analysis = analyze_images(
            &mut scanned.files,
            ffmpeg.as_ref(),
            cache.as_mut(),
            &pool,
            &no_cancel,
            &progress,
        )?;
        errors.extend(analysis.errors);
        groups = merge_similar_images(&scanned.files, &analysis.hashes, groups);
    }
    bar.read().unwrap().finish_and_clear();
    let elapsed = started.elapsed();

    let similar_groups = groups
        .iter()
        .filter(|g| g.match_kind == MatchKind::Similar)
        .count();
    let summary = Summary {
        files_scanned: scanned.files.len(),
        images,
        videos,
        bytes_scanned,
        duplicate_groups: groups.len(),
        exact_groups: groups.len() - similar_groups,
        similar_groups,
        redundant_files: groups.iter().map(|g| g.files.len() - 1).sum(),
        reclaimable_bytes: groups.iter().map(|g| g.reclaimable_bytes).sum(),
        errors: errors.len(),
        pipeline: result.stats,
    };

    print_summary(&summary, &groups, &errors, elapsed);

    if let Some(out) = &args.out {
        let report = Report {
            format_version: REPORT_FORMAT_VERSION,
            dupper_version: env!("CARGO_PKG_VERSION"),
            root: &root,
            generated_at_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
            elapsed_ms: elapsed.as_millis() as u64,
            summary,
            groups: &groups,
            errors: &errors,
        };
        let file =
            File::create(out).with_context(|| format!("No se pudo crear {}", out.display()))?;
        serde_json::to_writer_pretty(BufWriter::new(file), &report)?;
        println!("\nReporte guardado en {}", out.display());
    } else if !groups.is_empty() {
        println!("\nUsa --out reporte.json para guardar la lista completa.");
    }
    Ok(())
}

fn stage_bar(stage: Stage, files: u64) -> ProgressBar {
    let label = match stage {
        Stage::PartialHash => "Hash parcial",
        Stage::FullHash => "Hash completo",
        Stage::VideoFingerprint => "Huella de video",
        Stage::ImageFingerprint => "Huella de foto",
        Stage::Metadata => "Metadatos",
        Stage::Faces => "Caras",
        Stage::VideoFaces => "Caras en videos",
        Stage::Search => "Índice de búsqueda",
    };
    ProgressBar::new(files).with_message(label).with_style(
        ProgressStyle::with_template(
            "{msg:>13} [{bar:30.cyan/blue}] {human_pos}/{human_len} · {per_sec} · ETA {eta}",
        )
        .unwrap()
        .progress_chars("=> "),
    )
}

fn print_summary(s: &Summary, groups: &[DupGroup], errors: &[ScanError], elapsed: Duration) {
    println!(
        "✓ Duplicados: {} grupos exactos · {} grupos similares · {} copias sobrantes · {} recuperables",
        HumanCount(s.exact_groups as u64),
        HumanCount(s.similar_groups as u64),
        HumanCount(s.redundant_files as u64),
        HumanBytes(s.reclaimable_bytes)
    );
    println!(
        "  Leídos {} · {} hashes desde caché · {}",
        HumanBytes(s.pipeline.bytes_read),
        HumanCount(s.pipeline.cache_hits as u64),
        HumanDuration(elapsed)
    );

    if !groups.is_empty() {
        println!("\nMayores grupos:");
        for g in groups.iter().take(TOP_GROUPS_SHOWN) {
            let kind = match g.kind {
                MediaKind::Image => "foto",
                MediaKind::Video => "video",
            };
            let what = match g.match_kind {
                MatchKind::Exact => "copias idénticas",
                MatchKind::Similar => "versiones similares",
            };
            println!(
                "  {:>10} recuperables · {} {what} ({kind})",
                HumanBytes(g.reclaimable_bytes).to_string(),
                g.files.len(),
            );
            for f in &g.files {
                let detail = match (&f.video, &f.image) {
                    (Some(v), _) => format!(
                        "  [{}x{} · {} kb/s · {}]",
                        v.width,
                        v.height,
                        v.bitrate / 1000,
                        HumanBytes(f.size)
                    ),
                    (None, Some(m)) => {
                        format!("  [{}x{} · {}]", m.width, m.height, HumanBytes(f.size))
                    }
                    (None, None) => String::new(),
                };
                println!("      {}{detail}", f.path.display());
            }
        }
        if groups.len() > TOP_GROUPS_SHOWN {
            println!("  … y {} grupos más", groups.len() - TOP_GROUPS_SHOWN);
        }
    }

    if !errors.is_empty() {
        println!(
            "\n⚠ {} archivos o carpetas no se pudieron leer:",
            errors.len()
        );
        for e in errors.iter().take(5) {
            let path = e
                .path
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            println!("  {path}: {}", e.message);
        }
    }
}
