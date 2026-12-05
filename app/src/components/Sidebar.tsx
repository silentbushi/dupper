import { Copy, History, Home, PenLine, ScanSearch, Search, SlidersHorizontal, Users, X, type LucideIcon } from "lucide-react";
import { api } from "../lib/api";
import { STAGE_LABEL, stageFraction } from "../lib/stages";
import { type Page, useStore } from "../store";
import { Logo } from "./Logo";

const NAV: { page: Page; label: string; icon: LucideIcon }[] = [
  { page: "home", label: "Inicio", icon: Home },
  { page: "scan", label: "Escanear", icon: Search },
  { page: "duplicates", label: "Duplicados", icon: Copy },
  { page: "rename", label: "Renombrar", icon: PenLine },
  { page: "people", label: "Personas", icon: Users },
  { page: "search", label: "Buscar", icon: ScanSearch },
  { page: "history", label: "Historial", icon: History },
  { page: "settings", label: "Ajustes", icon: SlidersHorizontal },
];

export function Sidebar() {
  const page = useStore((s) => s.page);
  const setPage = useStore((s) => s.setPage);
  const groups = useStore((s) => s.session?.summary.duplicate_groups ?? 0);

  return (
    <nav
      aria-label="Navegación principal"
      className="flex w-[232px] shrink-0 flex-col gap-1 border-r border-[#1f252a] bg-sidebar px-3 py-4"
    >
      <div className="flex items-center gap-2.5 px-2 pt-1 pb-5">
        <Logo />
        <span className="text-base font-bold tracking-tight">Dupper</span>
      </div>
      {NAV.map(({ page: p, label, icon: Icon }) => {
        const active = p === page;
        return (
          <button
            key={p}
            onClick={() => setPage(p)}
            className={`flex h-9 cursor-pointer items-center gap-2.5 rounded-lg px-2.5 text-left text-[13px] font-medium ${
              active ? "bg-accent-soft text-fg" : "text-muted hover:bg-control hover:text-fg"
            }`}
          >
            <Icon size={16} strokeWidth={1.75} className={active ? "text-accent" : ""} />
            {label}
            {p === "duplicates" && groups > 0 && (
              <span className="ml-auto rounded-full bg-[#1f262b] px-[7px] py-px text-[11px] font-semibold text-muted">
                {groups}
              </span>
            )}
          </button>
        );
      })}
      <div className="grow" />
      <ScanTask />
      <RenameTask />
      <FacesTask />
      <SearchTask />
      <div className="flex items-center gap-2 rounded-lg px-2.5 py-2 text-[11px] text-dim">
        <span className="h-1.5 w-1.5 rounded-full bg-ok" />
        <span>Fase 7 · NAS y teléfono</span>
        <span className="ml-auto">v0.7</span>
      </div>
    </nav>
  );
}

function SearchTask() {
  const job = useStore((s) => s.searchJob);
  const setPage = useStore((s) => s.setPage);
  if (!job) return null;
  const p = job.progress;
  const fraction = p && p.total > 0 ? Math.min(1, p.done / p.total) : null;

  return (
    <div className="mb-2 flex flex-col gap-2 rounded-lg border border-line bg-panel p-3">
      <div className="flex items-center gap-2">
        <span className="h-2 w-2 rounded-full bg-accent shadow-[0_0_0_3px_rgba(45,212,191,0.18)]" />
        <button onClick={() => setPage("search")} className="cursor-pointer text-xs font-semibold hover:text-accent">
          {p?.step === "models" ? "Descargando modelo" : "Preparando búsqueda"}
        </button>
        {fraction !== null && (
          <span className="ml-auto font-mono text-[11px] text-muted">{Math.round(fraction * 100)}%</span>
        )}
      </div>
      <div className="h-1 overflow-hidden rounded-sm bg-line">
        <div
          className={`h-1 rounded-sm bg-accent ${fraction === null ? "w-1/3 animate-pulse" : ""}`}
          style={fraction === null ? undefined : { width: `${fraction * 100}%` }}
        />
      </div>
      {job.root && <span className="truncate font-mono text-[11px] text-dim">{job.root}</span>}
    </div>
  );
}

