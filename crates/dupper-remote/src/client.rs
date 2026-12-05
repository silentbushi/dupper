use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use dupper_core::{FileEntry, OpOutcome, Operation};
use dupper_faces::{FacePage, FaceSink, FileFaces, GroupKey, MediaFilter, PersonGroup};
use dupper_search::{FileItems, Hit, Media, SearchSink};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::tls::{Certificate, PemItem, RootCerts, TlsConfig};

use crate::api::*;

#[derive(Debug)]
pub enum RemoteError {
    /// Couldn't reach the server (off, asleep, no network…).
    Unreachable(String),
    /// The server answered with an error.
    Server { status: u16, message: String },
    /// Something unexpected in the answer.
    Invalid(String),
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoteError::Unreachable(e) => write!(f, "No se puede conectar con el NAS: {e}"),
            RemoteError::Server { status: 401, .. } => write!(f, "El NAS ya no reconoce este equipo: vuelve a emparejarlo"),
            RemoteError::Server { message, .. } => write!(f, "{message}"),
            RemoteError::Invalid(e) => write!(f, "Respuesta inesperada del NAS: {e}"),
        }
    }
}

impl std::error::Error for RemoteError {}

type Result<T> = std::result::Result<T, RemoteError>;

/// SHA-256 of a PEM certificate's DER bytes, as lowercase hex.
pub fn fingerprint(cert_pem: &str) -> Option<String> {
    let der = cert_der(cert_pem)?;
    Some(Sha256::digest(der.der()).iter().map(|b| format!("{b:02x}")).collect())
}

fn cert_der(cert_pem: &str) -> Option<Certificate<'static>> {
    ureq::tls::parse_pem(cert_pem.as_bytes()).find_map(|item| match item {
        Ok(PemItem::Certificate(c)) => Some(c.to_owned()),
        _ => None,
    })
}

