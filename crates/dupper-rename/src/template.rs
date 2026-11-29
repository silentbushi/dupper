//! Name templates such as `{fecha:%Y-%m-%d_%H%M%S}_{camara}_{secuencia:03}`.
//!
//! Tokens: `{fecha}` / `{fecha:<strftime>}`, `{camara}` (or `{cámara}`),
//! `{secuencia}` / `{secuencia:03}` and `{original}` (the current name). The
//! extension is never part of the template; it is kept from the file.

use std::fmt::Write;

use chrono::NaiveDateTime;
use chrono::format::{Item, StrftimeItems};

const DEFAULT_DATE: &str = "%Y-%m-%d_%H%M%S";
/// Names longer than this get cut: Windows paths stop at 260 characters by default.
const MAX_NAME_CHARS: usize = 120;
const SEPARATORS: &[char] = &['_', '-', '.', ' '];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(String),
    Date(String),
    Camera,
    Sequence(usize),
    Original,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Part>,
}

/// What a template is filled with for one file.
pub struct Fields<'a> {
    pub when: NaiveDateTime,
    pub camera: Option<&'a str>,
    pub sequence: usize,
    pub original: &'a str,
}

impl Template {
    pub fn parse(s: &str) -> Result<Self, String> {
        let mut parts = Vec::new();
        let mut rest = s;
        while let Some(open) = rest.find(['{', '}']) {
            if rest[open..].starts_with('}') {
                return Err("hay una “}” sin su “{”".into());
            }
            if open > 0 {
                parts.push(Part::Text(rest[..open].to_string()));
            }
            let after = &rest[open + 1..];
            let close = after
                .find('}')
                .ok_or_else(|| "falta cerrar una “{”".to_string())?;
            parts.push(token(&after[..close])?);
            rest = &after[close + 1..];
        }
        if !rest.is_empty() {
            parts.push(Part::Text(rest.to_string()));
        }
        Ok(Self { parts })
    }

    pub fn uses_sequence(&self) -> bool {
        self.parts.iter().any(|p| matches!(p, Part::Sequence(_)))
    }

    /// The file name without extension, cleaned up for Windows. Separators left
    /// dangling by empty fields (no camera) are dropped. `None` if nothing remains.
    pub fn render(&self, f: &Fields) -> Option<String> {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Text(t) => out.push_str(t),
                Part::Date(fmt) => {
                    let _ = write!(out, "{}", f.when.format(fmt));
                }
                Part::Camera => {
                    if let Some(c) = f.camera {
                        out.push_str(&c.split_whitespace().collect::<Vec<_>>().join("-"));
                    }
                }
                Part::Sequence(width) => out.push_str(&format!("{:0width$}", f.sequence)),
                Part::Original => out.push_str(f.original),
            }
        }
        clean(&out)
    }
}

fn token(body: &str) -> Result<Part, String> {
    let (name, arg) = match body.split_once(':') {
        Some((n, a)) => (n.trim(), Some(a)),
        None => (body.trim(), None),
    };
    match (name.to_lowercase().as_str(), arg) {
        ("fecha", None) => Ok(Part::Date(DEFAULT_DATE.into())),
        ("fecha", Some(fmt)) => {
            // Some specifiers parse but can't format a zone-less date (%Z): try one.
            let valid = !fmt.is_empty()
                && StrftimeItems::new(fmt).all(|i| !matches!(i, Item::Error))
                && write!(String::new(), "{}", NaiveDateTime::default().format(fmt)).is_ok();
            if valid {
                Ok(Part::Date(fmt.into()))
            } else {
                Err(format!("formato de fecha inválido: “{fmt}”"))
            }
        }
        ("camara" | "cámara", None) => Ok(Part::Camera),
        ("secuencia", None) => Ok(Part::Sequence(1)),
        ("secuencia", Some(w)) => w
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|w| (1..=9).contains(w))
            .map(Part::Sequence)
            .ok_or_else(|| format!("ancho de secuencia inválido: “{w}” (usa 1–9, p. ej. 03)")),
        ("original", None) => Ok(Part::Original),
        _ => Err(format!("dato desconocido: “{{{body}}}”")),
    }
}

/// Makes `name` a valid, tidy Windows file name (without extension).
pub fn clean(name: &str) -> Option<String> {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        let c = if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
            '-'
        } else {
            c
        };
        // Collapse runs of separators, which empty fields leave behind.
        if SEPARATORS.contains(&c) && out.ends_with(SEPARATORS) {
            continue;
        }
        out.push(c);
    }
    let mut out: String = out
        .trim_matches(SEPARATORS)
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    out = out.trim_end_matches(SEPARATORS).to_string();
    if out.is_empty() {
        return None;
    }
    let reserved = matches!(out.to_uppercase().as_str(), "CON" | "PRN" | "AUX" | "NUL") || {
        let up = out.to_uppercase();
        (up.starts_with("COM") || up.starts_with("LPT"))
            && up.len() == 4
            && up.as_bytes()[3].is_ascii_digit()
    };
    if reserved {
        out.push('_');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields<'a>(camera: Option<&'a str>, original: &'a str) -> Fields<'a> {
        Fields {
            when: NaiveDateTime::parse_from_str("2023-07-14 18:22:05", "%Y-%m-%d %H:%M:%S")
                .unwrap(),
            camera,
            sequence: 7,
            original,
        }
    }

    #[test]
    fn renders_every_token() {
        let t =
            Template::parse("{fecha:%Y-%m-%d_%H%M%S}_{camara}_{secuencia:03}_{original}").unwrap();
        assert!(t.uses_sequence());
        assert_eq!(
            t.render(&fields(Some("Apple iPhone 14 Pro"), "IMG_4821"))
                .as_deref(),
            Some("2023-07-14_182205_Apple-iPhone-14-Pro_007_IMG_4821")
        );
        assert_eq!(
            Template::parse("{fecha}")
                .unwrap()
                .render(&fields(None, "x"))
                .as_deref(),
            Some("2023-07-14_182205")
        );
        assert_eq!(
            Template::parse("Viaje {fecha:%Y} – {cámara}")
                .unwrap()
                .render(&fields(Some("Pixel 7"), "x"))
                .as_deref(),
            Some("Viaje 2023 – Pixel-7")
        );
    }

    #[test]
    fn empty_fields_leave_no_dangling_separators() {
        let t = Template::parse("{fecha:%Y%m%d}_{camara}_{secuencia:2}").unwrap();
        assert_eq!(t.render(&fields(None, "x")).as_deref(), Some("20230714_07"));
        let t = Template::parse("{camara}").unwrap();
        assert_eq!(t.render(&fields(None, "x")), None);
    }

    #[test]
    fn rejects_bad_templates() {
        for bad in [
            "{fecha",
            "fecha}",
            "{lugar}",
            "{secuencia:0}",
            "{secuencia:x}",
            "{fecha:%Q}",
            "{fecha:%Z}",
            "{fecha:}",
        ] {
            assert!(Template::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn cleans_names_for_windows() {
        assert_eq!(clean("a:b/c*d?").as_deref(), Some("a-b-c-d"));
        assert_eq!(clean("  _name_. ").as_deref(), Some("name"));
        assert_eq!(clean("con").as_deref(), Some("con_"));
        assert_eq!(clean("COM1").as_deref(), Some("COM1_"));
        assert_eq!(clean("___"), None);
        assert_eq!(
            clean(&"x".repeat(300)).unwrap().chars().count(),
            MAX_NAME_CHARS
        );
    }
}
