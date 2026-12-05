//! Paired devices. Each has a random token; only its SHA-256 is stored. Pairing
//! needs the server's code (shown in its log) or a one-time code that a paired
//! device asked for (for the phone's QR).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use dupper_remote::api::Device;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One-time codes last this long.
const CODE_SECONDS: i64 = 10 * 60;
/// Codes avoid look-alike characters (0/O, 1/I/L).
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

#[derive(Serialize, Deserialize, Clone)]
struct Stored {
    id: String,
    name: String,
    token_sha256: String,
    paired_at: i64,
    #[serde(default)]
    last_seen: i64,
}

pub struct Devices {
    file: PathBuf,
    code: String,
    devices: Vec<Stored>,
    one_time: Vec<(String, i64)>,
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn random(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("system randomness");
    buf
}

fn code(len: usize) -> String {
    random(len).iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

impl Devices {
    pub fn load(data: &Path) -> std::io::Result<Self> {
        let code_file = data.join("pairing-code.txt");
        let code = match std::fs::read_to_string(&code_file) {
            Ok(c) if !c.trim().is_empty() => c.trim().to_string(),
            _ => {
                let c = code(8);
                std::fs::write(&code_file, &c)?;
                c
            }
        };
        let file = data.join("devices.json");
        let devices = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Ok(Self {
            file,
            code,
            devices,
            one_time: Vec::new(),
        })
    }

    fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(&self.devices) {
            let tmp = self.file.with_extension("tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &self.file);
            }
        }
    }

    pub fn pairing_code(&self) -> &str {
        &self.code
    }

    /// A new one-time code and when it expires.
    pub fn one_time_code(&mut self) -> (String, i64) {
        let now = now();
        self.one_time.retain(|(_, exp)| *exp > now);
        let c = code(8);
        let expires = now + CODE_SECONDS;
        self.one_time.push((c.clone(), expires));
        (c, expires)
    }

    /// Pairs a device if `given` is the server's code or a live one-time code
    /// (used up); returns its token.
    pub fn pair(&mut self, given: &str, name: &str) -> Option<String> {
        let given = given.trim().to_uppercase();
        let now = now();
        self.one_time.retain(|(_, exp)| *exp > now);
        let valid = if given == self.code {
            true
        } else if let Some(pos) = self.one_time.iter().position(|(c, _)| *c == given) {
            self.one_time.remove(pos);
            true
        } else {
            false
        };
        if !valid {
            return None;
        }
        let token = hex(&random(32));
        self.devices.push(Stored {
            id: hex(&random(6)),
            name: name.chars().take(60).collect(),
            token_sha256: hash(&token),
            paired_at: now,
            last_seen: now,
        });
        self.save();
        Some(token)
    }

    /// Whether `token` belongs to a paired device (and notes that it was seen).
    pub fn check(&mut self, token: &str) -> bool {
        let h = hash(token);
        let now = now();
        let Some(d) = self.devices.iter_mut().find(|d| d.token_sha256 == h) else {
            return false;
        };
        // Saved at most every few minutes: this runs on every request.
        if now - d.last_seen > 300 {
            d.last_seen = now;
            self.save();
        } else {
            d.last_seen = now;
        }
        true
    }

    pub fn list(&self) -> Vec<Device> {
        self.devices
            .iter()
            .map(|d| Device {
                id: d.id.clone(),
                name: d.name.clone(),
                paired_at: d.paired_at,
                last_seen: d.last_seen,
            })
            .collect()
    }

    pub fn revoke(&mut self, id: &str) -> bool {
        let before = self.devices.len();
        self.devices.retain(|d| d.id != id);
        let removed = self.devices.len() != before;
        if removed {
            self.save();
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_with_codes_and_revoking() {
        let dir = std::env::temp_dir().join(format!("dupper-auth-{}", hex(&random(4))));
        std::fs::create_dir_all(&dir).unwrap();
        let mut d = Devices::load(&dir).unwrap();
        assert!(d.pair("WRONG", "x").is_none());
        let pc = d.pair(&d.pairing_code().to_lowercase(), "PC").unwrap();
        assert!(d.check(&pc));
        let (once, _) = d.one_time_code();
        let phone = d.pair(&once, "Teléfono").unwrap();
        assert!(d.pair(&once, "otro").is_none(), "used up");
        assert!(d.check(&phone));

        // Survives a restart; revoking the phone keeps the PC.
        let mut d = Devices::load(&dir).unwrap();
        let id = d.list().iter().find(|x| x.name == "Teléfono").unwrap().id.clone();
        assert!(d.revoke(&id));
        assert!(!d.check(&phone));
        assert!(d.check(&pc));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
