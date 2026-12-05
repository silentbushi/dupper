//! Runs the real server on a temporary folder and drives it with the client the
//! desktop and the phone use: pairing, analyses arriving, naming, duplicates and
//! quarantine with undo.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use dupper_core::{FileEntry, MediaKind};
use dupper_dedup::{DupGroup, MatchKind};
use dupper_faces::{FaceKind, FaceSink, FileFaces, NewFace};
use dupper_remote::api::{Finish, ScanSession};
use dupper_remote::{Remote, RemoteFaces};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn start(data: &Path, library: &Path, port: u16) -> Server {
    let child = Command::new(env!("CARGO_BIN_EXE_dupper-server"))
        .env("DUPPER_DATA", data)
        .env("DUPPER_PORT", port.to_string())
        .env("DUPPER_HOSTS", "127.0.0.1")
        // The "desktop" paths are the local ones here.
        .env("DUPPER_PATHS", format!("{}={}", library.display(), library.display()))
        // No model download in tests: text search simply stays unavailable.
        .env("DUPPER_NO_TEXT", "1")
        .spawn()
        .expect("server starts");
    Server(child)
}

fn wait_for(base: &str) -> dupper_remote::api::Hello {
    let started = Instant::now();
    loop {
        match dupper_remote::hello(base) {
            Ok(h) => return h,
            Err(_) if started.elapsed() < Duration::from_secs(20) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => panic!("server didn't answer: {e}"),
        }
    }
}

fn entry(path: PathBuf) -> FileEntry {
    let meta = std::fs::metadata(&path).unwrap();
    FileEntry {
        size: meta.len(),
        mtime: meta
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64,
        kind: MediaKind::Image,
        video: None,
        image: None,
        path,
    }
}

fn unit(seed: f32) -> Vec<f32> {
    let v: Vec<f32> = (0..512).map(|i| (i as f32 * 0.37 + seed).sin()).collect();
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.into_iter().map(|x| x / n).collect()
}

#[test]
fn pairing_ingest_naming_and_quarantine() {
    let data = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    let lib = library.path();
    let port = 18_790 + (std::process::id() % 1000) as u16;
    let _server = start(data.path(), lib, port);
    let base = format!("https://127.0.0.1:{port}");
    wait_for(&base);

    // Pairing: a wrong code fails, the server's code works.
    assert!(Remote::pair(&base, "NOPE1234", "test").is_err());
    let code = std::fs::read_to_string(data.path().join("pairing-code.txt")).unwrap();
    let (remote, _, _) = Remote::pair(&base, &code, "test").unwrap();
    let phone_code = remote.pairing_code().unwrap();
    let (_phone, _, _) = Remote::pair(&base, &phone_code.code, "teléfono").unwrap();
    assert_eq!(remote.devices().unwrap().len(), 2);

    // Photos of one person (four with almost the same face) and a stranger.
    let photos: Vec<FileEntry> = (0..5)
        .map(|i| {
            let p = lib.join(format!("foto{i}.jpg"));
            std::fs::write(&p, format!("foto {i}")).unwrap();
            entry(p)
        })
        .collect();
    let mut sink = RemoteFaces(&remote);
    assert_eq!(sink.stale(&photos, 3).unwrap(), vec![true; 5]);
    let items: Vec<FileFaces> = photos
        .iter()
        .enumerate()
        .map(|(i, f)| FileFaces {
            file: f.clone(),
            dims: (640, 480),
            drawn: Some(0.0),
            faces: vec![NewFace {
                kind: FaceKind::Human,
                bbox: [0.1, 0.1, 0.3, 0.4],
                score: 0.9,
                landmarks: [[0.2, 0.2]; 5],
                pixels: 90.0,
                embedding: if i < 4 { unit(0.01 * i as f32) } else { unit(50.0) },
                thumb: vec![0xFF, 0xD8, 0xFF, i as u8],
                video_ms: None,
            }],
        })
        .collect();
    sink.put(3, items).unwrap();
    assert_eq!(sink.stale(&photos, 3).unwrap(), vec![false; 5]);

    // The fifth photo is gone: finishing forgets it and regroups.
    remote
        .finish(&Finish {
            root: lib.to_path_buf(),
            present: photos[..4].iter().map(|f| f.path.clone()).collect(),
            faces: true,
            search: false,
        })
        .unwrap();
    let started = Instant::now();
    let people = loop {
        let people = remote.people(false).unwrap();
        if !people.is_empty() || started.elapsed() > Duration::from_secs(20) {
            break people;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].faces, 4);
    assert_eq!(remote.status().unwrap().faces.faces, 4);
    let ana = remote.name_group(people[0].key, "Ana").unwrap();
    let page = remote.faces(dupper_faces::GroupKey::Person(ana), Default::default(), 0, 10).unwrap();
    assert_eq!(page.total, 4);
    assert_eq!(remote.face_thumb(page.faces[0].id).unwrap()[..2], [0xFF, 0xD8]);

    // Duplicates: an original and its copy; quarantining the copy moves it inside
    // the server's disk, and undo puts it back.
    let sub = lib.join("viaje");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("a.jpg"), "same bytes").unwrap();
    std::fs::write(sub.join("a (1).jpg"), "same bytes").unwrap();
    let files = vec![entry(sub.join("a.jpg")), entry(sub.join("a (1).jpg"))];
    let group = DupGroup {
        id: "g".into(),
        match_kind: MatchKind::Exact,
        kind: MediaKind::Image,
        size: 10,
        reclaimable_bytes: 10,
        files,
    };
    remote
        .upload_session(&ScanSession {
            root: lib.to_path_buf(),
            groups: vec![group],
            finished_at: 0,
        })
        .unwrap();
    assert_eq!(remote.session().unwrap().unwrap().groups.len(), 1);
    // Every copy of a group can't go.
    assert!(remote.quarantine(&[sub.join("a.jpg"), sub.join("a (1).jpg")]).is_err());
    let out = remote.quarantine(&[sub.join("a (1).jpg")]).unwrap();
    assert_eq!((out.done, out.failed.len()), (1, 0));
    assert!(!sub.join("a (1).jpg").exists());
    assert!(remote.session().unwrap().unwrap().groups.is_empty(), "the group is resolved");
    let ops = remote.operations().unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].root, lib, "history speaks desktop paths");
    remote.undo(ops[0].id).unwrap();
    assert_eq!(std::fs::read_to_string(sub.join("a (1).jpg")).unwrap(), "same bytes");

    // Renamed on the desktop: faces follow.
    let moved = (photos[0].path.clone(), lib.join("renombrada.jpg"));
    remote.rename_paths(std::slice::from_ref(&moved)).unwrap();
    let page = remote.faces(dupper_faces::GroupKey::Person(ana), Default::default(), 0, 10).unwrap();
    assert!(page.faces.iter().any(|f| f.path == moved.1));
}
