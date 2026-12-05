import { convertFileSrc, invoke } from "@tauri-apps/api/core";

// Mirrors the Rust types serialized by the Tauri commands (src-tauri/src/commands.rs).

export type MediaKind = "image" | "video";

export interface VideoMeta {
  width: number;
  height: number;
  duration_ms: number;
  /** Bits per second. */
  bitrate: number;
  codec: string;
}

export interface ImageMeta {
  width: number;
  height: number;
  /** EXIF capture time, "YYYY-MM-DD HH:MM:SS" (camera's local time). */
  taken_at?: string;
  camera?: string;
}

export interface FileEntry {
  path: string;
  size: number;
  /** Nanoseconds since the Unix epoch (lossy as a JS number; display only). */
  mtime: number;
  kind: MediaKind;
  video?: VideoMeta;
  image?: ImageMeta;
}

export type MatchKind = "exact" | "similar";

export interface DupGroup {
  /** BLAKE3 hex for exact groups. */
  id: string;
  match_kind: MatchKind;
  kind: MediaKind;
  /** Largest file in the group. */
  size: number;
  reclaimable_bytes: number;
  files: FileEntry[];
}

export interface ScanError {
  path: string | null;
  message: string;
}

export interface Summary {
  root: string;
  network: boolean;
  files_scanned: number;
  images: number;
  videos: number;
  bytes_scanned: number;
  duplicate_groups: number;
  exact_groups: number;
  similar_groups: number;
  similar_searched: boolean;
  redundant_files: number;
  reclaimable_bytes: number;
  cache_hits: number;
  bytes_read: number;
  elapsed_ms: number;
  finished_at: number;
  error_count: number;
  errors: ScanError[];
}

export interface Session {
  summary: Summary;
  groups: DupGroup[];
}

export type Stage = "listing" | "partial_hash" | "full_hash" | "video_fingerprint" | "image_fingerprint";

export interface Progress {
  stage: Stage;
  done: number;
  total: number;
  bytes: number;
}

export interface ScanFailed {
  message: string;
  cancelled: boolean;
}

export type Rule =
  | { rule: "highest_resolution" }
  | { rule: "highest_bitrate" }
  | { rule: "has_exif" }
  | { rule: "preferred_folders"; folders: string[] }
  | { rule: "descriptive_name" }
  | { rule: "oldest" }
  | { rule: "shortest_path" };

export interface OpOutcome {
  operation_id: number | null;
  done: number;
  bytes: number;
  failed: ScanError[];
}

export type OpKind = "quarantine" | "rename";
export type OpState = "quarantined" | "applied" | "restored" | "purged";

/** Where an operation's history lives: this PC, or the library server on the NAS. */
export type OpSource = "pc" | "nas";

export interface Operation {
  id: number;
  source: OpSource;
  kind: OpKind;
  root: string;
  created_at: number;
  state: OpState;
  files: number;
  bytes: number;
}

export interface Capabilities {
  ffmpeg: boolean;
}

// Renaming (src-tauri/src/rename_job.rs, crates/dupper-rename).

export interface RenameOptions {
  /** e.g. "{fecha:%Y-%m-%d_%H%M%S}_{camara}". The extension is kept from the file. */
  name_template: string;
  /** e.g. "{fecha:%Y}/{fecha:%m}"; empty keeps files in their folder. */
  folder_template: string;
  on_conflict: "suffix" | "skip";
  keep_live_photos: boolean;
  keep_raw_jpeg: boolean;
  keep_sidecars: boolean;
  lowercase_ext: boolean;
  skip_undated: boolean;
}

export type DateSource = "exif" | "quick_time" | "name" | "modified";
export type RenameRowStatus = "rename" | "suffixed" | "unchanged" | "skipped" | "undated";
export type RenameFilter = "changes" | "conflicts" | "unchanged" | "all";

export interface RenameStats {
  units: number;
  files: number;
  /** Files whose path changes. */
  moving: number;
  renamed: number;
  suffixed: number;
  unchanged: number;
  skipped: number;
  undated: number;
  from_exif: number;
  from_quicktime: number;
  from_name: number;
  from_modified: number;
}

export interface RenameRow {
  /** Relative to the prepared folder. */
  old: string;
  /** Pair and sidecars that travel along, by current name. */
  with: string[];
  /** Relative folder with trailing separator ("" for the root). */
  new_dir: string;
  new_name: string;
  source: DateSource;
  /** "YYYY-MM-DD HH:MM:SS" */
  date: string;
  status: RenameRowStatus;
}

export interface RenamePreview {
  stats: RenameStats;
  /** Rows matching the filter; `rows` holds the first of them. */
  matching: number;
  rows: RenameRow[];
}