function FacesTask() {
  const job = useStore((s) => s.facesJob);
  const setPage = useStore((s) => s.setPage);
  if (!job) return null;
  const p = job.progress;
  const fraction = p && p.total > 0 ? Math.min(1, p.done / p.total) : null;

  return (
    <div className="mb-2 flex flex-col gap-2 rounded-lg border border-line bg-panel p-3">
      <div className="flex items-center gap-2">
        <span className="h-2 w-2 rounded-full bg-accent shadow-[0_0_0_3px_rgba(45,212,191,0.18)]" />
        <button onClick={() => setPage("people")} className="cursor-pointer text-xs font-semibold hover:text-accent">
          {p?.step === "models" ? "Descargando modelos" : "Buscando caras"}
        </button>
        {fraction !== null && (
          <span className="ml-auto font-mono text-[11px] text-muted">{Math.round(fraction * 100)}%</span>
        )}
      </div>
      <div className="h-1 overflow-hidden rounded-sm bg-line">
        <div
          className={`h-1 rounded-sm bg-accent ${fraction === null ? "w-1/3 animate-pulse" : ""}`}
          style={fraction === null ? undefined : { width: `${fraction * 100}%` }}
        />
      </div>
      {job.root && <span className="truncate font-mono text-[11px] text-dim">{job.root}</span>}
    </div>
  );
}

function RenameTask() {
  const job = useStore((s) => s.renameJob);
  const setPage = useStore((s) => s.setPage);
  if (!job) return null;
  const p = job.progress;
  const fraction = p && p.total > 0 ? Math.min(1, p.done / p.total) : null;

  return (
    <div className="mb-2 flex flex-col gap-2 rounded-lg border border-line bg-panel p-3">
      <div className="flex items-center gap-2">
        <span className="h-2 w-2 rounded-full bg-accent shadow-[0_0_0_3px_rgba(45,212,191,0.18)]" />
        <button onClick={() => setPage("rename")} className="cursor-pointer text-xs font-semibold hover:text-accent">
          {job.kind === "apply" ? "Renombrando" : "Leyendo fechas"}
        </button>
        {fraction !== null && (
          <span className="ml-auto font-mono text-[11px] text-muted">{Math.round(fraction * 100)}%</span>
        )}
      </div>
      <div className="h-1 overflow-hidden rounded-sm bg-line">
        <div
          className={`h-1 rounded-sm bg-accent ${fraction === null ? "w-1/3 animate-pulse" : ""}`}
          style={fraction === null ? undefined : { width: `${fraction * 100}%` }}
        />
      </div>
      <span className="truncate font-mono text-[11px] text-dim">{job.root}</span>
    </div>
  );
}

function ScanTask() {
  const scan = useStore((s) => s.scan);
  const setPage = useStore((s) => s.setPage);
  if (!scan || scan.status !== "running") return null;
  const fraction = stageFraction(scan.progress);
  const stage = scan.progress?.stage ?? "listing";

  return (
    <div className="mb-2 flex flex-col gap-2 rounded-lg border border-line bg-panel p-3">
      <div className="flex items-center gap-2">
        <span className="h-2 w-2 rounded-full bg-accent shadow-[0_0_0_3px_rgba(45,212,191,0.18)]" />
        <button onClick={() => setPage("scan")} className="cursor-pointer text-xs font-semibold hover:text-accent">
          Escaneando
        </button>
        {fraction !== null && (
          <span className="ml-auto font-mono text-[11px] text-muted">{Math.round(fraction * 100)}%</span>
        )}
      </div>
      <div className="truncate font-mono text-[11px] text-muted" title={scan.root}>
        {STAGE_LABEL[stage]}
      </div>
      <div className="h-1 overflow-hidden rounded-sm bg-line">
        <div
          className={`h-1 rounded-sm bg-accent ${fraction === null ? "w-1/3 animate-pulse" : ""}`}
          style={fraction === null ? undefined : { width: `${fraction * 100}%` }}
        />
      </div>
      <div className="flex items-center justify-between gap-2">
        <span className="truncate font-mono text-[11px] text-dim">{scan.root}</span>
        <button
          aria-label="Cancelar escaneo"
          onClick={() => void api.cancelScan()}
          className="inline-flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-md border border-line-2 bg-control hover:bg-control-hover"
        >
          <X size={14} />
        </button>
      </div>
    </div>
  );
}
