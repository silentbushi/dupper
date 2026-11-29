//! When a photo or video was taken, from the best source available: its metadata,
//! a date in its file name, or its modification time.

use std::sync::LazyLock;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use dupper_core::{CaptureMeta, FileEntry, MediaKind};
use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DateSource {
    /// EXIF `DateTimeOriginal` of a photo.
    Exif,
    /// QuickTime/MP4 creation date of a video.
    QuickTime,
    /// A date in the file name (`IMG_20230514_193201`, `WhatsApp Image 2022-03-04…`).
    Name,
    /// The file's modification time: the last resort.
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dated {
    pub when: NaiveDateTime,
    pub source: DateSource,
}

/// The capture date of `file`, trying metadata → file name → modification time.
pub fn capture_date(file: &FileEntry, capture: Option<&CaptureMeta>) -> Dated {
    let meta = capture
        .and_then(|c| c.taken_at.as_deref())
        .and_then(|d| NaiveDateTime::parse_from_str(d, "%Y-%m-%d %H:%M:%S").ok());
    if let Some(when) = meta {
        let source = match file.kind {
            MediaKind::Image => DateSource::Exif,
            MediaKind::Video => DateSource::QuickTime,
        };
        return Dated { when, source };
    }
    let modified = local_from_unix_nanos(file.mtime);
    let stem = file
        .path
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    if let Some((date, time)) = date_from_name(&stem) {
        // A name with only a day (WhatsApp's VID-20230514-WA0001) borrows the time
        // from the modification date when both agree on the day.
        let time = time.unwrap_or_else(|| {
            if modified.date() == date {
                modified.time()
            } else {
                NaiveTime::MIN
            }
        });
        return Dated {
            when: date.and_time(time),
            source: DateSource::Name,
        };
    }
    Dated {
        when: modified,
        source: DateSource::Modified,
    }
}

fn local_from_unix_nanos(nanos: i64) -> NaiveDateTime {
    let utc = DateTime::<Utc>::from_timestamp_nanos(nanos);
    utc.with_timezone(&Local).naive_local()
}

static DATE_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        (?:^|[^0-9])
        (?P<y>(?:19|20)[0-9]{2}) [-_.]? (?P<mo>0[1-9]|1[0-2]) [-_.]? (?P<d>0[1-9]|[12][0-9]|3[01])
        (?:
            (?:[\ _\-T.]|\ at\ )?
            (?P<h>[01][0-9]|2[0-3]) [-_.:h]? (?P<mi>[0-5][0-9]) [-_.:m]? (?P<s>[0-5][0-9])
        )?",
    )
    .unwrap()
});

static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+").unwrap());