export interface RenameSummary {
  root: string;
  network: boolean;
  files: number;
  images: number;
  videos: number;
  ffmpeg: boolean;
  metadata_errors: number;
  elapsed_ms: number;
}

export interface RenameProgress {
  step: "listing" | "metadata" | "folders" | "applying";
  done: number;
  /** 0 when unknown. */
  total: number;
}

export interface RenameApplied {
  outcome: OpOutcome;
  cancelled: boolean;
}

// Faces (src-tauri/src/faces_job.rs, crates/dupper-faces).

/** A named person, or a cluster of similar faces nobody has named yet. */
export interface GroupKey {
  kind: "person" | "cluster";
  id: number;
}

/** Real people (photos) or drawn anime characters. */
export type FaceKind = "human" | "anime";

/** Faces from photos, from videos, or both. */
export type MediaFilter = "all" | "photos" | "videos";

export interface PersonGroup {
  key: GroupKey;
  kind: FaceKind;
  name: string | null;
  faces: number;
  photos: number;
  videos: number;
  /** Face ID of the best picture. */
  cover: number;
  hidden: boolean;
}

export interface FaceRef {
  id: number;
  path: string;
  score: number;
  /** Assigned by the user rather than suggested by the grouping. */
  confirmed: boolean;
  /** Set when `path` is a video: when the face shows, in milliseconds. */
  video_ms: number | null;
}

export interface FacePage {
  total: number;
  faces: FaceRef[];
}

export interface LibraryStats {
  photos: number;
  /** Drawn (anime, illustration, cartoon). */
  drawn: number;
  videos: number;
  /** One per person and video. */
  video_faces: number;
  photos_with_faces: number;
  faces: number;
  anime_faces: number;
  people: number;
  characters: number;
}

export interface FacesSummary {
  root: string;
  images: number;
  analyzed: number;
  cache_hits: number;
  faces_found: number;
  characters_found: number;
  drawn: number;
  videos: number;
  videos_analyzed: number;
  video_faces: number;
  /** False when FFmpeg is missing and videos were skipped. */
  videos_searched: boolean;
  errors: number;
  first_error: string | null;
  clusters: number;
  /** Results went to the NAS, which regroups them in the background. */
  on_nas: boolean;
  elapsed_ms: number;
}

export interface FacesStatus {
  models: boolean;
  provider: string | null;
  busy: boolean;
  library: LibraryStats;
  summary: FacesSummary | null;
}

export interface FacesProgress {
  step: "models" | "loading" | "listing" | "faces" | "videos" | "grouping";
  /** Bytes while downloading models, photos or videos while analysing. */
  done: number;
  /** 0 when unknown. */
  total: number;
}

// Search by content (src-tauri/src/search_job.rs, crates/dupper-search).

export interface SearchHit {
  /** The photo, or the frame of the video that matched best. */
  item: number;
  path: string;
  /** Set for videos: when the matching frame shows, in milliseconds. */
  video_ms: number | null;
  /** Only meaningful to compare hits of the same search. */
  score: number;
}

export interface SearchSummary {
  root: string;
  images: number;
  videos: number;
  analyzed: number;
  cache_hits: number;
  errors: number;
  first_error: string | null;
  elapsed_ms: number;
}

export interface SearchStatus {
  models: boolean;
  provider: string | null;
  busy: boolean;
  ffmpeg: boolean;
  index: { photos: number; videos: number };
  summary: SearchSummary | null;
}

export interface SearchProgress {
  step: "models" | "loading" | "listing" | "indexing";
  /** Bytes while downloading models, files while indexing. */
  done: number;
  /** 0 when unknown. */
  total: number;
}

// Library on the NAS (src-tauri/src/nas.rs, crates/dupper-server).

export interface NasServerStatus {
  version: string;
  faces: LibraryStats;
  search: { photos: number; videos: number };
  text_search: "loading" | "ready" | "unavailable";
  task: string | null;
}

export interface NasStatus {
  paired: boolean;
  urls: string[];
  fingerprint: string | null;
  /** The library lives on the NAS. */
  active: boolean;
  connected: boolean;
  error: string | null;
  server: NasServerStatus | null;
}

export interface NasDevice {
  id: string;
  name: string;
  paired_at: number;
  last_seen: number;
}

// Settings (src-tauri/src/settings.rs).

/** What Dupper keeps in its data folder. */
export type StorageKind = "cache" | "thumbs" | "faces" | "search" | "models" | "journal";

export interface StorageInfo {
  data_dir: string;
  items: { kind: StorageKind; bytes: number }[];
  /** Where FFmpeg was found. */
  ffmpeg: string | null;
}

export interface ExpiredQuarantine {
  operations: number;
  files: number;
  bytes: number;
  /** Filled when the files were deleted. */
  failed: ScanError[];
}

/** URL of a face's thumbnail, served from the face library. */
export const faceThumb = (id: number) => convertFileSrc(String(id), "face");

