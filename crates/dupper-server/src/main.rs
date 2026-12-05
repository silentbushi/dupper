//! `dupper-server`: the library on the NAS.
//!
//! Keeps faces and names, the search index and (later) quarantine history, and
//! serves them over HTTPS to the desktop app and the phone. Heavy analysis happens
//! on the desktop's GPU; this server only stores, ranks and serves files from its
//! own disk, so it runs on a modest NAS CPU and with the PC off.
//!
//! Configuration (environment):
//! - `DUPPER_DATA` (`/data`): databases, models, certificate, paired devices.
//! - `DUPPER_PORT` (`8790`).
//! - `DUPPER_HOSTS`: names and addresses clients use to reach the server (LAN IP,
//!   Tailscale IP or name), put in the certificate.
//! - `DUPPER_PATHS` (`Z:\=/media`): how the desktop's paths map to this disk,
//!   `prefix=dir` pairs separated by `;`.

mod auth;
mod dupes;
mod files;
mod ingest;
mod paths;
mod routes;
mod tls;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use dupper_core::Journal;
use dupper_faces::FaceStore;
use dupper_media::Ffmpeg;
use dupper_ml::TextEncoder;
use dupper_remote::api::{Hello, ScanSession, TextSearch, API_VERSION};
use dupper_search::SearchStore;

use crate::auth::Devices;
use crate::paths::PathMap;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub enum TextState {
    Loading,
    Ready(Box<TextEncoder>),
    Unavailable(String),
}

impl TextState {
    fn public(&self) -> TextSearch {
        match self {
            TextState::Loading => TextSearch::Loading,
            TextState::Ready(_) => TextSearch::Ready,
            TextState::Unavailable(_) => TextSearch::Unavailable,
        }
    }
}

pub struct Server {
    pub data: PathBuf,
    pub faces: Mutex<FaceStore>,
    pub search: Mutex<SearchStore>,
    pub text: Mutex<TextState>,
    pub devices: Mutex<Devices>,
    pub paths: PathMap,
    pub ffmpeg: Option<Ffmpeg>,
    pub thumbs: PathBuf,
    pub hello: Hello,
    /// What runs in the background, for the status.
    pub task: Mutex<Option<String>>,
    /// Quarantine history; paths as this disk sees them.
    pub journal: Mutex<Journal>,
    /// The desktop's last scan.
    pub session: Mutex<Option<ScanSession>>,
    pub regrouping: AtomicBool,
    pub regroup_again: AtomicBool,
}

pub type Shared = Arc<Server>;

fn env(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.to_string())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let data = PathBuf::from(env("DUPPER_DATA", "/data"));
    std::fs::create_dir_all(&data)?;
    let port: u16 = env("DUPPER_PORT", "8790").parse()?;
    let hosts: Vec<String> = env("DUPPER_HOSTS", "")
        .split(',')
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .collect();
    let paths = PathMap::parse(&env("DUPPER_PATHS", r"Z:\=/media"))?;

    let (cert_pem, key_pem) = tls::load_or_create(&data, &hosts)?;
    let fingerprint = dupper_remote::fingerprint(&cert_pem).ok_or("certificado inválido")?;
    let devices = Devices::load(&data)?;
    println!("Dupper server {VERSION} · puerto {port}");
    println!("  datos: {}", data.display());
    for (prefix, dir) in paths.pairs() {
        println!("  rutas: {prefix} → {}", dir.display());
    }
    println!("  huella del certificado: {fingerprint}");
    println!("  código para emparejar: {}", devices.pairing_code());

    let thumbs = data.join("thumbs");
    std::fs::create_dir_all(&thumbs)?;
    let server: Shared = Arc::new(Server {
        faces: Mutex::new(FaceStore::open(&data.join("faces.db"))?),
        search: Mutex::new(SearchStore::open(&data.join("search.db"))?),
        text: Mutex::new(TextState::Loading),
        devices: Mutex::new(devices),
        paths,
        ffmpeg: Ffmpeg::locate(),
        thumbs,
        hello: Hello {
            server: "dupper".into(),
            version: VERSION.into(),
            api: API_VERSION,
            cert_pem: cert_pem.clone(),
            fingerprint,
        },
        task: Mutex::new(None),
        journal: Mutex::new(Journal::open(&data.join("journal.db"))?),
        session: Mutex::new(dupes::load_session(&data)),
        regrouping: AtomicBool::new(false),
        regroup_again: AtomicBool::new(false),
        data,
    });

    if std::env::var_os("DUPPER_NO_TEXT").is_some() {
        *server.text.lock().unwrap() = TextState::Unavailable("desactivada".into());
    } else {
        load_text_encoder(Arc::clone(&server));
    }

    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| "no se pudo iniciar TLS")?;
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(async move {
        let config = axum_server::tls_rustls::RustlsConfig::from_pem(cert_pem.into_bytes(), key_pem.into_bytes()).await?;
        let addr = SocketAddr::from(([0, 0, 0, 0], port));
        println!("  escuchando en https://{addr}");
        axum_server::bind_rustls(addr, config)
            .serve(routes::router(server).into_make_service())
            .await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

/// Downloads (first time) and loads the text encoder in the background, so the
/// server answers right away and text search turns on when ready.
fn load_text_encoder(server: Shared) {
    std::thread::spawn(move || {
        let dir = server.data.join("models");
        let started = std::time::Instant::now();
        let result = dupper_ml::models::download_text(&dir, &std::sync::atomic::AtomicBool::new(false))
            .map_err(|e| e.to_string())
            .and_then(|m| TextEncoder::load_files(&m.text, &m.tokenizer))
            .and_then(|mut encoder| {
                // Fails here if this CPU can't run the model.
                let t = std::time::Instant::now();
                encoder.embed("una prueba")?;
                println!(
                    "  búsqueda por texto lista en {:.1} s (una búsqueda: {} ms)",
                    started.elapsed().as_secs_f32(),
                    t.elapsed().as_millis()
                );
                Ok(encoder)
            });
        *server.text.lock().unwrap() = match result {
            Ok(encoder) => TextState::Ready(Box::new(encoder)),
            Err(e) => {
                eprintln!("  búsqueda por texto no disponible: {e}");
                TextState::Unavailable(e)
            }
        };
    });
}
