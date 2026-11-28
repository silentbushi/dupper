import { invoke } from "@tauri-apps/api/core";

// Mirrors the Rust types serialized by the Tauri commands (src-tauri/src/commands.rs).

export type MediaKind = "image" | "video";

export interface FileEntry {
  path: string;
  size: number;
  /** Nanoseconds since the Unix epoch (lossy as a JS number; display only). */
  mtime: number;
  kind: MediaKind;
}

export interface DupGroup {
  hash: string;
  size: number;
  kind: MediaKind;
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

export type Stage = "listing" | "partial_hash" | "full_hash";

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

export const api = {
  checkFolder: (path: string) =>
    invoke<{ exists: boolean; network: boolean }>("check_folder", { path }),
  startScan: (root: string, images: boolean, videos: boolean) =>
    invoke<void>("start_scan", { root, images, videos }),
  cancelScan: () => invoke<void>("cancel_scan"),
  getSession: () => invoke<Session | null>("get_session"),
  autoSelect: (rules: Rule[]) => invoke<string[]>("auto_select", { rules }),
  quarantine: (paths: string[]) => invoke<OpOutcome>("quarantine", { paths }),
  listOperations: () => invoke<Operation[]>("list_operations"),
  undoOperation: (id: number) => invoke<OpOutcome>("undo_operation", { id }),
  purgeOperation: (id: number) => invoke<OpOutcome>("purge_operation", { id }),
};
