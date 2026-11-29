//! Plan → apply through the journal → plan again → undo, on real files.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use dupper_core::{CaptureMeta, FileEntry, Journal, ScanOptions, scan};
use dupper_rename::{DirIndex, RenameOptions, plan};

fn write(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, rel).unwrap();
}

fn listing(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = walk(root)
        .into_iter()
        .map(|p| {
            p.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    v.sort();
    v
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            out.extend(walk(&e.path()));
        } else {
            out.push(e.path());
        }
    }
    out
}

fn captures(files: &[FileEntry]) -> Vec<Option<CaptureMeta>> {
    files
        .iter()
        .map(|f| {
            let name = f.path.file_name().unwrap().to_string_lossy().to_lowercase();
            let taken_at = if name.starts_with("img_1") {
                Some("2023-07-14 18:22:05".to_string())
            } else if name.starts_with("dsc") {
                Some("2019-09-21 17:05:12".to_string())
            } else {
                None
            };
            Some(CaptureMeta {
                taken_at,
                camera: None,
            })
        })
        .collect()
}

#[test]
fn apply_rerun_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "phone/IMG_1.HEIC");
    write(root, "phone/IMG_1.MOV");
    write(root, "phone/IMG_1.HEIC.aae");
    write(root, "cam/DSC_1.JPG");
    write(root, "cam/DSC_1.xmp");
    write(root, "misc/ComfyUI_00001_.png"); // no date: left alone
    let before = listing(root);

    let opts = RenameOptions {
        name_template: "{fecha:%Y-%m-%d_%H%M%S}".into(),
        folder_template: "{fecha:%Y}/{fecha:%m}".into(),
        skip_undated: true,
        ..Default::default()
    };
    let no_cancel = AtomicBool::new(false);
    let scanned = scan(root, &ScanOptions::default(), &no_cancel, |_| {}).unwrap();
    let p = plan(
        root,
        &scanned.files,
        &captures(&scanned.files),
        &opts,
        &mut DirIndex::new(),
    )
    .unwrap();
    let moves = p.moves();
    assert_eq!(moves.len(), 5, "{moves:#?}");

    let mut journal = Journal::open_in_memory().unwrap();
    let out = journal.rename(root, &moves, &no_cancel, &|_| {}).unwrap();
    assert_eq!(out.done, 5, "{:?}", out.failed);
    assert_eq!(
        listing(root),
        [
            "2019/09/2019-09-21_170512.jpg",
            "2019/09/2019-09-21_170512.xmp",
            "2023/07/2023-07-14_182205.heic",
            "2023/07/2023-07-14_182205.heic.aae",
            "2023/07/2023-07-14_182205.mov",
            "misc/ComfyUI_00001_.png",
        ]
    );
    assert!(!root.join("phone").exists() && !root.join("cam").exists());

    // Running the same template on the result changes nothing.
    let rescanned = scan(root, &ScanOptions::default(), &no_cancel, |_| {}).unwrap();
    let mut caps = captures(&rescanned.files);
    for (f, c) in rescanned.files.iter().zip(&mut caps) {
        let name = f.path.file_name().unwrap().to_string_lossy().into_owned();
        if name.starts_with("2023") {
            *c = Some(CaptureMeta {
                taken_at: Some("2023-07-14 18:22:05".into()),
                camera: None,
            });
        } else if name.starts_with("2019") {
            *c = Some(CaptureMeta {
                taken_at: Some("2019-09-21 17:05:12".into()),
                camera: None,
            });
        }
    }
    let again = plan(root, &rescanned.files, &caps, &opts, &mut DirIndex::new()).unwrap();
    assert!(again.moves().is_empty(), "{:#?}", again.moves());

    let undo = journal.undo(out.operation_id.unwrap()).unwrap();
    assert_eq!(undo.done, 5, "{:?}", undo.failed);
    assert_eq!(listing(root), before);
    assert!(!root.join("2023").exists() && !root.join("2019").exists());
}