fn agent(tls: TlsConfig, timeout: Duration) -> Agent {
    Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn unreachable(e: ureq::Error) -> RemoteError {
    RemoteError::Unreachable(e.to_string())
}

/// Turns a response into its JSON value, or the server's error message.
fn answer<R: DeserializeOwned>(mut resp: ureq::http::Response<ureq::Body>) -> Result<R> {
    let status = resp.status().as_u16();
    if status >= 400 {
        let message = resp.body_mut().read_to_string().unwrap_or_default();
        return Err(RemoteError::Server { status, message });
    }
    resp.body_mut()
        .with_config()
        .limit(256 * 1024 * 1024)
        .read_json()
        .map_err(|e| RemoteError::Invalid(e.to_string()))
}

/// Who answers at `base` (e.g. `https://192.168.0.48:8790`), without checking its
/// certificate yet: the first step of pairing.
pub fn hello(base: &str) -> Result<Hello> {
    let insecure = agent(TlsConfig::builder().disable_verification(true).build(), Duration::from_secs(15));
    let resp = insecure.get(format!("{base}/api/hello")).call().map_err(unreachable)?;
    let hello: Hello = answer(resp)?;
    if fingerprint(&hello.cert_pem).as_deref() != Some(hello.fingerprint.as_str()) {
        return Err(RemoteError::Invalid("el certificado no coincide con su huella".into()));
    }
    Ok(hello)
}

/// A paired server, trusted by its certificate alone.
#[derive(Clone)]
pub struct Remote {
    base: String,
    token: String,
    agent: Agent,
    /// For uploads and big files.
    slow: Agent,
}

impl Remote {
    /// `cert_pem` is the certificate saved when pairing.
    pub fn new(base: &str, token: &str, cert_pem: &str) -> Result<Self> {
        let cert = cert_der(cert_pem).ok_or_else(|| RemoteError::Invalid("certificado guardado ilegible".into()))?;
        let tls = || TlsConfig::builder().root_certs(RootCerts::Specific(Arc::new(vec![cert.clone()]))).build();
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            agent: agent(tls(), Duration::from_secs(60)),
            slow: agent(tls(), Duration::from_secs(3600)),
        })
    }

    /// Pairs this device with `code` and returns the client and what to save
    /// (`Hello` carries the certificate to pin).
    pub fn pair(base: &str, code: &str, device: &str) -> Result<(Self, PairResponse, Hello)> {
        let base = base.trim_end_matches('/');
        let hello = hello(base)?;
        let unpaired = Self::new(base, "", &hello.cert_pem)?;
        let pair: PairResponse = unpaired.post(
            "/api/pair",
            &PairRequest {
                code: code.trim().to_string(),
                device: device.to_string(),
            },
        )?;
        let remote = Self::new(base, &pair.token, &hello.cert_pem)?;
        Ok((remote, pair, hello))
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn post<B: Serialize, R: DeserializeOwned>(&self, path: &str, body: &B) -> Result<R> {
        let resp = self
            .agent
            .post(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(body)
            .map_err(unreachable)?;
        answer(resp)
    }

    fn get<R: DeserializeOwned>(&self, path: &str) -> Result<R> {
        let resp = self
            .agent
            .get(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .map_err(unreachable)?;
        answer(resp)
    }

    /// Raw bytes of a GET (thumbnails), with an optional `Range` header; returns
    /// the status, the content type, the `Content-Range` and the body.
    pub fn get_bytes(&self, path_and_query: &str, range: Option<&str>) -> Result<(u16, String, Option<String>, Vec<u8>)> {
        let mut req = self
            .slow
            .get(format!("{}{path_and_query}", self.base))
            .header("Authorization", format!("Bearer {}", self.token));
        if let Some(r) = range {
            req = req.header("Range", r);
        }
        let mut resp = req.call().map_err(unreachable)?;
        let status = resp.status().as_u16();
        let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let content_type = header("content-type").unwrap_or_else(|| "application/octet-stream".into());
        let content_range = header("content-range");
        if status >= 400 {
            let message = resp.body_mut().read_to_string().unwrap_or_default();
            return Err(RemoteError::Server { status, message });
        }
        let body = resp
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| RemoteError::Unreachable(e.to_string()))?;
        Ok((status, content_type, content_range, body))
    }

    /// Streams a whole file (`/api/raw?…`) into `out`, without size limits;
    /// returns the bytes written.
    pub fn download(&self, path_and_query: &str, out: &mut dyn std::io::Write) -> Result<u64> {
        let mut resp = self
            .slow
            .get(format!("{}{path_and_query}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .map_err(unreachable)?;
        let status = resp.status().as_u16();
        if status >= 400 {
            let message = resp.body_mut().read_to_string().unwrap_or_default();
            return Err(RemoteError::Server { status, message });
        }
        let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
        std::io::copy(&mut reader, out).map_err(|e| RemoteError::Unreachable(e.to_string()))
    }

    pub fn status(&self) -> Result<Status> {
        self.get("/api/status")
    }

    pub fn people(&self, include_hidden: bool) -> Result<Vec<PersonGroup>> {
        self.post("/api/people", &PeopleQuery { include_hidden })
    }

    pub fn faces(&self, key: GroupKey, media: MediaFilter, skip: usize, limit: usize) -> Result<FacePage> {
        self.post("/api/people/faces", &FacesQuery { key, media, skip, limit })
    }

    pub fn face_thumb(&self, face: i64) -> Result<Vec<u8>> {
        Ok(self.get_bytes(&format!("/api/faces/{face}/thumb"), None)?.3)
    }

    pub fn name_group(&self, key: GroupKey, name: &str) -> Result<i64> {
        self.post("/api/people/name", &NameGroup { key, name: name.to_string() })
    }

    pub fn merge(&self, from: GroupKey, into: i64) -> Result<()> {
        self.post("/api/people/merge", &MergeGroup { from, into })
    }

    pub fn move_faces(&self, faces: &[i64], person: i64) -> Result<()> {
        self.post("/api/people/move", &MoveFaces { faces: faces.to_vec(), person })
    }

    pub fn remove_faces(&self, faces: &[i64]) -> Result<()> {
        self.post("/api/people/remove", &FaceIds { faces: faces.to_vec() })
    }

    pub fn set_hidden(&self, person: i64, hidden: bool) -> Result<()> {
        self.post("/api/people/hide", &HidePerson { person, hidden })
    }

    pub fn forget_person(&self, person: i64) -> Result<()> {
        self.post("/api/people/forget", &PersonId { person })
    }

    pub fn search_text(&self, query: &str, media: Media, skip: usize, limit: usize) -> Result<Vec<Hit>> {
        self.post(
            "/api/search/text",
            &TextQuery {
                query: query.to_string(),
                media,
                skip,
                limit,
            },
        )
    }

    pub fn search_similar(&self, item: i64, media: Media, skip: usize, limit: usize) -> Result<Vec<Hit>> {
        self.post("/api/search/similar", &SimilarQuery { item, media, skip, limit })
    }

    /// A one-time code to pair another device.
    pub fn pairing_code(&self) -> Result<PairingCode> {
        self.post("/api/pair/code", &())
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        self.get("/api/devices")
    }

    pub fn revoke(&self, device: &str) -> Result<()> {
        self.post("/api/devices/revoke", &serde_json::json!({ "id": device }))
    }

    /// Replaces one of the server's databases with a SQLite file (moving a library
    /// built on the desktop to the server).
    pub fn upload_database(&self, db: Database, file: &mut dyn Read) -> Result<()> {
        let resp = self
            .slow
            .post(format!("{}/api/import/{}", self.base, db.name()))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", "application/octet-stream")
            .send(ureq::SendBody::from_reader(file))
            .map_err(unreachable)?;
        answer(resp)
    }

    pub fn finish(&self, finish: &Finish) -> Result<()> {
        self.post("/api/ingest/finish", finish)
    }

    /// Stores the desktop's last scan on the server (for the phone).
    pub fn upload_session(&self, session: &ScanSession) -> Result<()> {
        let resp = self
            .slow
            .post(format!("{}/api/session", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(session)
            .map_err(unreachable)?;
        answer(resp)
    }

    pub fn session(&self) -> Result<Option<ScanSession>> {
        self.get("/api/session")
    }

    /// Moves files of the last scan to quarantine on the server (inside the NAS).
    pub fn quarantine(&self, paths: &[std::path::PathBuf]) -> Result<OpOutcome> {
        let resp = self
            .slow
            .post(format!("{}/api/quarantine", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(QuarantineRequest { paths: paths.to_vec() })
            .map_err(unreachable)?;
        answer(resp)
    }

    /// Follows files the desktop renamed, so their faces and vectors stay.
    pub fn rename_paths(&self, moved: &[(std::path::PathBuf, std::path::PathBuf)]) -> Result<()> {
        self.post("/api/rename-paths", &RenamedPaths { moved: moved.to_vec() })
    }

    pub fn operations(&self) -> Result<Vec<Operation>> {
        self.get("/api/operations")
    }

    pub fn undo(&self, id: i64) -> Result<OpOutcome> {
        self.post("/api/operations/undo", &OperationId { id })
    }

    pub fn purge(&self, id: i64) -> Result<OpOutcome> {
        self.post("/api/operations/purge", &OperationId { id })
    }
}

fn sink_error(e: RemoteError) -> dupper_core::Error {
    dupper_core::Error::Invalid(e.to_string())
}

/// Uploads per request: a photo's faces with thumbnails are a few tens of KB.
const UPLOAD_BATCH: usize = 32;

/// Face analyses go to the server.
pub struct RemoteFaces<'a>(pub &'a Remote);

impl FaceSink for RemoteFaces<'_> {
    fn stale(&mut self, files: &[FileEntry], version: i64) -> dupper_core::Result<Vec<bool>> {
        self.0
            .post("/api/ingest/faces/stale", &StaleQuery { version, files: files.to_vec() })
            .map_err(sink_error)
    }

    fn put(&mut self, version: i64, items: Vec<FileFaces>) -> dupper_core::Result<()> {
        let mut items = items;
        while !items.is_empty() {
            let rest = items.split_off(items.len().min(UPLOAD_BATCH));
            let batch = std::mem::replace(&mut items, rest);
            self.0
                .post::<_, ()>("/api/ingest/faces", &FacesUpload { version, items: batch })
                .map_err(sink_error)?;
        }
        Ok(())
    }
}

/// Search vectors go to the server.
pub struct RemoteSearch<'a>(pub &'a Remote);

impl SearchSink for RemoteSearch<'_> {
    fn stale(&mut self, files: &[FileEntry], version: i64) -> dupper_core::Result<Vec<bool>> {
        self.0
            .post("/api/ingest/search/stale", &StaleQuery { version, files: files.to_vec() })
            .map_err(sink_error)
    }

    fn put(&mut self, version: i64, items: Vec<FileItems>) -> dupper_core::Result<()> {
        let mut items = items;
        while !items.is_empty() {
            let rest = items.split_off(items.len().min(UPLOAD_BATCH * 4));
            let batch = std::mem::replace(&mut items, rest);
            self.0
                .post::<_, ()>("/api/ingest/search", &SearchUpload { version, items: batch })
                .map_err(sink_error)?;
        }
        Ok(())
    }
}
