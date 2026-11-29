//! Turns a template into a concrete list of renames: which files move where, which
//! travel together, and how name clashes are resolved.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use dupper_core::{CaptureMeta, FileEntry, MediaKind, Move};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::date::{DateSource, Dated, capture_date};
use crate::template::{Fields, Template};

const SIDECAR_EXTS: &[&str] = &["xmp", "aae"];
const RAW_EXTS: &[&str] = &[
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "rw2", "rwl", "raf", "orf",
    "pef", "srw", "x3f", "3fr", "iiq",
];
const HEIF_EXTS: &[&str] = &["heic", "heif"];
/// Give up on a name after this many numbered variants.
const MAX_SUFFIX: usize = 9999;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conflict {
    /// Append `_2`, `_3`… until the name is free.
    #[default]
    Suffix,
    /// Leave the file as it is.
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameOptions {
    pub name_template: String,
    /// Destination folders relative to the chosen root, e.g. `{fecha:%Y}/{fecha:%m}`.
    /// Empty keeps every file in its current folder.
    #[serde(default)]
    pub folder_template: String,
    #[serde(default)]
    pub on_conflict: Conflict,
    /// HEIC/JPEG + MOV with the same name (Live Photos) share the new name.
    pub keep_live_photos: bool,
    /// Several images with the same name (RAW + JPEG) share the new name.
    pub keep_raw_jpeg: bool,
    /// `.xmp` / `.aae` files follow their photo.
    pub keep_sidecars: bool,
    /// `IMG_1.JPG` → `….jpg`.
    pub lowercase_ext: bool,
    /// Leave alone files whose only date is the modification time, which for copies
    /// and downloads is when they were copied, not taken.
    #[serde(default)]
    pub skip_undated: bool,
}

impl Default for RenameOptions {
    fn default() -> Self {
        Self {
            name_template: "{fecha:%Y-%m-%d_%H%M%S}".into(),
            folder_template: String::new(),
            on_conflict: Conflict::Suffix,
            keep_live_photos: true,
            keep_raw_jpeg: true,
            keep_sidecars: true,
            lowercase_ext: true,
            skip_undated: false,
        }
    }
}

/// Names present in each folder, read once and reused across previews: checking
/// targets one by one would take a network round trip each on a NAS.
#[derive(Debug, Default)]
pub struct DirIndex {
    dirs: HashMap<String, Listing>,
}

#[derive(Debug, Default)]
struct Listing {
    names: Vec<String>,
    lower: HashSet<String>,
}

impl DirIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every entry name in `dir` (empty if it doesn't exist or can't be read).
    pub fn read(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Reads the folders holding `files` in parallel: one listing per folder instead
    /// of one network round trip per lookup later.
    pub fn preload(&mut self, files: &[FileEntry], pool: &rayon::ThreadPool) {
        let mut dirs: Vec<&Path> = files.iter().filter_map(|f| f.path.parent()).collect();
        dirs.sort_unstable();
        dirs.dedup();
        dirs.retain(|d| !self.contains_dir(d));
        let listings: Vec<(&Path, Vec<String>)> =
            pool.install(|| dirs.par_iter().map(|&d| (d, Self::read(d))).collect());
        for (dir, names) in listings {
            self.insert(dir, names);
        }
    }

    pub fn insert(&mut self, dir: &Path, names: Vec<String>) {
        let lower = names.iter().map(|n| n.to_lowercase()).collect();
        self.dirs.insert(key(dir), Listing { names, lower });
    }

    pub fn contains_dir(&self, dir: &Path) -> bool {
        self.dirs.contains_key(&key(dir))
    }

    fn listing(&mut self, dir: &Path) -> &Listing {
        self.dirs.entry(key(dir)).or_insert_with(|| {
            let names = Self::read(dir);
            let lower = names.iter().map(|n| n.to_lowercase()).collect();
            Listing { names, lower }
        })
    }

    fn exists(&mut self, path: &Path) -> bool {
        match (path.parent(), path.file_name()) {
            (Some(dir), Some(name)) => self
                .listing(dir)
                .lower
                .contains(&name.to_string_lossy().to_lowercase()),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Rename,
    /// Renamed with a `_2`-style suffix because the plain name was taken.
    Suffixed,
    /// Already has the name the template gives it.
    Unchanged,
    /// The name was taken and the options say to skip.
    Skipped,
    /// No date besides the modification time, and the options say to skip those.
    Undated,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlannedFile {
    pub from: PathBuf,
    pub to: PathBuf,
    pub size: u64,
    #[serde(skip)]
    expect: Option<(u64, i64)>,
}

/// Files renamed together: the main one first, then its pair and sidecars.
#[derive(Debug, Clone, Serialize)]
pub struct Unit {
    pub files: Vec<PlannedFile>,
    pub kind: MediaKind,
    pub source: DateSource,
    /// `YYYY-MM-DD HH:MM:SS`.
    pub date: String,
    pub status: Status,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Stats {
    pub units: usize,
    pub files: usize,
    /// Files whose path changes.
    pub moving: usize,
    pub renamed: usize,
    pub suffixed: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub undated: usize,
    pub from_exif: usize,
    pub from_quicktime: usize,
    pub from_name: usize,
    pub from_modified: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub units: Vec<Unit>,
    pub stats: Stats,
}

impl Plan {
    /// The file moves to perform, for [`dupper_core::Journal::rename`].
    pub fn moves(&self) -> Vec<Move> {
        self.units
            .iter()
            .filter(|u| matches!(u.status, Status::Rename | Status::Suffixed))
            .flat_map(|u| &u.files)
            .filter(|f| f.from != f.to)
            .map(|f| Move {
                from: f.from.clone(),
                to: f.to.clone(),
                size: f.size,
                expect: f.expect,
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
enum SidecarStyle {
    /// `IMG_1.xmp`
    Stem,
    /// `IMG_1.HEIC.xmp`
    FullName,
}

struct Draft {
    /// Indexes into the scanned files; the main file first.
    members: Vec<usize>,
    sidecars: Vec<(PathBuf, SidecarStyle)>,
    dated: Dated,
    camera: Option<String>,
    dest: PathBuf,
    stem: String,
}

/// Plans renaming every file in `files` (all under `root`) per `opts`. `captures`
/// is parallel to `files`. Fails only on an invalid template.
pub fn plan(
    root: &Path,
    files: &[FileEntry],
    captures: &[Option<CaptureMeta>],
    opts: &RenameOptions,
    dirs: &mut DirIndex,
) -> Result<Plan, String> {
    let name_template = Template::parse(&opts.name_template)?;
    let folder_templates: Vec<Template> = opts
        .folder_template
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(Template::parse)
        .collect::<Result<_, _>>()?;
    if folder_templates.iter().any(Template::uses_sequence) {
        return Err("{secuencia} no se puede usar en las carpetas".into());
    }

    let mut drafts: Vec<Draft> = group(files, opts)
        .into_iter()
        .map(|members| {
            let main = &files[members[0]];
            let capture = captures.get(members[0]).and_then(Option::as_ref);
            let dated = capture_date(main, capture);
            let camera = capture.and_then(|c| c.camera.clone());
            let original = stem_of(&main.path);
            let dest = if folder_templates.is_empty() {
                main.path.parent().unwrap_or(root).to_path_buf()
            } else {
                let fields = Fields {
                    when: dated.when,
                    camera: camera.as_deref(),
                    sequence: 0,
                    original: &original,
                };
                let mut dest = root.to_path_buf();
                dest.extend(folder_templates.iter().filter_map(|t| t.render(&fields)));
                dest
            };
            Draft {
                members,
                sidecars: Vec::new(),
                dated,
                camera,
                dest,
                stem: original,
            }
        })
        .collect();

    if opts.keep_sidecars {
        attach_sidecars(&mut drafts, files, dirs);
    }

    let left_alone = |d: &Draft| opts.skip_undated && d.dated.source == DateSource::Modified;

    // Numbering follows capture order within each destination folder.
    drafts.sort_by_cached_key(|d| (key(&d.dest), d.dated.when, key(&files[d.members[0]].path)));
    let mut counters: HashMap<String, usize> = HashMap::new();
    for d in &mut drafts {
        if left_alone(d) {
            continue;
        }
        let sequence = counters.entry(key(&d.dest)).or_insert(0);
        *sequence += 1;
        let fields = Fields {
            when: d.dated.when,
            camera: d.camera.as_deref(),
            sequence: *sequence,
            original: &d.stem,
        };
        if let Some(stem) = name_template.render(&fields) {
            d.stem = stem;
        }
    }

    let targets = |d: &Draft, stem: &str| -> Vec<PathBuf> {
        let main_ext = ext_of(&files[d.members[0]].path, opts.lowercase_ext);
        d.members
            .iter()
            .map(|&i| {
                let ext = ext_of(&files[i].path, opts.lowercase_ext);
                d.dest.join(format!("{stem}.{ext}"))
            })
            .chain(d.sidecars.iter().map(|(path, style)| {
                let ext = ext_of(path, opts.lowercase_ext);
                d.dest.join(match style {
                    SidecarStyle::Stem => format!("{stem}.{ext}"),
                    SidecarStyle::FullName => format!("{stem}.{main_ext}.{ext}"),
                })
            }))
            .collect()
    };
    let sources = |d: &Draft| -> Vec<PathBuf> {
        d.members
            .iter()
            .map(|&i| files[i].path.clone())
            .chain(d.sidecars.iter().map(|(p, _)| p.clone()))
            .collect()
    };

    let first: Vec<Vec<PathBuf>> = drafts.iter().map(|d| targets(d, &d.stem)).collect();
    // Files that keep their path, whether already named right or left alone.
    let unchanged: Vec<bool> = drafts
        .iter()
        .zip(&first)
        .map(|(d, t)| left_alone(d) || sources(d) == *t)
        .collect();
    let mut claimed: HashSet<String> = HashSet::new();
    let mut moving: HashSet<String> = HashSet::new();
    for (d, &same) in drafts.iter().zip(&unchanged) {
        for p in sources(d) {
            if same {
                claimed.insert(key(&p));
            } else {
                moving.insert(key(&p));
            }
        }
    }

    let mut units = Vec::with_capacity(drafts.len());
    let mut stats = Stats::default();
    for (i, d) in drafts.iter().enumerate() {
        let from = sources(d);
        let own: HashSet<String> = from.iter().map(|p| key(p)).collect();
        let (status, to) = if left_alone(d) {
            (Status::Undated, from.clone())
        } else if unchanged[i] {
            (Status::Unchanged, from.clone())
        } else {
            let mut outcome = (Status::Skipped, from.clone());
            for n in 1..=MAX_SUFFIX {
                let to = if n == 1 {
                    first[i].clone()
                } else {
                    targets(d, &format!("{}_{n}", d.stem))
                };
                let free = to.iter().all(|t| {
                    let k = key(t);
                    !claimed.contains(&k)
                        && (own.contains(&k) || moving.contains(&k) || !dirs.exists(t))
                });
                if free {
                    let status = if to == from {
                        Status::Unchanged
                    } else if n == 1 {
                        Status::Rename
                    } else {
                        Status::Suffixed
                    };
                    outcome = (status, to);
                    break;
                }
                if opts.on_conflict == Conflict::Skip {
                    break;
                }
            }
            outcome
        };
        claimed.extend(to.iter().map(|p| key(p)));

        let planned: Vec<PlannedFile> = from
            .iter()
            .zip(&to)
            .enumerate()
            .map(|(k, (from, to))| {
                let scanned = d.members.get(k).map(|&m| &files[m]);
                PlannedFile {
                    from: from.clone(),
                    to: to.clone(),
                    size: scanned.map_or(0, |f| f.size),
                    expect: scanned.map(|f| (f.size, f.mtime)),
                }
            })
            .collect();

        stats.units += 1;
        stats.files += planned.len();
        match status {
            Status::Rename => stats.renamed += 1,
            Status::Suffixed => stats.suffixed += 1,
            Status::Unchanged => stats.unchanged += 1,
            Status::Skipped => stats.skipped += 1,
            Status::Undated => stats.undated += 1,
        }
        if matches!(status, Status::Rename | Status::Suffixed) {
            stats.moving += planned.iter().filter(|f| f.from != f.to).count();
        }
        match d.dated.source {
            DateSource::Exif => stats.from_exif += 1,
            DateSource::QuickTime => stats.from_quicktime += 1,
            DateSource::Name => stats.from_name += 1,
            DateSource::Modified => stats.from_modified += 1,
        }
        units.push(Unit {
            files: planned,
            kind: files[d.members[0]].kind,
            source: d.dated.source,
            date: d.dated.when.format("%Y-%m-%d %H:%M:%S").to_string(),
            status,
        });
    }
    Ok(Plan { units, stats })
}

/// Groups files sharing folder and name (IMG_1.HEIC + IMG_1.MOV) per the options;
/// the main file (RAW, then HEIF, then other images, then video) comes first.
fn group(files: &[FileEntry], opts: &RenameOptions) -> Vec<Vec<usize>> {
    let mut by_name: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        let dir = f.path.parent().map(key).unwrap_or_default();
        by_name
            .entry((dir, stem_of(&f.path).to_lowercase()))
            .or_default()
            .push(i);
    }
    let mut keyed: Vec<_> = by_name.into_iter().collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));

    let mut units = Vec::with_capacity(files.len());
    for (_, mut members) in keyed {
        members.sort_by_cached_key(|&i| (priority(&files[i]), key(&files[i].path)));
        let main = members[0];
        let mut unit = vec![main];
        for &m in &members[1..] {
            let joins = match (files[main].kind, files[m].kind) {
                (MediaKind::Image, MediaKind::Video) => opts.keep_live_photos,
                (MediaKind::Image, MediaKind::Image) => opts.keep_raw_jpeg,
                _ => false,
            };
            if joins {
                unit.push(m);
            } else {
                units.push(vec![m]);
            }
        }
        units.push(unit);
    }
    units
}

fn priority(f: &FileEntry) -> u8 {
    let ext = ext_of(&f.path, true);
    match f.kind {
        MediaKind::Image if RAW_EXTS.contains(&ext.as_str()) => 0,
        MediaKind::Image if HEIF_EXTS.contains(&ext.as_str()) => 1,
        MediaKind::Image => 2,
        MediaKind::Video => 3,
    }
}

/// Finds `.xmp`/`.aae` files next to each unit's main file.
fn attach_sidecars(drafts: &mut [Draft], files: &[FileEntry], dirs: &mut DirIndex) {
    let mut taken: HashSet<String> = HashSet::new();
    for d in drafts {
        let main = &files[d.members[0]].path;
        let Some(dir) = main.parent() else { continue };
        let stem = stem_of(main).to_lowercase();
        let full = main
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        for name in &dirs.listing(dir).names {
            let lower = name.to_lowercase();
            let Some((base, ext)) = lower.rsplit_once('.') else {
                continue;
            };
            if !SIDECAR_EXTS.contains(&ext) {
                continue;
            }
            let style = if base == stem {
                SidecarStyle::Stem
            } else if base == full {
                SidecarStyle::FullName
            } else {
                continue;
            };
            let path = dir.join(name);
            if taken.insert(key(&path)) {
                d.sidecars.push((path, style));
            }
        }
    }
}

fn stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn ext_of(path: &Path, lowercase: bool) -> String {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    if lowercase { ext.to_lowercase() } else { ext }
}

/// Paths compare case-insensitively, as on Windows and most NAS shares.
fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Lib {
        dir: tempfile::TempDir,
        files: Vec<FileEntry>,
        captures: Vec<Option<CaptureMeta>>,
    }

    impl Lib {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                files: Vec::new(),
                captures: Vec::new(),
            }
        }

        fn root(&self) -> &Path {
            self.dir.path()
        }

        fn add(&mut self, rel: &str, taken_at: Option<&str>, camera: Option<&str>) {
            let path = self.root().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, rel).unwrap();
            let kind = MediaKind::from_path(&path).unwrap();
            self.files.push(FileEntry {
                size: rel.len() as u64,
                mtime: 0,
                kind,
                video: None,
                image: None,
                path,
            });
            self.captures.push(Some(CaptureMeta {
                taken_at: taken_at.map(str::to_string),
                camera: camera.map(str::to_string),
            }));
        }

        fn touch(&self, rel: &str) {
            let path = self.root().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }

        fn plan(&self, opts: &RenameOptions) -> Plan {
            plan(
                self.root(),
                &self.files,
                &self.captures,
                opts,
                &mut DirIndex::new(),
            )
            .unwrap()
        }

        fn rel(&self, p: &Path) -> String {
            p.strip_prefix(self.root())
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        }

        /// (from, to) of every planned file, relative to the root.
        fn pairs(&self, plan: &Plan) -> Vec<(String, String)> {
            let mut v: Vec<_> = plan
                .units
                .iter()
                .flat_map(|u| &u.files)
                .map(|f| (self.rel(&f.from), self.rel(&f.to)))
                .collect();
            v.sort();
            v
        }
    }

    fn opts(name: &str, folders: &str) -> RenameOptions {
        RenameOptions {
            name_template: name.into(),
            folder_template: folders.into(),
            ..Default::default()
        }
    }

    #[test]
    fn live_photo_raw_pair_and_sidecars_share_the_new_name() {
        let mut lib = Lib::new();
        lib.add(
            "IMG_4821.HEIC",
            Some("2023-07-14 18:22:05"),
            Some("Apple iPhone 14 Pro"),
        );
        lib.add("IMG_4821.MOV", Some("2023-07-14 18:22:06"), None);
        lib.add(
            "DSC_0192.NEF",
            Some("2019-09-21 17:05:12"),
            Some("Nikon D750"),
        );
        lib.add("DSC_0192.JPG", Some("2019-09-21 17:05:12"), None);
        lib.touch("DSC_0192.xmp");
        lib.touch("IMG_4821.HEIC.aae");

        let plan = lib.plan(&opts(
            "{fecha:%Y-%m-%d_%H%M%S}_{camara}",
            "{fecha:%Y}/{fecha:%m}",
        ));
        assert_eq!(
            lib.pairs(&plan),
            [
                ("DSC_0192.JPG", "2019/09/2019-09-21_170512_Nikon-D750.jpg"),
                ("DSC_0192.NEF", "2019/09/2019-09-21_170512_Nikon-D750.nef"),
                ("DSC_0192.xmp", "2019/09/2019-09-21_170512_Nikon-D750.xmp"),
                (
                    "IMG_4821.HEIC",
                    "2023/07/2023-07-14_182205_Apple-iPhone-14-Pro.heic"
                ),
                (
                    "IMG_4821.HEIC.aae",
                    "2023/07/2023-07-14_182205_Apple-iPhone-14-Pro.heic.aae"
                ),
                (
                    "IMG_4821.MOV",
                    "2023/07/2023-07-14_182205_Apple-iPhone-14-Pro.mov"
                ),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        assert_eq!(plan.units.len(), 2);
        assert_eq!(
            plan.units[0].files[0].from.extension().unwrap(),
            "NEF",
            "RAW leads"
        );
        assert_eq!(
            (plan.stats.units, plan.stats.files, plan.stats.moving),
            (2, 6, 6)
        );
    }

    #[test]
    fn pairs_split_when_options_are_off() {
        let mut lib = Lib::new();
        lib.add("IMG_1.HEIC", Some("2023-07-14 18:22:05"), None);
        lib.add("IMG_1.MOV", Some("2023-07-14 18:22:09"), None);
        lib.touch("IMG_1.xmp");
        let o = RenameOptions {
            keep_live_photos: false,
            keep_sidecars: false,
            ..opts("{fecha:%H%M%S}", "")
        };
        let pairs = lib.pairs(&lib.plan(&o));
        assert_eq!(
            pairs,
            [("IMG_1.HEIC", "182205.heic"), ("IMG_1.MOV", "182209.mov")]
                .map(|(a, b)| (a.to_string(), b.to_string()))
        );
    }

    #[test]
    fn same_second_gets_a_suffix_or_is_skipped() {
        let mut lib = Lib::new();
        lib.add("a.jpg", Some("2023-07-14 18:22:05"), None);
        lib.add("b.jpg", Some("2023-07-14 18:22:05"), None);
        lib.add("c.jpg", Some("2023-07-14 18:22:05"), None);
        let plan = lib.plan(&opts("{fecha:%Y%m%d_%H%M%S}", ""));
        assert_eq!(
            lib.pairs(&plan),
            [
                ("a.jpg", "20230714_182205.jpg"),
                ("b.jpg", "20230714_182205_2.jpg"),
                ("c.jpg", "20230714_182205_3.jpg"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        assert_eq!((plan.stats.renamed, plan.stats.suffixed), (1, 2));

        let skip = RenameOptions {
            on_conflict: Conflict::Skip,
            ..opts("{fecha:%Y%m%d_%H%M%S}", "")
        };
        let plan = lib.plan(&skip);
        assert_eq!((plan.stats.renamed, plan.stats.skipped), (1, 2));
        assert_eq!(plan.moves().len(), 1);
    }

    #[test]
    fn existing_files_are_never_targets_but_vacated_ones_are() {
        let mut lib = Lib::new();
        lib.touch("20230714.jpg"); // not part of the scan: must stay untouched
        lib.add("x.jpg", Some("2023-07-14 10:00:00"), None);
        // y.jpg takes the name 20230716.jpg, which the scanned file holding it vacates.
        lib.add("y.jpg", Some("2023-07-16 10:00:00"), None);
        lib.add("20230716.jpg", Some("2023-07-17 10:00:00"), None);
        let plan = lib.plan(&opts("{fecha:%Y%m%d}", ""));
        assert_eq!(
            lib.pairs(&plan),
            [
                ("20230716.jpg", "20230717.jpg"),
                ("x.jpg", "20230714_2.jpg"),
                ("y.jpg", "20230716.jpg"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );

        let same = lib.plan(&opts("{original}", ""));
        assert_eq!(same.stats.unchanged, 3, "same name: nothing to do");
        assert!(same.moves().is_empty());
    }

    #[test]
    fn rerunning_the_same_template_changes_nothing() {
        let mut lib = Lib::new();
        lib.add("20230714_182205.jpg", Some("2023-07-14 18:22:05"), None);
        lib.add("20230714_182205_2.jpg", Some("2023-07-14 18:22:05"), None);
        lib.add("IMG_9.JPG", Some("2023-07-14 18:22:05"), None);
        let plan = lib.plan(&opts("{fecha:%Y%m%d_%H%M%S}", ""));
        assert_eq!(plan.stats.unchanged, 2);
        assert_eq!(
            lib.pairs(&plan)[2],
            ("IMG_9.JPG".to_string(), "20230714_182205_3.jpg".to_string())
        );
    }

    #[test]
    fn sequence_counts_in_capture_order_per_folder() {
        let mut lib = Lib::new();
        lib.add("b.jpg", Some("2023-07-14 12:00:00"), None);
        lib.add("a.jpg", Some("2023-07-14 13:00:00"), None);
        lib.add("c.jpg", Some("2023-08-01 09:00:00"), None);
        let plan = lib.plan(&opts("Viaje_{secuencia:03}", "{fecha:%Y-%m}"));
        assert_eq!(
            lib.pairs(&plan),
            [
                ("a.jpg", "2023-07/Viaje_002.jpg"),
                ("b.jpg", "2023-07/Viaje_001.jpg"),
                ("c.jpg", "2023-08/Viaje_001.jpg"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
    }

    #[test]
    fn files_without_metadata_fall_back_to_their_name() {
        let mut lib = Lib::new();
        lib.add("WhatsApp Image 2022-03-04 at 10.15.22.jpeg", None, None);
        let plan = lib.plan(&opts("{fecha:%Y-%m-%d_%H%M%S}", ""));
        assert_eq!(plan.units[0].source, DateSource::Name);
        assert_eq!(lib.pairs(&plan)[0].1, "2022-03-04_101522.jpeg".to_string());
    }

    #[test]
    fn undated_files_can_be_left_alone() {
        let mut lib = Lib::new();
        lib.add("ComfyUI_00042_.png", None, None);
        lib.add("b.jpg", Some("2023-07-14 12:00:00"), None);
        lib.add("IMG_20230714_130000.jpg", None, None);
        let o = RenameOptions {
            skip_undated: true,
            ..opts("{fecha:%Y%m%d}_{secuencia:2}", "")
        };
        let plan = lib.plan(&o);
        assert_eq!(
            lib.pairs(&plan),
            [
                ("ComfyUI_00042_.png", "ComfyUI_00042_.png"),
                ("IMG_20230714_130000.jpg", "20230714_02.jpg"),
                ("b.jpg", "20230714_01.jpg"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        assert_eq!(plan.stats.undated, 1);
        assert_eq!(plan.moves().len(), 2);
    }

    #[test]
    fn bad_templates_are_reported() {
        let lib = Lib::new();
        let err = plan(
            lib.root(),
            &[],
            &[],
            &opts("{lugar}", ""),
            &mut DirIndex::new(),
        );
        assert!(err.is_err());
        let err = plan(
            lib.root(),
            &[],
            &[],
            &opts("{fecha}", "{secuencia}"),
            &mut DirIndex::new(),
        );
        assert!(err.is_err());
    }
}
