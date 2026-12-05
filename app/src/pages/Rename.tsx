import { open } from "@tauri-apps/plugin-dialog";
import { AlertTriangle, Check, Folder, Loader2, Play, Undo2, X } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { Modal } from "../components/Modal";
import {
  api,
  type DateSource,
  type Operation,
  type RenameFilter,
  type RenameOptions,
  type RenamePreview,
  type RenameRow,
  type RenameSummary,
} from "../lib/api";
import { formatCount, formatDuration } from "../lib/format";
import { type RenameJob, useStore } from "../store";

/** Rows fetched per preview; the totals always cover every file. */
const ROWS = 200;

const PALETTE = [
  { token: "{fecha:%Y-%m-%d_%H%M%S}", label: "{fecha}", match: /^\{fecha/ },
  { token: "{camara}", label: "{cámara}", match: /^\{c[aá]mara/ },
  { token: "{secuencia:03}", label: "{secuencia:03}", match: /^\{secuencia/ },
  { token: "{original}", label: "{original}", match: /^\{original/ },
];

const DATE_FORMATS = [
  { fmt: "%Y-%m-%d_%H%M%S", example: "2023-07-14_182205" },
  { fmt: "%Y%m%d_%H%M%S", example: "20230714_182205" },
  { fmt: "%Y-%m-%d %H.%M.%S", example: "2023-07-14 18.22.05" },
  { fmt: "%Y-%m-%d", example: "2023-07-14" },
];

const FOLDER_PRESETS = [
  { tpl: "{fecha:%Y}/{fecha:%m}", example: "2023\\07" },
  { tpl: "{fecha:%Y}/{fecha:%Y-%m}", example: "2023\\2023-07" },
  { tpl: "{fecha:%Y}", example: "2023" },
  { tpl: "{camara}/{fecha:%Y}", example: "Pixel-7\\2023" },
];

const SOURCE_LABEL: Record<DateSource, string> = {
  exif: "EXIF",
  quick_time: "QuickTime",
  name: "Nombre",
  modified: "Fecha mod.",
};

const TOKEN = /\{[^{}]*\}/g;
const DATE_TOKEN = /\{fecha(?::[^}]*)?\}/g;

/** Tokens of a template made only of tokens joined by "_", or null if it has other text. */
function chipsOf(template: string): string[] | null {
  if (template === "") return [];
  const tokens = template.match(TOKEN) ?? [];
  return tokens.length > 0 && tokens.join("_") === template ? tokens : null;
}

function sameFolder(a: string, b: string) {
  const norm = (p: string) => p.replace(/[\\/]+$/, "").toLowerCase();
  return norm(a) === norm(b);
}

export function Rename() {
  const summary = useStore((s) => s.renameSummary);
  const job = useStore((s) => s.renameJob);
  const [choosing, setChoosing] = useState(false);

  const preparing = job?.kind === "prepare";
  const showSetup = !summary || choosing || preparing;

  return (
    <div className="flex max-w-[1240px] flex-col gap-5 px-9 pt-7 pb-10">
      {showSetup ? (
        <>
          <header className="flex flex-col gap-1">
            <h1 className="text-[22px] font-semibold tracking-tight">Renombrar y organizar</h1>
            <p className="text-muted">
              Pon nombre a fotos y videos con su fecha de captura y cámara, y ordénalos en carpetas. Verás el resultado
              antes de aplicar y podrás deshacerlo.
            </p>
          </header>
          <Setup job={job} onCancel={summary && choosing ? () => setChoosing(false) : undefined} onStarted={() => setChoosing(false)} />
        </>
      ) : (
        <Editor summary={summary} job={job} onChangeFolder={() => setChoosing(true)} />
      )}
    </div>
  );
}

function Setup({ job, onCancel, onStarted }: { job: RenameJob | null; onCancel?: () => void; onStarted: () => void }) {
  const recents = useStore((s) => s.prefs.recents);
  const addRecent = useStore((s) => s.addRecent);
  const setRenameJob = useStore((s) => s.setRenameJob);
  const showToast = useStore((s) => s.showToast);
  const ffmpeg = useStore((s) => s.caps?.ffmpeg ?? false);
  const [root, setRoot] = useState(job?.root ?? recents[0] ?? "");
  const [images, setImages] = useState(true);
  const [videos, setVideos] = useState(true);
  const [exists, setExists] = useState<boolean | null>(null);
  const preparing = job?.kind === "prepare";

  useEffect(() => {
    if (!root.trim()) {
      setExists(null);
      return;
    }
    const t = setTimeout(() => void api.checkFolder(root.trim()).then((i) => setExists(i.exists)), 250);
    return () => clearTimeout(t);
  }, [root]);

  const browse = async () => {
    const picked = await open({ directory: true, title: "Elige la carpeta a renombrar" });
    if (typeof picked === "string") setRoot(picked);
  };

  const start = async () => {
    const folder = root.trim();
    try {
      await api.renamePrepare(folder, images, videos);
      setRenameJob({ kind: "prepare", root: folder, progress: null, startedAt: Date.now() });
      addRecent(folder);
      onStarted();
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
  };

  return (
    <div className="flex flex-wrap items-start gap-4">
      <form
        className="card flex min-w-0 flex-[1_1_380px] flex-col gap-[22px] p-5"
        onSubmit={(e) => {
          e.preventDefault();
          if (!preparing && exists && (images || videos)) void start();
        }}
      >
        <div className="flex flex-col gap-2">
          <label htmlFor="rename-root" className="label">
            Carpeta
          </label>
          <div className="flex gap-2">
            <input
              id="rename-root"
              className="input"
              value={root}
              placeholder="Z:\  o  \\NAS\Fotos"
              spellCheck={false}
              disabled={preparing}
              onChange={(e) => setRoot(e.target.value)}
            />
            <button type="button" className="btn h-10" disabled={preparing} onClick={() => void browse()}>
              <Folder size={16} /> Examinar
            </button>
          </div>
          {recents.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-xs text-dim">Recientes:</span>
              {recents.map((r) => (
                <button
                  key={r}
                  type="button"
                  disabled={preparing}
                  onClick={() => setRoot(r)}
                  className="btn btn-ghost h-[26px] border-line-2 px-2 font-mono text-xs font-normal"
                >
                  {r}
                </button>
              ))}
            </div>
          )}
          {exists === false && (
            <p className="flex items-center gap-1.5 text-xs text-warn">
              <span className="h-[7px] w-[7px] rounded-full bg-warn" /> No se encuentra la carpeta o no hay acceso
            </p>
          )}
        </div>

        <fieldset className="flex flex-col gap-2" disabled={preparing}>
          <legend className="label mb-2">Tipos de archivo</legend>
          <div className="grid grid-cols-2 gap-2">
            <Check2 checked={images} onChange={setImages} label="Fotos" hint="Fecha EXIF" />
            <Check2 checked={videos} onChange={setVideos} label="Videos" hint={ffmpeg ? "Fecha QuickTime" : "Sin FFmpeg"} />
          </div>
          <p className="text-xs text-dim">
            Se lee solo el inicio de cada foto y los metadatos de cada video. No se modifica nada hasta que pulses
            “Aplicar”.
          </p>
        </fieldset>

        <div className="flex gap-2">
          <button
            type="submit"
            className="btn btn-primary h-11 grow text-sm"
            disabled={preparing || !exists || !(images || videos)}
          >
            <Play size={16} /> Analizar carpeta
          </button>
          {onCancel && (
            <button type="button" className="btn h-11" onClick={onCancel}>
              Volver
            </button>
          )}
        </div>
      </form>

      <section className="card flex min-h-[260px] min-w-0 flex-[1.4_1_460px] flex-col justify-center gap-4 p-5">
        {job?.kind === "prepare" ? (
          <JobProgress job={job} />
        ) : (
          <div className="flex flex-col items-center gap-2 text-center">
            <span className="label">Cómo funciona</span>
            <p className="max-w-md text-muted">
              Primero se lee la fecha de cada archivo (EXIF, QuickTime, el nombre o la fecha de modificación). Después
              eliges la plantilla y ves cada nombre nuevo al instante.
            </p>
          </div>
        )}
      </section>
    </div>
  );
}

const STEP_LABEL: Record<NonNullable<RenameJob["progress"]>["step"], string> = {
  listing: "Listando archivos",
  metadata: "Leyendo fechas y cámaras",
  folders: "Leyendo carpetas",
  applying: "Renombrando",
};

function JobProgress({ job }: { job: RenameJob }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const p = job.progress;
  const fraction = p && p.total > 0 ? Math.min(1, p.done / p.total) : null;
  const step = p?.step ?? (job.kind === "apply" ? "applying" : "listing");

  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center gap-3">
        <Loader2 size={16} className="animate-spin text-accent" />
        <div className="flex grow flex-col">
          <span className="font-medium">{STEP_LABEL[step]}</span>
          <span className="truncate font-mono text-xs text-dim">{job.root}</span>
        </div>
        <span className="font-mono text-xs text-muted">
          {p ? (p.total > 0 ? `${formatCount(p.done)} / ${formatCount(p.total)}` : formatCount(p.done)) : ""}
        </span>
        <button className="btn h-8 text-xs" onClick={() => void api.renameCancel()}>
          <X size={14} /> Cancelar
        </button>
      </div>
      <div className="h-1 overflow-hidden rounded-sm bg-line">
        <div
          className={`h-1 rounded-sm bg-accent ${fraction === null ? "w-1/3 animate-pulse" : ""}`}
          style={fraction === null ? undefined : { width: `${fraction * 100}%` }}
        />
      </div>
      <span className="text-xs text-dim">{formatDuration(Date.now() - job.startedAt)} transcurridos</span>
    </div>
  );
}

function Editor({
  summary,
  job,
  onChangeFolder,
}: {
  summary: RenameSummary;
  job: RenameJob | null;
  onChangeFolder: () => void;
}) {
  const opts = useStore((s) => s.prefs.rename);
  const updatePrefs = useStore((s) => s.updatePrefs);
  const version = useStore((s) => s.renameVersion);
  const showToast = useStore((s) => s.showToast);
  const setRenameJob = useStore((s) => s.setRenameJob);
  const filesMoved = useStore((s) => s.filesMoved);
  const [filter, setFilter] = useState<RenameFilter>("changes");
  const [preview, setPreview] = useState<RenamePreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [ops, setOps] = useState<Operation[]>([]);
  const [undoing, setUndoing] = useState(false);
  const applying = job?.kind === "apply";

  const set = (patch: Partial<RenameOptions>) => updatePrefs({ rename: { ...opts, ...patch } });
  const optsKey = JSON.stringify(opts);

  useEffect(() => {
    if (applying) return;
    let stale = false;
    setLoading(true);
    const t = setTimeout(() => {
      api.renamePreview(JSON.parse(optsKey) as RenameOptions, filter, ROWS).then(
        (p) => {
          if (stale) return;
          setPreview(p);
          setError(null);
          setLoading(false);
        },
        (e) => {
          if (stale) return;
          setError(String(e));
          setLoading(false);
        },
      );
    }, 200);
    return () => {
      stale = true;
      clearTimeout(t);
    };
  }, [optsKey, filter, version, applying, summary]);

  const reloadOps = useCallback(() => {
    void api.listOperations().then(setOps, () => setOps([]));
  }, []);
  useEffect(reloadOps, [reloadOps, version]);
  const lastRename = ops.find((o) => o.kind === "rename" && o.state === "applied" && sameFolder(o.root, summary.root));

  const undo = async (op: Operation) => {
    setUndoing(true);
    try {
      const out = await api.undoOperation(op.id, op.source);
      showToast(
        out.failed.length === 0
          ? { kind: "ok", text: `${formatCount(out.done)} archivos recuperaron su nombre anterior.` }
          : {
              kind: "warn",
              text: `${formatCount(out.done)} restaurados; ${formatCount(out.failed.length)} con error. Primer error: ${out.failed[0].message}`,
            },
      );
      filesMoved();
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
    setUndoing(false);
  };

  const apply = async () => {
    setConfirming(false);
    try {
      await api.renameApply(opts);
      setRenameJob({ kind: "apply", root: summary.root, progress: null, startedAt: Date.now() });
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
  };

  const stats = preview?.stats;
  const moving = error ? 0 : (stats?.moving ?? 0);

  return (
    <>
      <header className="flex flex-wrap items-end justify-between gap-4">
        <div className="flex min-w-0 flex-col gap-1">
          <h1 className="text-[22px] font-semibold tracking-tight">Renombrar y organizar</h1>
          <p className="truncate text-muted">
            <span className="font-mono">{summary.root}</span> · {formatCount(summary.files)} archivos ·{" "}
            <button className="cursor-pointer text-accent hover:text-accent-hover" disabled={applying} onClick={onChangeFolder}>
              Cambiar carpeta
            </button>
          </p>
        </div>
        <div className="flex gap-2">
          <button
            className="btn"
            disabled={!lastRename || undoing || applying}
            title={lastRename ? undefined : "No hay renombrados que deshacer en esta carpeta"}
            onClick={() => lastRename && void undo(lastRename)}
          >
            <Undo2 size={16} /> {undoing ? "Deshaciendo…" : "Deshacer último"}
          </button>
          <button className="btn btn-primary" disabled={moving === 0 || applying || loading} onClick={() => setConfirming(true)}>
            <Check size={16} /> Aplicar a {formatCount(moving)} archivos
          </button>
        </div>
      </header>

      {job?.kind === "apply" && (
        <section className="card p-4">
          <JobProgress job={job} />
        </section>
      )}

      <fieldset disabled={applying} className="flex min-w-0 flex-wrap items-stretch gap-4">
        <TemplateCard opts={opts} set={set} error={error} example={preview?.rows.find((r) => r.status !== "unchanged")} root={summary.root} />
        <OptionsCard opts={opts} set={set} preview={preview} summary={summary} />
      </fieldset>

      <PreviewTable preview={preview} filter={filter} setFilter={setFilter} loading={loading} error={error} />

      {confirming && stats && (
        <Modal
          title={`Renombrar ${formatCount(stats.moving)} archivos`}
          description={
            <>
              Se cambiará el nombre{opts.folder_template ? " y la carpeta" : ""} de {formatCount(stats.moving)} archivos en{" "}
              <span className="font-mono text-fg">{summary.root}</span>. Nada se sobrescribe y puedes deshacerlo desde
              Historial.
            </>
          }
          onClose={() => setConfirming(false)}
          footer={
            <>
              <button className="btn ml-auto" onClick={() => setConfirming(false)}>
                Cancelar
              </button>
              <button className="btn btn-primary" onClick={() => void apply()}>
                <Check size={16} /> Renombrar
              </button>
            </>
          }
        >
          <ul className="flex flex-col gap-1.5 pb-1 text-muted">
            {stats.suffixed > 0 && (
              <li className="text-warn-fg">· {formatCount(stats.suffixed)} reciben un sufijo (_2, _3…) porque su nombre ya estaba ocupado.</li>
            )}
            {stats.from_modified > 0 && !opts.skip_undated && (
              <li className="text-warn-fg">
                · {formatCount(stats.from_modified)} no tienen fecha real: se usará su fecha de modificación (en copias y
                descargas suele ser la fecha de copia).
              </li>
            )}
            {summary.network && <li>· En el NAS puede tardar unos minutos; puedes cancelar y lo hecho se puede deshacer.</li>}
          </ul>
        </Modal>
      )}
    </>
  );
}

function TemplateCard({
  opts,
  set,
  error,
  example,
  root,
}: {
  opts: RenameOptions;
  set: (patch: Partial<RenameOptions>) => void;
  error: string | null;
  example?: RenameRow;
  root: string;
}) {
  const chips = chipsOf(opts.name_template);
  const [asText, setAsText] = useState(chips === null);
  const textMode = asText || chips === null;
  const dateFmt = /\{fecha:([^}]*)\}/.exec(opts.name_template)?.[1] ?? (/\{fecha\}/.test(opts.name_template) ? DATE_FORMATS[0].fmt : null);
  const organize = opts.folder_template !== "";
  const folderPreset = FOLDER_PRESETS.find((p) => p.tpl === opts.folder_template);

  const add = (token: string) => {
    const t = opts.name_template;
    set({ name_template: t === "" ? token : chips && !textMode ? [...chips, token].join("_") : `${t}_${token}` });
  };

  return (
    <section className="card flex min-w-0 flex-[2_1_520px] flex-col gap-4 p-[18px]">
      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between">
          <span className="label">Plantilla de nombre</span>
          <button
            className="cursor-pointer text-xs text-muted hover:text-fg disabled:cursor-not-allowed"
            disabled={chips === null}
            onClick={() => setAsText(!textMode)}
          >
            {textMode ? "Editar con fichas" : "Editar como texto"}
          </button>
        </div>
        {textMode ? (
          <input
            className="input"
            value={opts.name_template}
            spellCheck={false}
            onChange={(e) => set({ name_template: e.target.value })}
            aria-label="Plantilla de nombre"
          />
        ) : (
          <div className="flex min-h-12 flex-wrap items-center gap-1.5 rounded-lg border border-accent bg-input p-[9px]">
            {chips?.map((t, i) => (
              <span key={`${t}-${i}`} className="contents">
                {i > 0 && <span className="font-mono text-dim">_</span>}
                <span className="inline-flex h-7 items-center gap-1 rounded-md border border-[#1f4a45] bg-accent-soft pr-1 pl-2.5 font-mono text-xs font-medium text-accent-hover">
                  {t}
                  <button
                    aria-label={`Quitar ${t}`}
                    className="inline-flex h-5 w-5 cursor-pointer items-center justify-center rounded hover:bg-[#1f3b39]"
                    onClick={() => set({ name_template: chips.filter((_, j) => j !== i).join("_") })}
                  >
                    <X size={12} />
                  </button>
                </span>
              </span>
            ))}
            <span className="font-mono text-dim">.ext</span>
          </div>
        )}
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="mr-1 text-xs text-dim">Insertar:</span>
          {PALETTE.filter((p) => !(opts.name_template.match(TOKEN) ?? []).some((t) => p.match.test(t))).map((p) => (
            <button
              key={p.token}
              className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md border border-dashed border-[#2e363c] px-2.5 font-mono text-xs text-muted hover:border-accent hover:text-accent-hover"
              onClick={() => add(p.token)}
            >
              + {p.label}
            </button>
          ))}
          {dateFmt !== null && (
            <label className="ml-auto flex items-center gap-2 text-xs text-dim">
              Fecha
              <select
                className="h-7 rounded-md border border-line-2 bg-input px-2 font-mono text-xs text-fg"
                value={DATE_FORMATS.some((d) => d.fmt === dateFmt) ? dateFmt : ""}
                onChange={(e) =>
                  e.target.value && set({ name_template: opts.name_template.replace(DATE_TOKEN, `{fecha:${e.target.value}}`) })
                }
              >
                {!DATE_FORMATS.some((d) => d.fmt === dateFmt) && <option value="">personalizado</option>}
                {DATE_FORMATS.map((d) => (
                  <option key={d.fmt} value={d.fmt}>
                    {d.example}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
        {error && <p className="text-xs text-danger">{error}</p>}
      </div>

      <div className="flex flex-col gap-2">
        <label className="flex cursor-pointer items-center gap-2.5 font-medium">
          <input
            type="checkbox"
            className="h-4 w-4 accent-accent"
            checked={organize}
            onChange={(e) => set({ folder_template: e.target.checked ? FOLDER_PRESETS[0].tpl : "" })}
          />
          Organizar en carpetas
          <span className="text-xs font-normal text-dim">dentro de la carpeta elegida</span>
        </label>
        {organize && (
          <div className="flex flex-wrap items-center gap-2">
            <select
              className="h-9 rounded-lg border border-line-2 bg-input px-2 font-mono text-xs text-fg"
              value={folderPreset?.tpl ?? ""}
              onChange={(e) => e.target.value && set({ folder_template: e.target.value })}
            >
              {!folderPreset && <option value="">personalizado</option>}
              {FOLDER_PRESETS.map((p) => (
                <option key={p.tpl} value={p.tpl}>
                  {p.example}
                </option>
              ))}
            </select>
            <input
              className="input h-9 min-w-0 flex-1"
              value={opts.folder_template}
              spellCheck={false}
              onChange={(e) => set({ folder_template: e.target.value })}
              aria-label="Plantilla de carpetas"
            />
          </div>
        )}
      </div>

      <div className="overflow-hidden rounded-lg bg-input px-3 py-2.5 font-mono text-xs text-muted [overflow-wrap:anywhere]">
        Ejemplo:{" "}
        {example ? (
          <span className="text-fg">
            <span className="text-dim">
              {root.replace(/[\\/]+$/, "")}\{example.new_dir}
            </span>
            {example.new_name}
          </span>
        ) : (
          <span>—</span>
        )}
      </div>
    </section>
  );
}

function OptionsCard({
  opts,
  set,
  preview,
  summary,
}: {
  opts: RenameOptions;
  set: (patch: Partial<RenameOptions>) => void;
  preview: RenamePreview | null;
  summary: RenameSummary;
}) {
  const s = preview?.stats;
  const sources: [string, number | undefined][] = [
    ["EXIF", s?.from_exif],
    ["QuickTime", s?.from_quicktime],
    ["Nombre", s?.from_name],
    ["Fecha mod.", s?.from_modified],
  ];

  return (
    <section className="card flex min-w-0 flex-[1_1_300px] flex-col gap-4 p-[18px]">
      <div className="flex flex-col gap-2">
        <span className="label">Fuente de la fecha (en orden)</span>
        <div className="flex flex-wrap items-center gap-1.5 text-xs">
          {sources.map(([label, n], i) => (
            <span key={label} className="contents">
              {i > 0 && <span className="text-dim">→</span>}
              <span className="rounded bg-[#1f262b] px-1.5 py-0.5 text-[11px] font-semibold text-muted">
                {label}
                {n !== undefined && <span className="ml-1 font-normal text-dim">{formatCount(n)}</span>}
              </span>
            </span>
          ))}
        </div>
        <Toggle
          checked={opts.skip_undated}
          onChange={(v) => set({ skip_undated: v })}
          label="Omitir archivos sin fecha real"
          hint="Los que solo tienen fecha de modificación: en copias y descargas es la fecha de copia."
        />
        {!summary.ffmpeg && summary.videos > 0 && (
          <p className="text-xs text-dim">Sin FFmpeg, los videos usan la fecha del nombre o la de modificación.</p>
        )}
      </div>

      <fieldset className="flex flex-col gap-2.5">
        <legend className="label mb-2.5">Si el nombre ya existe</legend>
        <Radio checked={opts.on_conflict === "suffix"} onChange={() => set({ on_conflict: "suffix" })}>
          Agregar sufijo <span className="font-mono font-normal text-dim">_2, _3…</span>
        </Radio>
        <Radio checked={opts.on_conflict === "skip"} onChange={() => set({ on_conflict: "skip" })}>
          Dejar el archivo como está
        </Radio>
        <Radio checked={false} disabled onChange={() => {}}>
          Sobrescribir (nunca)
        </Radio>
      </fieldset>

      <fieldset className="flex flex-col gap-2.5">
        <legend className="label mb-2.5">Mantener juntos</legend>
        <Toggle checked={opts.keep_live_photos} onChange={(v) => set({ keep_live_photos: v })} label="Live Photos (HEIC + MOV)" />
        <Toggle checked={opts.keep_sidecars} onChange={(v) => set({ keep_sidecars: v })} label="Sidecars (.xmp, .aae)" />
        <Toggle checked={opts.keep_raw_jpeg} onChange={(v) => set({ keep_raw_jpeg: v })} label="Parejas RAW + JPEG" />
      </fieldset>

      <Toggle checked={opts.lowercase_ext} onChange={(v) => set({ lowercase_ext: v })} label="Extensión en minúsculas (.JPG → .jpg)" />
    </section>
  );
}

const FILTERS: { id: RenameFilter; label: string; count: (s: RenamePreview["stats"]) => number }[] = [
  { id: "changes", label: "Cambios", count: (s) => s.renamed + s.suffixed },
  { id: "conflicts", label: "Conflictos", count: (s) => s.suffixed + s.skipped },
  { id: "unchanged", label: "Sin cambios", count: (s) => s.unchanged + s.undated },
  { id: "all", label: "Todos", count: (s) => s.units },
];

function PreviewTable({
  preview,
  filter,
  setFilter,
  loading,
  error,
}: {
  preview: RenamePreview | null;
  filter: RenameFilter;
  setFilter: (f: RenameFilter) => void;
  loading: boolean;
  error: string | null;
}) {
  const s = preview?.stats;
  return (
    <section className="card flex min-w-0 flex-col">
      <div className="flex flex-wrap items-center gap-3 border-b border-line px-3.5 py-3">
        <span className="label">
          Vista previa{preview ? ` · ${formatCount(preview.rows.length)} de ${formatCount(preview.matching)}` : ""}
        </span>
        {loading && <Loader2 size={14} className="animate-spin text-dim" />}
        <div className="ml-auto flex flex-wrap gap-1" role="tablist">
          {FILTERS.map((f) => (
            <button
              key={f.id}
              role="tab"
              aria-selected={filter === f.id}
              onClick={() => setFilter(f.id)}
              className={`h-7 cursor-pointer rounded-md px-2.5 text-xs font-medium ${
                filter === f.id ? "bg-accent-soft text-fg" : "text-muted hover:bg-control hover:text-fg"
              }`}
            >
              {f.label}
              {s && <span className="ml-1.5 text-dim">{formatCount(f.count(s))}</span>}
            </button>
          ))}
        </div>
      </div>
      {s && !error && (
        <div className="flex flex-wrap gap-x-4 gap-y-1 border-b border-line px-3.5 py-2 text-xs">
          {s.suffixed + s.skipped > 0 ? (
            <span className="inline-flex items-center gap-1.5 text-warn">
              <AlertTriangle size={14} />
              {s.suffixed > 0 && `${formatCount(s.suffixed)} nombres repetidos reciben sufijo`}
              {s.suffixed > 0 && s.skipped > 0 && " · "}
              {s.skipped > 0 && `${formatCount(s.skipped)} se dejan como están`}
              {" · agrega {secuencia} u {original} para evitarlo"}
            </span>
          ) : (
            <span className="inline-flex items-center gap-1.5 text-ok-fg">
              <Check size={14} /> Sin conflictos
            </span>
          )}
          {s.undated > 0 && <span className="text-dim">{formatCount(s.undated)} sin fecha real se omiten</span>}
        </div>
      )}
      <div className="overflow-x-auto">
        <table className="w-full min-w-[760px] border-collapse">
          <thead>
            <tr className="text-left">
              <th className="label px-3 py-2.5 font-semibold">Nombre actual</th>
              <th aria-label="cambia a" className="w-6" />
              <th className="label px-3 py-2.5 font-semibold">Nombre nuevo</th>
              <th className="label px-3 py-2.5 font-semibold">Fecha de</th>
            </tr>
          </thead>
          <tbody>
            {preview?.rows.map((r, i) => <Row key={`${r.old}-${i}`} row={r} />)}
          </tbody>
        </table>
        {preview && preview.rows.length === 0 && <p className="p-6 text-center text-muted">Nada que mostrar con este filtro.</p>}
        {preview && preview.matching > preview.rows.length && (
          <p className="px-3.5 py-3 text-xs text-dim">
            Se muestran los primeros {formatCount(preview.rows.length)}; “Aplicar” incluye los {formatCount(preview.matching)}.
          </p>
        )}
      </div>
    </section>
  );
}

const STATUS_NOTE: Partial<Record<RenameRow["status"], string>> = {
  unchanged: "ya tiene este nombre",
  skipped: "se deja igual: nombre ocupado",
  undated: "se deja igual: sin fecha real",
};

function Row({ row }: { row: RenameRow }) {
  const conflict = row.status === "suffixed" || row.status === "skipped";
  const idle = row.status === "unchanged" || row.status === "undated" || row.status === "skipped";
  const note = STATUS_NOTE[row.status];
  return (
    <tr className={conflict ? "bg-[rgba(245,181,74,0.06)]" : undefined}>
      <td className="border-b border-[#1f252a] px-3 py-2 align-middle">
        <div className="flex flex-col">
          <span className="selectable font-mono text-xs [overflow-wrap:anywhere]">{row.old}</span>
          {row.with.map((w) => (
            <span key={w} className="font-mono text-[11px] text-dim">
              + {w}
            </span>
          ))}
        </div>
      </td>
      <td className="border-b border-[#1f252a] text-dim">→</td>
      <td className="border-b border-[#1f252a] px-3 py-2 align-middle">
        <div className="flex flex-col">
          <span
            className={`selectable font-mono text-xs [overflow-wrap:anywhere] ${
              conflict && !idle ? "text-warn-fg" : idle ? "text-dim" : ""
            }`}
          >
            <span className="text-dim">{row.new_dir}</span>
            {row.new_name}
          </span>
          {note && <span className="text-[11px] text-dim">{note}</span>}
        </div>
      </td>
      <td className="border-b border-[#1f252a] px-3 py-2 align-middle">
        <span
          title={row.date}
          className={`rounded px-1.5 py-0.5 text-[11px] font-semibold whitespace-nowrap ${
            row.source === "modified" ? "bg-warn-bg text-warn" : "bg-[#1f262b] text-muted"
          }`}
        >
          {SOURCE_LABEL[row.source]}
        </span>
      </td>
    </tr>
  );
}

function Toggle({ checked, onChange, label, hint }: { checked: boolean; onChange: (v: boolean) => void; label: string; hint?: string }) {
  return (
    <label className="flex cursor-pointer items-start gap-2.5 font-medium">
      <input type="checkbox" className="mt-0.5 h-4 w-4 shrink-0 accent-accent" checked={checked} onChange={(e) => onChange(e.target.checked)} />
      <span className="flex flex-col">
        {label}
        {hint && <span className="text-xs font-normal text-dim">{hint}</span>}
      </span>
    </label>
  );
}

function Radio({
  checked,
  onChange,
  disabled,
  children,
}: {
  checked: boolean;
  onChange: () => void;
  disabled?: boolean;
  children: ReactNode;
}) {
  return (
    <label className={`flex items-center gap-2.5 font-medium ${disabled ? "cursor-not-allowed text-dim" : "cursor-pointer"}`}>
      <input type="radio" className="h-4 w-4 accent-accent" checked={checked} disabled={disabled} onChange={onChange} />
      <span>{children}</span>
    </label>
  );
}

function Check2(props: { checked: boolean; onChange: (v: boolean) => void; label: string; hint: string }) {
  return (
    <label
      className={`flex h-10 cursor-pointer items-center gap-2.5 rounded-lg border px-3 font-medium ${
        props.checked ? "border-[#2b5e58] bg-[#132221]" : "border-line-2 bg-input"
      }`}
    >
      <input type="checkbox" className="h-4 w-4 accent-accent" checked={props.checked} onChange={(e) => props.onChange(e.target.checked)} />
      {props.label}
      <span className="ml-auto text-[11px] font-normal text-dim">{props.hint}</span>
    </label>
  );
}