export const api = {
  capabilities: () => invoke<Capabilities>("capabilities"),
  checkFolder: (path: string) =>
    invoke<{ exists: boolean; network: boolean }>("check_folder", { path }),
  startScan: (root: string, images: boolean, videos: boolean, similar: boolean) =>
    invoke<void>("start_scan", { root, images, videos, similar }),
  cancelScan: () => invoke<void>("cancel_scan"),
  getSession: () => invoke<Session | null>("get_session"),
  /** Deletions for exact groups only; similar groups need manual review. */
  autoSelect: (rules: Rule[]) => invoke<string[]>("auto_select", { rules }),
  keepers: (rules: Rule[]) => invoke<string[]>("keepers", { rules }),
  /** Path of a cached JPEG preview (HEIC, RAW, HEVC video…). */
  thumbnail: (path: string, ms?: number) => invoke<string>("thumbnail", { path, ms }),
  quarantine: (paths: string[]) => invoke<OpOutcome>("quarantine", { paths }),
  listOperations: () => invoke<Operation[]>("list_operations"),
  undoOperation: (id: number, source: OpSource) => invoke<OpOutcome>("undo_operation", { id, source }),
  purgeOperation: (id: number, source: OpSource) => invoke<OpOutcome>("purge_operation", { id, source }),
  nasStatus: () => invoke<NasStatus>("nas_status"),
  nasPair: (urls: string[], code: string) => invoke<NasStatus>("nas_pair", { urls, code }),
  nasSetActive: (active: boolean) => invoke<NasStatus>("nas_set_active", { active }),
  nasUnpair: () => invoke<void>("nas_unpair"),
  nasUploadLibrary: () => invoke<{ faces_bytes: number; search_bytes: number }>("nas_upload_library"),
  nasDevices: () => invoke<NasDevice[]>("nas_devices"),
  /** A one-time code (10 minutes) to pair a phone. */
  nasPairingCode: () => invoke<{ code: string; expires_at: number }>("nas_pairing_code"),
  nasRevoke: (id: string) => invoke<void>("nas_revoke", { id }),
  renamePrepare: (root: string, images: boolean, videos: boolean) =>
    invoke<void>("rename_prepare", { root, images, videos }),
  renameCancel: () => invoke<void>("rename_cancel"),
  renameStatus: () => invoke<{ summary: RenameSummary | null; busy: boolean }>("rename_status"),
  renamePreview: (options: RenameOptions, filter: RenameFilter, limit: number) =>
    invoke<RenamePreview>("rename_preview", { options, filter, limit }),
  /** Starts renaming in the background; returns how many files will move. */
  renameApply: (options: RenameOptions) => invoke<number>("rename_apply", { options }),
  facesStatus: () => invoke<FacesStatus>("faces_status"),
  facesAnalyze: (root: string, videos: boolean) => invoke<void>("faces_analyze", { root, videos }),
  facesCancel: () => invoke<void>("faces_cancel"),
  peopleList: (includeHidden: boolean) => invoke<PersonGroup[]>("people_list", { includeHidden }),
  personFaces: (key: GroupKey, media: MediaFilter, offset: number, limit: number) =>
    invoke<FacePage>("person_faces", { key, media, offset, limit }),
  /** Returns the person's ID; naming like an existing person merges both. */
  personName: (key: GroupKey, name: string) => invoke<number>("person_name", { key, name }),
  personMerge: (from: GroupKey, into: number) => invoke<void>("person_merge", { from, into }),
  personHide: (person: number, hidden: boolean) => invoke<void>("person_hide", { person, hidden }),
  personForget: (person: number) => invoke<void>("person_forget", { person }),
  facesMove: (faces: number[], person: number) => invoke<void>("faces_move", { faces, person }),
  facesRemove: (faces: number[]) => invoke<void>("faces_remove", { faces }),
  searchStatus: () => invoke<SearchStatus>("search_status"),
  searchIndex: (root: string) => invoke<void>("search_index", { root }),
  searchCancel: () => invoke<void>("search_cancel"),
  searchText: (query: string, media: MediaFilter, skip: number, limit: number) =>
    invoke<SearchHit[]>("search_text", { query, media, skip, limit }),
  searchSimilar: (item: number, media: MediaFilter, skip: number, limit: number) =>
    invoke<SearchHit[]>("search_similar", { item, media, skip, limit }),
  storageInfo: () => invoke<StorageInfo>("storage_info"),
  clearStorage: (kind: StorageKind) => invoke<void>("clear_storage", { kind }),
  /** Quarantines older than `days`; with `purge` their files are deleted for good. */
  quarantineExpired: (days: number, purge: boolean) =>
    invoke<ExpiredQuarantine>("quarantine_expired", { days, purge }),
};
