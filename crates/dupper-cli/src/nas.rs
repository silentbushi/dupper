//! `dupper nas`: pairs this PC with the library server on the NAS, uploads the
//! local library to it and checks it from the command line.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use dupper_remote::api::Database;
use dupper_remote::{Remote, SavedServer};

#[derive(Args)]
pub struct NasArgs {
    #[command(subcommand)]
    command: NasCommand,
}

#[derive(Subcommand)]
enum NasCommand {
    /// Empareja este PC con el servidor (el código sale en su registro)
    Emparejar {
        /// Direcciones del servidor, la primera la principal: https://192.168.0.48:8790
        #[arg(required = true)]
        urls: Vec<String>,
        #[arg(long)]
        codigo: String,
    },
    /// Muestra el estado del servidor
    Estado,
    /// Sube la biblioteca de este PC (caras con sus nombres e índice de búsqueda)
    Subir,
    /// Busca por texto en el servidor y resume en qué carpetas caen los resultados
    Buscar {
        texto: Vec<String>,
        #[arg(long, default_value_t = 50)]
        top: usize,
    },
}

fn saved_path() -> Result<PathBuf> {
    SavedServer::default_path().context("sin carpeta de datos local")
}

fn connect() -> Result<Remote> {
    let saved = SavedServer::load(&saved_path()?).context("Este PC no está emparejado: usa «dupper nas emparejar»")?;
    Ok(saved.connect()?)
}

pub fn run(args: NasArgs) -> Result<()> {
    match args.command {
        NasCommand::Emparejar { urls, codigo } => {
            let device = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
            let (remote, pair, hello) = Remote::pair(&urls[0], &codigo, &format!("{device} (PC)"))?;
            let saved = SavedServer {
                urls: urls.iter().map(|u| u.trim_end_matches('/').to_string()).collect(),
                token: pair.token,
                cert_pem: hello.cert_pem,
                fingerprint: hello.fingerprint.clone(),
                active: true,
            };
            saved.save(&saved_path()?)?;
            let status = remote.status()?;
            println!("✓ Emparejado con Dupper server {} · huella {}", status.version, hello.fingerprint);
        }
        NasCommand::Estado => {
            let remote = connect()?;
            let t = Instant::now();
            let s = remote.status()?;
            println!("Servidor {} en {} ({} ms)", s.version, remote.base(), t.elapsed().as_millis());
            println!(
                "  caras: {} fotos, {} videos, {} caras ({} en videos), {} de personajes · {} personas y {} personajes con nombre",
                s.faces.photos, s.faces.videos, s.faces.faces, s.faces.video_faces, s.faces.anime_faces, s.faces.people, s.faces.characters
            );
            println!("  búsqueda: {} fotos, {} videos · texto: {:?}", s.search.photos, s.search.videos, s.text_search);
            if let Some(task) = s.task {
                println!("  ocupado: {task}");
            }
            for d in remote.devices()? {
                println!("  equipo: {} ({})", d.name, d.id);
            }
        }
        NasCommand::Subir => {
            let remote = connect()?;
            let dir = dupper_faces::FaceStore::default_path()
                .and_then(|p| p.parent().map(PathBuf::from))
                .context("sin carpeta de datos local")?;
            for (db, file) in [(Database::Faces, "faces.db"), (Database::Search, "search.db")] {
                let source = dir.join(file);
                if !source.exists() {
                    println!("  {file}: no hay nada que subir");
                    continue;
                }
                // A consistent single-file copy, even while the app has it open.
                let copy = std::env::temp_dir().join(format!("dupper-upload-{file}"));
                let _ = std::fs::remove_file(&copy);
                let conn = rusqlite_open(&source)?;
                conn.execute("VACUUM INTO ?1", [copy.to_string_lossy()])?;
                drop(conn);
                let size = std::fs::metadata(&copy)?.len();
                let t = Instant::now();
                remote.upload_database(db, &mut std::fs::File::open(&copy)?)?;
                let _ = std::fs::remove_file(&copy);
                println!(
                    "✓ {file} subido: {:.0} MB en {:.0} s",
                    size as f64 / 1e6,
                    t.elapsed().as_secs_f64()
                );
            }
        }
        NasCommand::Buscar { texto, top } => {
            if texto.is_empty() {
                bail!("Escribe qué buscar");
            }
            let remote = connect()?;
            let query = texto.join(" ");
            let t = Instant::now();
            let hits = remote.search_text(&query, dupper_search::Media::All, 0, top)?;
            let mut folders: BTreeMap<String, usize> = BTreeMap::new();
            for h in &hits {
                let parent = h.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                *folders.entry(parent).or_default() += 1;
            }
            let mut folders: Vec<_> = folders.into_iter().collect();
            folders.sort_by_key(|f| std::cmp::Reverse(f.1));
            println!("«{query}» · {} resultados en {} ms", hits.len(), t.elapsed().as_millis());
            for (folder, n) in folders.iter().take(6) {
                println!("  {n:>3}  {folder}");
            }
            if let Some(first) = hits.first() {
                let t = Instant::now();
                let similar = remote.search_similar(first.item, dupper_search::Media::All, 0, top)?;
                println!("  «más como el primero»: {} resultados en {} ms", similar.len(), t.elapsed().as_millis());
            }
        }
    }
    Ok(())
}

fn rusqlite_open(path: &std::path::Path) -> Result<rusqlite::Connection> {
    let conn = rusqlite::Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    Ok(conn)
}
