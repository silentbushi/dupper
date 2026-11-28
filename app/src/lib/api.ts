import { invoke } from "@tauri-apps/api/core";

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

export type OpState = "quarantined" | "restored" | "purged";

export interface Operation {
  id: number;
  root: string;
  created_at: number;
  state: OpState;
  files: number;
  bytes: number;
}

export interface Capabilities {
  ffmpeg: boolean;
}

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
  thumbnail: (path: string) => invoke<string>("thumbnail", { path }),
  quarantine: (paths: string[]) => invoke<OpOutcome>("quarantine", { paths }),
  listOperations: () => invoke<Operation[]>("list_operations"),
  undoOperation: (id: number) => invoke<OpOutcome>("undo_operation", { id }),
  purgeOperation: (id: number) => invoke<OpOutcome>("purge_operation", { id }),
};
