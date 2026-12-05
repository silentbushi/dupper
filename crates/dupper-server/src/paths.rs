//! The desktop's paths (`Z:\zen\a.jpg`) mapped to this server's disk
//! (`/media/zen/a.jpg`).

use std::path::{Component, Path, PathBuf};

pub struct PathMap {
    /// `(prefix as the desktop writes it, normalised with `/`, local dir)`.
    pairs: Vec<(String, String, PathBuf)>,
}

fn normalise(s: &str) -> String {
    s.replace('\\', "/")
}

impl PathMap {
    /// `Z:\=/media;Y:\=/photos`.
    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut pairs = Vec::new();
        for part in spec.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let (prefix, dir) = part
                .split_once('=')
                .ok_or_else(|| format!("DUPPER_PATHS: falta «=» en «{part}»"))?;
            let mut norm = normalise(prefix.trim());
            if !norm.ends_with('/') {
                norm.push('/');
            }
            pairs.push((prefix.trim().to_string(), norm.to_lowercase(), PathBuf::from(dir.trim())));
        }
        if pairs.is_empty() {
            return Err("DUPPER_PATHS vacío".into());
        }
        Ok(Self { pairs })
    }

    pub fn pairs(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.pairs.iter().map(|(p, _, d)| (p.as_str(), d.as_path()))
    }

    /// Where a desktop path lives on this disk; `None` if it's outside every
    /// mapped folder or tries to climb out of it.
    pub fn to_local(&self, desktop: &str) -> Option<PathBuf> {
        let mut norm = normalise(desktop);
        // The mapped folder itself, written without its trailing separator.
        if !norm.ends_with('/') {
            norm.push('/');
        }
        let lower = norm.to_lowercase();
        let (_, prefix, dir) = self.pairs.iter().find(|(_, p, _)| lower.starts_with(p.as_str()))?;
        let rest = &norm[prefix.len()..];
        let mut out = dir.clone();
        for part in Path::new(rest).components() {
            match part {
                Component::Normal(p) => out.push(p),
                Component::CurDir => {}
                _ => return None,
            }
        }
        Some(out)
    }

    /// The desktop path of a file on this disk.
    pub fn to_desktop(&self, local: &Path) -> Option<String> {
        self.pairs.iter().find_map(|(prefix, _, dir)| {
            let rest = local.strip_prefix(dir).ok()?;
            let sep = if prefix.contains('\\') { "\\" } else { "/" };
            let parts: Vec<String> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let mut out = prefix.clone();
            if !out.ends_with(sep) {
                out.push_str(sep);
            }
            out.push_str(&parts.join(sep));
            Some(out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_desktop_paths_both_ways() {
        let map = PathMap::parse(r"Z:\=/media").unwrap();
        let local = map.to_local(r"Z:\zen\Fotos de año\a.jpg").unwrap();
        assert_eq!(local, PathBuf::from("/media/zen/Fotos de año/a.jpg"));
        assert_eq!(map.to_local(r"z:\zen\a.jpg").unwrap(), PathBuf::from("/media/zen/a.jpg"));
        assert_eq!(map.to_desktop(&local).unwrap(), r"Z:\zen\Fotos de año\a.jpg");
        let root = PathMap::parse(r"D:\fotos=/media").unwrap();
        assert_eq!(root.to_local(r"D:\fotos").unwrap(), PathBuf::from("/media"));
    }

    #[test]
    fn refuses_paths_outside_the_library() {
        let map = PathMap::parse(r"Z:\=/media").unwrap();
        assert!(map.to_local(r"Z:\zen\..\..\etc\passwd").is_none());
        assert!(map.to_local(r"C:\Windows\a.jpg").is_none());
        assert!(map.to_local("/data/faces.db").is_none());
    }
}
