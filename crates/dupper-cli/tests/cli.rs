use std::fs;
use std::process::Command;

#[test]
fn scan_writes_json_report() {
    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("fotos");
    fs::create_dir_all(photos.join("copia")).unwrap();
    fs::write(photos.join("IMG_1.HEIC"), b"same photo").unwrap();
    fs::write(photos.join("copia/IMG_1.HEIC"), b"same photo").unwrap();
    fs::write(photos.join("IMG_2.HEIC"), b"other").unwrap();
    let report = dir.path().join("report.json");

    let out = Command::new(env!("CARGO_BIN_EXE_dupper"))
        .arg("scan")
        .arg(&photos)
        .arg("--no-cache")
        .arg("--out")
        .arg(&report)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&report).unwrap()).unwrap();
    assert_eq!(json["format_version"], 2);
    assert_eq!(json["summary"]["files_scanned"], 3);
    assert_eq!(json["summary"]["duplicate_groups"], 1);
    assert_eq!(json["summary"]["reclaimable_bytes"], 10);
    assert_eq!(json["groups"][0]["files"].as_array().unwrap().len(), 2);
    assert_eq!(json["groups"][0]["kind"], "image");
    assert!(json["groups"][0]["files"][0]["path"].is_string());
}

#[test]
fn scan_rejects_missing_folder() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dupper"))
        .arg("scan")
        .arg(dir.path().join("no-existe"))
        .arg("--no-cache")
        .output()
        .unwrap();
    assert!(!out.status.success());
}
