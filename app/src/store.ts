import { create } from "zustand";
import {
  api,
  type Capabilities,
  type FacesProgress,
  type Progress,
  type RenameOptions,
  type RenameProgress,
  type RenameSummary,
  type SearchProgress,
  type Session,
  type Stage,
} from "./lib/api";
import { DEFAULT_RULES, type RuleSetting, toBackendRules } from "./lib/rules";

export const DEFAULT_RENAME: RenameOptions = {
  name_template: "{fecha:%Y-%m-%d_%H%M%S}_{camara}",
  folder_template: "",
  on_conflict: "suffix",
  keep_live_photos: true,
  keep_raw_jpeg: true,
  keep_sidecars: true,
  lowercase_ext: true,
  skip_undated: false,
};

/** A rename preparation or application running in the backend. */
export interface RenameJob {
  kind: "prepare" | "apply";
  root: string;
  progress: RenameProgress | null;
  startedAt: number;
}

/** A face search running in the backend. */
export interface FacesJob {
  root: string;
  progress: FacesProgress | null;
  startedAt: number;
}

/** A folder being prepared for search in the backend. */
export interface SearchJob {
  root: string;
  progress: SearchProgress | null;
  startedAt: number;
}

export type Page = "home" | "scan" | "duplicates" | "rename" | "people" | "search" | "history" | "settings";

export interface ScanRun {
  root: string;
  /** Stages this scan will go through. */
  stages: Stage[];
  status: "running" | "done" | "failed" | "cancelled";
  progress: Progress | null;
  startedAt: number;
  /** When the current stage began, for per-stage rates. */
  stageStartedAt: number;
  message?: string;
}

export interface Prefs {
  recents: string[];
  preferredFolders: string[];
  rules: RuleSetting[];
  /** Search for similar photos and videos when scanning. */
  scanSimilar: boolean;
  rename: RenameOptions;
  /** Quarantines older than this many days are emptied when Dupper starts; null never. */
  quarantineDays: number | null;
  /** Face searches also look at videos. */
  facesVideos: boolean;
}

export interface Toast {
  kind: "ok" | "warn" | "error";
  text: string;
}

const PREFS_KEY = "dupper.prefs.v3";
/** Older versions stored rules that didn't exist yet (resolution, bitrate, EXIF) as
 * disabled; migrating keeps folders but resets the rules to the new defaults. */
const LEGACY_PREFS_KEYS = ["dupper.prefs.v2", "dupper.prefs.v1"];
const MAX_RECENTS = 6;

function loadPrefs(): Prefs {
  const fallback: Prefs = {
    recents: [],
    preferredFolders: [],
    rules: DEFAULT_RULES,
    scanSimilar: true,
    rename: DEFAULT_RENAME,
    quarantineDays: null,
    facesVideos: true,
  };
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (!raw) {
      const legacy = LEGACY_PREFS_KEYS.map((k) => localStorage.getItem(k)).find((v) => v !== null);
      if (!legacy) return fallback;
      const old = JSON.parse(legacy) as Partial<Prefs>;
      return {
        ...fallback,
        recents: old.recents ?? [],
        preferredFolders: old.preferredFolders ?? [],
        scanSimilar: old.scanSimilar ?? true,
      };
    }
    const p = JSON.parse(raw) as Partial<Prefs>;
    // Keep rules added in newer versions even if the stored list predates them.
    const stored = (p.rules ?? []).filter((r) => DEFAULT_RULES.some((d) => d.id === r.id));
    const missing = DEFAULT_RULES.filter((d) => !stored.some((r) => r.id === d.id));
    return {
      recents: p.recents ?? [],
      preferredFolders: p.preferredFolders ?? [],
      rules: [...stored, ...missing],
      scanSimilar: p.scanSimilar ?? true,
      rename: { ...DEFAULT_RENAME, ...p.rename },
      quarantineDays: p.quarantineDays ?? null,
      facesVideos: p.facesVideos ?? true,
    };
  } catch {
    return fallback;
  }
}

function savePrefs(prefs: Prefs) {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
  } catch {
    // Preferences are a convenience; losing them is fine.
  }
}

interface State {
  page: Page;
  caps: Capabilities | null;
  scan: ScanRun | null;
  session: Session | null;
  /** Paths marked for quarantine. */
  selection: Set<string>;
  /** The recommended file to keep in each group, per the current rules. */
  keepers: Set<string>;
  prefs: Prefs;
  toast: Toast | null;
  /** Folder prepared for renaming. */
  renameSummary: RenameSummary | null;
  renameJob: RenameJob | null;
  /** Bumped when files moved (rename applied or undone) so previews reload. */
  renameVersion: number;
  facesJob: FacesJob | null;
  /** Bumped when a face search finishes so the people list reloads. */
  facesVersion: number;

