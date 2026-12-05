//! A paired server as saved on a device: where it is, this device's token and the
//! certificate to trust.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Remote, RemoteError};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedServer {
    /// Addresses to try in order, e.g. the LAN one and the Tailscale one.
    pub urls: Vec<String>,
    pub token: String,
    pub cert_pem: String,
    pub fingerprint: String,
    /// The desktop uses the server's library (rather than its own).
    #[serde(default = "yes")]
    pub active: bool,
}

fn yes() -> bool {
    true
}

impl SavedServer {
    /// `%LOCALAPPDATA%\Dupper\nas.json` on the desktop.
    pub fn default_path() -> Option<PathBuf> {
        dupper_core::HashCache::default_path().and_then(|p| p.parent().map(|d| d.join("nas.json")))
    }

    pub fn load(path: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }

    /// A client for the first address that answers.
    pub fn connect(&self) -> Result<Remote, RemoteError> {
        let mut last = RemoteError::Unreachable("sin direcciones".into());
        for url in &self.urls {
            let remote = Remote::new(url, &self.token, &self.cert_pem)?;
            match remote.status() {
                Ok(_) => return Ok(remote),
                Err(e @ RemoteError::Server { .. }) => return Err(e),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}
