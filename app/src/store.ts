import { create } from "zustand";
import { api, type Progress, type Session } from "./lib/api";
import { DEFAULT_RULES, type RuleSetting, toBackendRules } from "./lib/rules";

export type Page = "home" | "scan" | "duplicates" | "rename" | "people" | "history" | "settings";

export interface ScanRun {
  root: string;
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
}

export interface Toast {
  kind: "ok" | "warn" | "error";
  text: string;
}

const PREFS_KEY = "dupper.prefs.v1";
const MAX_RECENTS = 6;

function loadPrefs(): Prefs {
  const fallback: Prefs = { recents: [], preferredFolders: [], rules: DEFAULT_RULES };
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (!raw) return fallback;
    const p = JSON.parse(raw) as Partial<Prefs>;
    // Keep rules added in newer versions even if the stored list predates them.
    const stored = (p.rules ?? []).filter((r) => DEFAULT_RULES.some((d) => d.id === r.id));
    const missing = DEFAULT_RULES.filter((d) => !stored.some((r) => r.id === d.id));
    return {
      recents: p.recents ?? [],
      preferredFolders: p.preferredFolders ?? [],
      rules: [...stored, ...missing],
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
  scan: ScanRun | null;
  session: Session | null;
  /** Paths marked for quarantine. */
  selection: Set<string>;
  /** Paths the current rules would delete; their complement is the suggested keeper. */
  suggested: Set<string>;
  prefs: Prefs;
  toast: Toast | null;

  setPage: (page: Page) => void;
  setScan: (scan: ScanRun | null) => void;
  updateScan: (patch: Partial<ScanRun>) => void;
  loadSession: () => Promise<void>;
  setSelection: (paths: Iterable<string>) => void;
  toggleSelected: (path: string) => void;
  refreshSuggestions: () => Promise<void>;
  updatePrefs: (patch: Partial<Prefs>) => void;
  addRecent: (root: string) => void;
  showToast: (toast: Toast | null) => void;
}

export const useStore = create<State>((set, get) => ({
  page: "home",
  scan: null,
  session: null,
  selection: new Set(),
  suggested: new Set(),
  prefs: loadPrefs(),
  toast: null,

  setPage: (page) => set({ page }),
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
    await get().refreshSuggestions();
  },

  setSelection: (paths) => set({ selection: new Set(paths) }),
  toggleSelected: (path) => {
    const selection = new Set(get().selection);
    if (selection.has(path)) selection.delete(path);
    else selection.add(path);
    set({ selection });
  },

  refreshSuggestions: async () => {
    const { prefs, session } = get();
    if (!session) {
      set({ suggested: new Set() });
      return;
    }
    const paths = await api.autoSelect(toBackendRules(prefs.rules, prefs.preferredFolders));
    set({ suggested: new Set(paths) });
  },

  updatePrefs: (patch) => {
    const prefs = { ...get().prefs, ...patch };
    savePrefs(prefs);
    set({ prefs });
    if (patch.rules || patch.preferredFolders) void get().refreshSuggestions();
  },

  addRecent: (root) => {
    const recents = [root, ...get().prefs.recents.filter((r) => r.toLowerCase() !== root.toLowerCase())];
    get().updatePrefs({ recents: recents.slice(0, MAX_RECENTS) });
  },

  showToast: (toast) => set({ toast }),
}));