/// A date (and time, if present) written in a file name: camera and phone patterns
/// like `IMG_20230514_193201`, `PXL_20230514_193201123`, `Screenshot_2021-03-02-16-03-11`,
/// `WhatsApp Image 2022-03-04 at 10.15.22`, or a Unix timestamp in milliseconds
/// (`VIDEO_1619501366747`).
pub fn date_from_name(stem: &str) -> Option<(NaiveDate, Option<NaiveTime>)> {
    let now = Local::now().naive_local();
    for caps in DATE_TIME.captures_iter(stem) {
        let num = |k: &str| caps.name(k).and_then(|m| m.as_str().parse::<u32>().ok());
        let (Some(y), Some(mo), Some(d)) = (num("y"), num("mo"), num("d")) else {
            continue;
        };
        let end = caps.get(0).map_or(0, |m| m.end());
        let time = match (num("h"), num("mi"), num("s")) {
            (Some(h), Some(mi), Some(s)) => NaiveTime::from_hms_opt(h, mi, s),
            _ => {
                // A bare date must not be the start of a longer number (an ID).
                if stem[end..].starts_with(|c: char| c.is_ascii_digit()) {
                    continue;
                }
                None
            }
        };
        let Some(date) = NaiveDate::from_ymd_opt(y as i32, mo, d) else {
            continue;
        };
        if date.and_time(time.unwrap_or(NaiveTime::MIN)) <= now {
            return Some((date, time));
        }
    }
    // Unix timestamps in milliseconds, as whole runs of exactly 13 digits. Second
    // timestamps (10 digits) aren't accepted: every 10-digit download ID starting
    // with 1 would read as a date between 2001 and 2033.
    let earliest = Utc
        .with_ymd_and_hms(2005, 1, 1, 0, 0, 0)
        .unwrap()
        .timestamp();
    let latest = Utc::now().timestamp();
    for m in DIGITS.find_iter(stem) {
        let secs = (m.as_str().len() == 13)
            .then(|| m.as_str().parse::<i64>().ok().map(|ms| ms / 1000))
            .flatten();
        if let Some(secs) = secs.filter(|s| (earliest..=latest).contains(s))
            && let Some(utc) = DateTime::<Utc>::from_timestamp(secs, 0)
        {
            let local = utc.with_timezone(&Local).naive_local();
            return Some((local.date(), Some(local.time())));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn ymd_hms(s: &str) -> (NaiveDate, Option<NaiveTime>) {
        let d = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();
        (d.date(), Some(d.time()))
    }

    #[test]
    fn reads_common_phone_and_camera_names() {
        for (name, expected) in [
            ("IMG_20230514_193201", "2023-05-14 19:32:01"),
            ("VID_20230514_193201", "2023-05-14 19:32:01"),
            ("PXL_20230514_193201123", "2023-05-14 19:32:01"),
            ("Screenshot_2021-03-02-16-03-11", "2021-03-02 16:03:11"),
            (
                "WhatsApp Image 2022-03-04 at 10.15.22",
                "2022-03-04 10:15:22",
            ),
            ("2023-05-14 19.32.01", "2023-05-14 19:32:01"),
            ("signal-2023-05-14-193201", "2023-05-14 19:32:01"),
            ("20230514193201", "2023-05-14 19:32:01"),
        ] {
            assert_eq!(date_from_name(name), Some(ymd_hms(expected)), "{name}");
        }
    }

    #[test]
    fn reads_dates_without_time() {
        let (d, t) = date_from_name("VID-20230514-WA0001").unwrap();
        assert_eq!(d, NaiveDate::from_ymd_opt(2023, 5, 14).unwrap());
        assert_eq!(t, None);
    }

    #[test]
    fn reads_unix_timestamps() {
        let (d, _) = date_from_name("VIDEO_1619501366747").unwrap();
        let expected = DateTime::<Utc>::from_timestamp(1_619_501_366, 0)
            .unwrap()
            .with_timezone(&Local)
            .date_naive();
        assert_eq!(d, expected);
    }

    #[test]
    fn ignores_ids_hashes_and_impossible_dates() {
        for name in [
            "shakira",
            "de85c942415340188abff5e7de485777",
            "fenKHnHcRESGtGYy",
            "ComfyUI_00042_",
            "IMG_4821",
            "2023021512345", // 13 digits, but 2023-02-15 then digits; also not a sane ts
            "20231345",      // month 13
            "20230230",      // 30 February
            "29990101",      // future
            "123456789012",  // 12 digits: no pattern
            "1105492443",    // a 10-digit download ID, not Unix seconds
        ] {
            assert_eq!(date_from_name(name), None, "{name}");
        }
    }

    fn file(name: &str, kind: MediaKind, mtime: i64) -> FileEntry {
        FileEntry {
            path: PathBuf::from(name),
            size: 1,
            mtime,
            kind,
            video: None,
            image: None,
        }
    }

    #[test]
    fn prefers_metadata_then_name_then_mtime() {
        let exif = CaptureMeta {
            taken_at: Some("2020-01-02 03:04:05".into()),
            camera: None,
        };
        let f = file("IMG_20230514_193201.jpg", MediaKind::Image, 0);
        assert_eq!(capture_date(&f, Some(&exif)).source, DateSource::Exif);
        let v = file("VID_20230514_193201.mp4", MediaKind::Video, 0);
        assert_eq!(capture_date(&v, Some(&exif)).source, DateSource::QuickTime);

        let named = capture_date(&f, Some(&CaptureMeta::default()));
        assert_eq!(named.source, DateSource::Name);
        assert_eq!(named.when.to_string(), "2023-05-14 19:32:01");

        let mtime = 1_700_000_000_000_000_000;
        let plain = capture_date(&file("ComfyUI_00042_.png", MediaKind::Image, mtime), None);
        assert_eq!(plain.source, DateSource::Modified);
        assert_eq!(plain.when, local_from_unix_nanos(mtime));
    }
}