  searchJob: SearchJob | null;
  /** Bumped when indexing finishes so the search page reloads its status. */
  searchVersion: number;
  setSearchJob: (job: SearchJob | null) => void;
  updateSearchJob: (patch: Partial<SearchJob>) => void;
  searchChanged: () => void;

  setFacesJob: (job: FacesJob | null) => void;
  updateFacesJob: (patch: Partial<FacesJob>) => void;
  facesChanged: () => void;

  setPage: (page: Page) => void;
  setRenameSummary: (summary: RenameSummary | null) => void;
  setRenameJob: (job: RenameJob | null) => void;
  updateRenameJob: (patch: Partial<RenameJob>) => void;
  /** Files moved on disk: reload what shows paths. */
  filesMoved: () => void;
  loadCaps: () => Promise<void>;
  setScan: (scan: ScanRun | null) => void;
  updateScan: (patch: Partial<ScanRun>) => void;
  loadSession: () => Promise<void>;
  setSelection: (paths: Iterable<string>) => void;
  toggleSelected: (path: string) => void;
  refreshKeepers: () => Promise<void>;
  updatePrefs: (patch: Partial<Prefs>) => void;
  addRecent: (root: string) => void;
  showToast: (toast: Toast | null) => void;
}

export const useStore = create<State>((set, get) => ({
  page: "home",
  caps: null,
  scan: null,
  session: null,
  selection: new Set(),
  keepers: new Set(),
  prefs: loadPrefs(),
  toast: null,
  renameSummary: null,
  renameJob: null,
  renameVersion: 0,
  facesJob: null,
  facesVersion: 0,

  searchJob: null,
  searchVersion: 0,
  setSearchJob: (searchJob) => set({ searchJob }),
  updateSearchJob: (patch) => {
    const job = get().searchJob;
    if (job) set({ searchJob: { ...job, ...patch } });
  },
  searchChanged: () => set({ searchVersion: get().searchVersion + 1 }),

  setFacesJob: (facesJob) => set({ facesJob }),
  updateFacesJob: (patch) => {
    const job = get().facesJob;
    if (job) set({ facesJob: { ...job, ...patch } });
  },
  facesChanged: () => set({ facesVersion: get().facesVersion + 1 }),
  setPage: (page) => set({ page }),
  setRenameSummary: (renameSummary) => set({ renameSummary }),
  setRenameJob: (renameJob) => set({ renameJob }),
  updateRenameJob: (patch) => {
    const job = get().renameJob;
    if (job) set({ renameJob: { ...job, ...patch } });
  },
  filesMoved: () => {
    set({ renameVersion: get().renameVersion + 1, facesVersion: get().facesVersion + 1 });
    void get().loadSession();
  },
  loadCaps: async () => set({ caps: await api.capabilities() }),
  setScan: (scan) => set({ scan }),
  updateScan: (patch) => {
    const scan = get().scan;
    if (scan) set({ scan: { ...scan, ...patch } });
  },

  loadSession: async () => {
    const session = await api.getSession();
    const present = new Set(session?.groups.flatMap((g) => g.files.map((f) => f.path)) ?? []);
    set({
      session,
      selection: new Set([...get().selection].filter((p) => present.has(p))),
    });
    await get().refreshKeepers();
  },

  setSelection: (paths) => set({ selection: new Set(paths) }),
  toggleSelected: (path) => {
    const selection = new Set(get().selection);
    if (selection.has(path)) selection.delete(path);
    else selection.add(path);
    set({ selection });
  },

  refreshKeepers: async () => {
    const { prefs, session } = get();
    if (!session) {
      set({ keepers: new Set() });
      return;
    }
    const paths = await api.keepers(toBackendRules(prefs.rules, prefs.preferredFolders));
    set({ keepers: new Set(paths) });
  },

  updatePrefs: (patch) => {
    const prefs = { ...get().prefs, ...patch };
    savePrefs(prefs);
    set({ prefs });
    if (patch.rules || patch.preferredFolders) void get().refreshKeepers();
  },

  addRecent: (root) => {
    const recents = [root, ...get().prefs.recents.filter((r) => r.toLowerCase() !== root.toLowerCase())];
    get().updatePrefs({ recents: recents.slice(0, MAX_RECENTS) });
  },

  showToast: (toast) => set({ toast }),
}));
