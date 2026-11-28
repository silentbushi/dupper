//! HEIF-family decoding through real FFmpeg (AVIF shares HEIC's container; FFmpeg
//! can write AVIF but not HEIC). Skipped when FFmpeg isn't installed.

use std::process::Command;

use dupper_media::Ffmpeg;
use dupper_media::image::{decode, fingerprint};
use dupper_media::thumbs::thumbnail;

#[test]
fn decodes_avif_through_ffmpeg() {
    let Some(ff) = Ffmpeg::locate() else {
        eprintln!("FFmpeg not found; skipping");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("photo.png");
    let avif = dir.path().join("photo.avif");
    let make = |args: &[&str]| {
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "ffmpeg {args:?}");
    };
    make(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=1280x960",
        "-frames:v",
        "1",
        png.to_str().unwrap(),
    ]);
    make(&[
        "-i",
        png.to_str().unwrap(),
        "-frames:v",
        "1",
        "-still-picture",
        "1",
        avif.to_str().unwrap(),
    ]);

    let a = decode(&png, Some(&ff)).unwrap();
    let b = decode(&avif, Some(&ff)).unwrap();
    assert_eq!((b.meta.width, b.meta.height), (1280, 960));
    let d = (fingerprint(&a.image).unwrap() ^ fingerprint(&b.image).unwrap()).count_ones();
    assert!(d <= 4, "{d}");

    assert!(decode(&avif, None).is_err(), "AVIF needs FFmpeg");

    let thumbs = dir.path().join("thumbs");
    let t = thumbnail(&avif, Some(&ff), &thumbs).unwrap();
    assert!(t.is_file());
    assert_eq!(
        thumbnail(&avif, Some(&ff), &thumbs).unwrap(),
        t,
        "served from cache"
    );
}
