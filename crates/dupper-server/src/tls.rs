//! The server's self-signed certificate, made once and kept in the data folder.
//! Clients pin it when pairing, so no certificate authority is involved.

use std::path::Path;

pub fn load_or_create(data: &Path, hosts: &[String]) -> Result<(String, String), Box<dyn std::error::Error>> {
    let (cert_path, key_path) = (data.join("cert.pem"), data.join("key.pem"));
    if let (Ok(cert), Ok(key)) = (std::fs::read_to_string(&cert_path), std::fs::read_to_string(&key_path)) {
        return Ok((cert, key));
    }
    let mut names: Vec<String> = vec!["localhost".into(), "127.0.0.1".into()];
    names.extend(hosts.iter().cloned());
    let generated = rcgen::generate_simple_self_signed(names)?;
    let (cert, key) = (generated.cert.pem(), generated.key_pair.serialize_pem());
    std::fs::write(&cert_path, &cert)?;
    std::fs::write(&key_path, &key)?;
    Ok((cert, key))
}
