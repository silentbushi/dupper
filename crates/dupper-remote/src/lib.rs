//! Talking to `dupper-server`, the library server on the NAS.
//!
//! The server keeps the library (faces and names, the search index, quarantine
//! history); the desktop app analyses with the GPU and uploads results, and both
//! the desktop and the phone browse and edit through this API.
//!
//! Every call is an HTTPS request with a device token. The server's certificate is
//! self-signed: clients fetch it once when pairing and from then on trust only it.

pub mod api;
mod client;
mod saved;

pub use client::{Remote, RemoteError, RemoteFaces, RemoteSearch, fingerprint, hello};
pub use saved::SavedServer;
