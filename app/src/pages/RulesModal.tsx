import { open } from "@tauri-apps/plugin-dialog";
import { AlertTriangle, ChevronDown, ChevronUp, GripVertical, Plus, X } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { Modal } from "../components/Modal";
import { api } from "../lib/api";
import { formatBytes, formatCount } from "../lib/format";
import { DEFAULT_RULES, RULE_INFO, type RuleSetting, toBackendRules } from "../lib/rules";
import { useStore } from "../store";

export function RulesModal({ onClose }: { onClose: () => void }) {
  const prefs = useStore((s) => s.prefs);
  const session = useStore((s) => s.session);
  const updatePrefs = useStore((s) => s.updatePrefs);
  const setSelection = useStore((s) => s.setSelection);
  const [rules, setRules] = useState<RuleSetting[]>(prefs.rules);
  const [folders, setFolders] = useState<string[]>(prefs.preferredFolders);
  const [preview, setPreview] = useState<string[]>([]);
  const similarCount = session?.summary.similar_groups ?? 0;

  useEffect(() => {
    let stale = false;
    void api.autoSelect(toBackendRules(rules, folders)).then((paths) => !stale && setPreview(paths));
    return () => {
      stale = true;
    };
  }, [rules, folders]);

  const previewBytes = useMemo(() => {
    const sizes = new Map<string, number>();
    session?.groups.forEach((g) => g.files.forEach((f) => sizes.set(f.path, f.size)));
    return preview.reduce((sum, p) => sum + (sizes.get(p) ?? 0), 0);
  }, [preview, session]);

  const move = (i: number, dir: -1 | 1) => {
    const j = i + dir;
    if (j < 0 || j >= rules.length) return;
    const next = rules.slice();
    [next[i], next[j]] = [next[j], next[i]];
    setRules(next);
  };
  const toggle = (i: number) => setRules(rules.map((r, k) => (k === i ? { ...r, enabled: !r.enabled } : r)));
  const addFolder = async () => {
    const picked = await open({ directory: true, title: "Carpeta preferida" });
    if (typeof picked === "string" && !folders.includes(picked)) setFolders([...folders, picked]);
  };
  const apply = () => {
    updatePrefs({ rules, preferredFolders: folders });
    setSelection(preview);
    onClose();
  };

  let n = 0;
  return (
    <Modal
      title="Reglas de auto-selección"
      description="En cada grupo se conserva el archivo que gane según este orden; el resto se marca para borrar."
      onClose={onClose}
      width={640}
      footer={
        <>
          <button className="btn btn-ghost mr-auto" onClick={() => setRules(DEFAULT_RULES)}>
            Restablecer orden
          </button>
          <button className="btn" onClick={onClose}>
            Cancelar
          </button>
          <button className="btn btn-primary" onClick={apply} disabled={preview.length === 0}>
            Marcar {formatCount(preview.length)} archivos
          </button>
        </>
      }
    >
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
                  {r.id === "preferred" && folders.length === 0 ? "Agrega una carpeta abajo para activarla" : info.description}
                </span>
              </div>
              <IconButton label="Subir prioridad" onClick={() => move(i, -1)}>
                <ChevronUp size={16} />
              </IconButton>
              <IconButton label="Bajar prioridad" onClick={() => move(i, 1)}>
                <ChevronDown size={16} />
              </IconButton>
              <button
                role="switch"
                aria-checked={on}
                aria-label={`Activar ${info.title}`}
                disabled={!info.available}
                onClick={() => toggle(i)}
                className={`relative h-5 w-[34px] shrink-0 cursor-pointer rounded-full disabled:cursor-not-allowed disabled:opacity-40 ${
                  on ? "bg-accent" : "bg-[#2e363c]"
                }`}
              >
                <span
                  className={`absolute top-[3px] h-3.5 w-3.5 rounded-full transition-all ${
                    on ? "left-[17px] bg-accent-ink" : "left-[3px] bg-muted"
                  }`}
                />
              </button>
            </li>
          );
        })}
      </ol>

      <div className="mt-4 flex flex-col gap-2">
        <span className="label">Carpetas preferidas</span>
        {folders.map((f) => (
          <div key={f} className="flex items-center gap-2 rounded-lg border border-line bg-input px-3 py-1.5">
            <span className="grow truncate font-mono text-xs" title={f}>
              {f}
            </span>
            <IconButton label={`Quitar ${f}`} onClick={() => setFolders(folders.filter((x) => x !== f))}>
              <X size={14} />
            </IconButton>
          </div>
        ))}
        <button className="btn btn-ghost h-8 self-start text-xs" onClick={() => void addFolder()}>
          <Plus size={14} /> Agregar carpeta
        </button>
      </div>

      <div className="mt-4 flex flex-col gap-2.5 rounded-lg border border-line bg-input p-3.5">
        <span className="label">Vista previa (simulación, no se borra nada)</span>
        <div className="grid grid-cols-2 gap-3">
          <div className="flex flex-col">
            <span className="text-[11px] text-dim">Archivos a marcar</span>
            <span className="text-lg font-semibold">{formatCount(preview.length)}</span>
          </div>
          <div className="flex flex-col">
            <span className="text-[11px] text-dim">Espacio a liberar</span>
            <span className="text-lg font-semibold text-accent">{formatBytes(previewBytes)}</span>
          </div>
        </div>
      </div>

      <div className="mt-3 flex gap-2.5 rounded-lg border border-warn-line bg-warn-bg p-3 text-warn-fg">
        <AlertTriangle size={16} className="mt-px shrink-0 text-warn" />
        <div className="flex flex-col gap-1 text-xs">
          <span className="font-semibold">Solo duplicados exactos</span>
          <span>
            Las copias son idénticas byte a byte, así que conservar cualquiera no pierde información.
            {similarCount > 0 &&
              ` Los ${formatCount(similarCount)} grupos de videos similares no se tocan: revísalos uno por uno (el orden de estas reglas decide cuál se recomienda conservar).`}
          </span>
        </div>
      </div>
    </Modal>
  );
}

function IconButton({ label, onClick, children }: { label: string; onClick: () => void; children: React.ReactNode }) {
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
