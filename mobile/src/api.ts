import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type {
  FaceKind,
  FacePage,
  GroupKey,
  LibraryStats,
  MediaFilter,
  OpOutcome,
  Operation,
  PersonGroup,
  SearchHit,
  DupGroup,
} from "@desktop/lib/api";

export type { FaceKind, FacePage, GroupKey, MediaFilter, OpOutcome, Operation, PersonGroup, SearchHit, DupGroup };

export interface ServerStatus {
  version: string;
  faces: LibraryStats;
  search: { photos: number; videos: number };
  text_search: "loading" | "ready" | "unavailable";
  task: string | null;
}

export interface Connection {
  paired: boolean;
  urls: string[];
  connected: boolean;
  via: string | null;
  error: string | null;
  server: ServerStatus | null;
}

export interface ScanSession {
  root: string;
  groups: DupGroup[];
  finished_at: number;
}

/** Pictures and videos come from the NAS through the app's `dupper://` protocol. */
const BASE = convertFileSrc("", "dupper");
const q = (path: string, ms?: number | null) =>
  `path=${encodeURIComponent(path)}${ms != null ? `&ms=${ms}` : ""}`;

export const media = {
  face: (id: number) => `${BASE}face/${id}`,
  /** A 480 px preview; for a video, the frame at `ms`. */
  thumb: (path: string, ms?: number | null) => `${BASE}thumb?${q(path, ms)}`,
  /** The whole photo. */
  file: (path: string) => `${BASE}file?${q(path)}`,
  /** A preview of one of the phone's own photos or videos (`i123`, `v45`). */
  phone: (key: string, size = 256) => `${BASE}phone/${key}?s=${size}`,
  /** A video, streamed in pieces. */
  video: (path: string, ms?: number | null) => `${BASE}raw?${q(path)}${ms ? `#t=${(ms / 1000).toFixed(1)}` : ""}`,
};

export const api = {
  connection: () => invoke<Connection>("connection"),
  pair: (urls: string[], code: string) => invoke<void>("pair", { urls, code }),
  unpair: () => invoke<void>("unpair"),
  people: (includeHidden: boolean) => invoke<PersonGroup[]>("people", { includeHidden }),
  personFaces: (key: GroupKey, media: MediaFilter, skip: number, limit: number) =>
    invoke<FacePage>("person_faces", { key, media, skip, limit }),
  personName: (key: GroupKey, name: string) => invoke<number>("person_name", { key, name }),
  personMerge: (from: GroupKey, into: number) => invoke<void>("person_merge", { from, into }),
  personHide: (person: number, hidden: boolean) => invoke<void>("person_hide", { person, hidden }),
  personForget: (person: number) => invoke<void>("person_forget", { person }),
  facesMove: (faces: number[], person: number) => invoke<void>("faces_move", { faces, person }),
  facesRemove: (faces: number[]) => invoke<void>("faces_remove", { faces }),
  searchText: (query: string, media: MediaFilter, skip: number, limit: number) =>
    invoke<SearchHit[]>("search_text", { query, media, skip, limit }),
  searchSimilar: (item: number, media: MediaFilter, skip: number, limit: number) =>
    invoke<SearchHit[]>("search_similar", { item, media, skip, limit }),
  session: () => invoke<ScanSession | null>("session"),
  quarantine: (paths: string[]) => invoke<OpOutcome>("quarantine", { paths }),
  operations: () => invoke<Operation[]>("operations"),
  undo: (id: number) => invoke<OpOutcome>("undo", { id }),
  purge: (id: number) => invoke<OpOutcome>("purge", { id }),
  /** Downloads a file from the NAS and saves it to the gallery, or shares it. */
  exportFile: (path: string, share: boolean) => invoke<void>("export_file", { path, share }),
};

const NATIVE_IMAGES = new Set(["jpg", "jpeg", "jpe", "png", "webp", "gif", "bmp", "avif"]);
const VIDEOS = new Set(["mp4", "m4v", "mov", "webm", "mkv", "avi", "wmv", "mpg", "mpeg", "3gp", "mts", "m2ts"]);

export function extension(path: string): string {
  const name = path.split(/[\\/]/).pop() ?? "";
  const dot = name.lastIndexOf(".");
  return dot < 0 ? "" : name.slice(dot + 1).toLowerCase();
}

export const isVideo = (path: string) => VIDEOS.has(extension(path));
/** The webview shows these photos itself; others (HEIC, RAW) use the server's preview. */
export const isNativeImage = (path: string) => NATIVE_IMAGES.has(extension(path));
export const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;
