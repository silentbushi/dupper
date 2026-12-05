import { open } from "@tauri-apps/plugin-dialog";
import { ChevronDown, ChevronUp, GripVertical, Plus, X } from "lucide-react";
import type { ReactNode } from "react";
import { RULE_INFO, type RuleSetting } from "../lib/rules";

/** Auto-selection rules in priority order, each movable and switchable. */
export function RulesList({
  rules,
  folders,
  onChange,
}: {
  rules: RuleSetting[];
  /** Preferred folders: the folder rule does nothing without them. */
  folders: string[];
  onChange: (rules: RuleSetting[]) => void;
}) {
  const move = (i: number, dir: -1 | 1) => {
    const j = i + dir;
    if (j < 0 || j >= rules.length) return;
    const next = rules.slice();
    [next[i], next[j]] = [next[j], next[i]];
    onChange(next);
  };
  const toggle = (i: number) => onChange(rules.map((r, k) => (k === i ? { ...r, enabled: !r.enabled } : r)));

  let n = 0;
  return (
    <ol className="flex flex-col gap-1.5">
      {rules.map((r, i) => {
        const info = RULE_INFO[r.id];
        const on = r.enabled && info.available;
        if (on) n++;
        return (
          <li
            key={r.id}
            className={`flex items-center gap-3 rounded-lg border px-3 py-2.5 ${
              on ? "border-line-2 bg-panel-2" : "border-dashed border-line-2"
            }`}
          >
            <GripVertical size={16} className="shrink-0 text-[#5a646c]" />
            <span
              className={`flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-md text-[11px] font-bold ${
                on ? "bg-accent-soft text-accent-hover" : "bg-[#1f262b] text-dim"
              }`}
            >
              {on ? n : "–"}
            </span>
            <div className="flex min-w-0 grow flex-col">
              <span className={`font-medium ${on ? "" : "text-dim"}`}>{info.title}</span>
              <span className="text-xs text-dim">
                {r.id === "preferred" && folders.length === 0 ? "Agrega una carpeta preferida para activarla" : info.description}
              </span>
            </div>
            <IconButton label="Subir prioridad" onClick={() => move(i, -1)}>
              <ChevronUp size={16} />
            </IconButton>
            <IconButton label="Bajar prioridad" onClick={() => move(i, 1)}>
              <ChevronDown size={16} />
            </IconButton>
            <Switch checked={on} disabled={!info.available} label={`Activar ${info.title}`} onChange={() => toggle(i)} />
          </li>
        );
      })}
    </ol>
  );
}

/** Folders whose copies win under the "preferred folder" rule. */
export function PreferredFolders({ folders, onChange }: { folders: string[]; onChange: (folders: string[]) => void }) {
  const add = async () => {
    const picked = await open({ directory: true, title: "Carpeta preferida" });
    if (typeof picked === "string" && !folders.includes(picked)) onChange([...folders, picked]);
  };
  return (
    <div className="flex flex-col gap-2">
      {folders.map((f) => (
        <div key={f} className="flex items-center gap-2 rounded-lg border border-line bg-input px-3 py-1.5">
          <span className="grow truncate font-mono text-xs" title={f}>
            {f}
          </span>
          <IconButton label={`Quitar ${f}`} onClick={() => onChange(folders.filter((x) => x !== f))}>
            <X size={14} />
          </IconButton>
        </div>
      ))}
      <button className="btn btn-ghost h-8 self-start text-xs" onClick={() => void add()}>
        <Plus size={14} /> Agregar carpeta
      </button>
    </div>
  );
}

export function Switch({
  checked,
  onChange,
  label,
  disabled = false,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
  disabled?: boolean;
}) {
  return (
    <button
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative h-5 w-[34px] shrink-0 cursor-pointer rounded-full disabled:cursor-not-allowed disabled:opacity-40 ${
        checked ? "bg-accent" : "bg-[#2e363c]"
      }`}
    >
      <span
        className={`absolute top-[3px] h-3.5 w-3.5 rounded-full transition-all ${
          checked ? "left-[17px] bg-accent-ink" : "left-[3px] bg-muted"
        }`}
      />
    </button>
  );
}

export function IconButton({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return (
    <button
      aria-label={label}
      onClick={onClick}
      className="inline-flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted hover:bg-control-hover hover:text-fg"
    >
      {children}
    </button>
  );
}
