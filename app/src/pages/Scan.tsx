import { open } from "@tauri-apps/plugin-dialog";
import { Check, Folder, Info, Play, X } from "lucide-react";
import { useEffect, useState } from "react";
import { startScan } from "../lib/actions";
import { api, type Stage } from "../lib/api";
import { formatBytes, formatCount, formatDuration } from "../lib/format";
import { STAGE_LABEL, stageFraction, stageOrder } from "../lib/stages";
import { type ScanRun, useStore } from "../store";

export function Scan() {
  const recents = useStore((s) => s.prefs.recents);
  const scanSimilar = useStore((s) => s.prefs.scanSimilar);
  const updatePrefs = useStore((s) => s.updatePrefs);
  const ffmpeg = useStore((s) => s.caps?.ffmpeg ?? false);
  const scan = useStore((s) => s.scan);
  const running = scan?.status === "running";
  const [root, setRoot] = useState(scan?.root ?? recents[0] ?? "");
  const [images, setImages] = useState(true);
  const [videos, setVideos] = useState(true);
  const [info, setInfo] = useState<{ exists: boolean; network: boolean } | null>(null);

  useEffect(() => {
    if (!root.trim()) {
      setInfo(null);
      return;
    }
    const t = setTimeout(() => void api.checkFolder(root.trim()).then(setInfo), 250);
    return () => clearTimeout(t);
  }, [root]);

  const browse = async () => {
    const picked = await open({ directory: true, title: "Elige la carpeta a analizar" });
    if (typeof picked === "string") setRoot(picked);
  };

  const canStart = !running && !!info?.exists && (images || videos);

  return (
    <div className="flex max-w-[1240px] flex-col gap-6 px-9 pt-7 pb-10">
      <header className="flex flex-col gap-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Escanear</h1>
        <p className="text-muted">Busca duplicados exactos en una carpeta local o en el NAS.</p>
      </header>

      <div className="flex flex-wrap items-start gap-4">
        <form
          className="card flex min-w-0 flex-[1_1_380px] flex-col gap-[22px] p-5"
          onSubmit={(e) => {
            e.preventDefault();
            if (canStart) void startScan(root.trim(), images, videos);
          }}
        >
          <div className="flex flex-col gap-2">
            <label htmlFor="ruta" className="label">
              Carpeta
            </label>
            <div className="flex gap-2">
              <input
                id="ruta"
                className="input"
                value={root}
                placeholder="Z:\  o  \\NAS\Fotos"
                spellCheck={false}
                onChange={(e) => setRoot(e.target.value)}
              />
              <button type="button" className="btn h-10" onClick={() => void browse()}>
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
                    onClick={() => setRoot(r)}
                    className="btn btn-ghost h-[26px] border-line-2 px-2 font-mono text-xs font-normal"
                  >
                    {r}
                  </button>
                ))}
              </div>
            )}
            <FolderStatus info={info} />
          </div>

          <fieldset className="flex flex-col gap-2">
            <legend className="label mb-2">Tipos de archivo</legend>
            <div className="grid grid-cols-2 gap-2">
              <Option checked={images} onChange={setImages} label="Imágenes" hint="JPEG · HEIC · RAW" />
              <Option checked={videos} onChange={setVideos} label="Videos" hint="MOV · MP4" />
            </div>
          </fieldset>

          <fieldset className="flex flex-col gap-2">
            <legend className="label mb-2">Qué buscar</legend>
            <div className="grid grid-cols-2 gap-2">
              <Option checked onChange={() => {}} disabled label="Exactos" hint="BLAKE3" />
              <Option
                checked={scanSimilar && ffmpeg && videos}
                onChange={(v) => updatePrefs({ scanSimilar: v })}
                disabled={!ffmpeg || !videos}
                label="Similares"
                hint={ffmpeg ? "Videos · pHash" : "Requiere FFmpeg"}
              />
            </div>
            {scanSimilar && ffmpeg && videos && (
              <p className="text-xs text-dim">
                Encuentra el mismo video recomprimido o en otra resolución. La primera vez analiza cada video (≈1–2 s
                c/u); después usa la caché.
              </p>
            )}
            {!ffmpeg && (
              <p className="text-xs text-dim">
                Para buscar videos similares instala FFmpeg (<span className="font-mono">winget install Gyan.FFmpeg</span>)
                y reinicia Dupper.
              </p>
            )}
          </fieldset>

          <button type="submit" className="btn btn-primary h-11 text-sm" disabled={!canStart}>
            <Play size={16} /> Iniciar escaneo
          </button>
        </form>

        <ProgressPanel scan={scan} />
      </div>
    </div>
  );
}

function FolderStatus({ info }: { info: { exists: boolean; network: boolean } | null }) {
  if (!info) return null;
  if (!info.exists) {
    return (
      <p className="flex items-center gap-1.5 text-xs text-warn">
        <span className="h-[7px] w-[7px] rounded-full bg-warn" /> No se encuentra la carpeta o no hay acceso
      </p>
    );
  }
  return (
    <p className="flex items-center gap-1.5 text-xs text-ok-fg">
      <span className="h-[7px] w-[7px] rounded-full bg-ok" />
      {info.network ? "Ruta de red accesible · 6 hilos de lectura" : "Carpeta local accesible"}
    </p>
  );
}

function Option(props: {
  checked: boolean;
  onChange: (v: boolean) => void;
  label: string;
  hint: string;
  disabled?: boolean;
}) {
  return (
    <label
      className={`flex h-10 items-center gap-2.5 rounded-lg border px-3 font-medium ${
        props.checked ? "border-[#2b5e58] bg-[#132221]" : "border-line-2 bg-input"
      } ${props.disabled ? "cursor-default opacity-70" : "cursor-pointer"}`}
    >
      <input
        type="checkbox"
        className="h-4 w-4 accent-accent"
        checked={props.checked}
        disabled={props.disabled}
        onChange={(e) => props.onChange(e.target.checked)}
      />
      {props.label}
      <span className="ml-auto text-[11px] font-normal text-dim">{props.hint}</span>
    </label>
  );
}

function ProgressPanel({ scan }: { scan: ScanRun | null }) {
  const session = useStore((s) => s.session);
  const setPage = useStore((s) => s.setPage);
  const [, tick] = useState(0);
  const running = scan?.status === "running";

  // Re-render every second so elapsed-time based rates stay fresh between events.
  useEffect(() => {
    if (!running) return;
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, [running]);

  if (!scan) {
    return (
      <section className="card flex min-h-[320px] flex-[1.4_1_460px] flex-col items-center justify-center gap-2 p-5 text-center">
        <span className="label">Sin escaneos en curso</span>
        <p className="max-w-sm text-muted">Elige una carpeta y pulsa “Iniciar escaneo”. Puedes seguir usando la app mientras tanto.</p>
      </section>
    );
  }

  const p = scan.progress;
  const stages = stageOrder(scan.similar);
  const current: Stage = p?.stage ?? "listing";
  const currentIndex = stages.indexOf(current);
  const finished = scan.status === "done";
  const stageSeconds = Math.max(0.001, (Date.now() - scan.stageStartedAt) / 1000);
  const filesPerSec = p ? p.done / stageSeconds : 0;
  const bytesPerSec = p ? p.bytes / stageSeconds : 0;
  const fraction = stageFraction(p);
  const eta = p && fraction !== null && filesPerSec > 0 ? ((p.total - p.done) / filesPerSec) * 1000 : null;

  return (
    <section aria-label="Progreso del escaneo" className="card flex min-w-0 flex-[1.4_1_460px] flex-col gap-[22px] p-5">
      <div className="flex flex-wrap items-center gap-3">
        <div className="flex grow flex-col gap-0.5">
          <span className="label">
            {running ? "En curso" : finished ? "Completado" : scan.status === "cancelled" ? "Cancelado" : "Error"}
          </span>
          <span className="font-mono text-[15px] font-medium">{scan.root}</span>
        </div>
        {running && (
          <button className="btn" onClick={() => void api.cancelScan()}>
            <X size={16} /> Cancelar
          </button>
        )}
      </div>

      <ol className="grid gap-2" style={{ gridTemplateColumns: `repeat(${stages.length + 1}, minmax(0, 1fr))` }}>
        {stages.map((stage, i) => {
          const done = finished || i < currentIndex;
          const active = running && i === currentIndex;
          return (
            <li key={stage} className="flex flex-col gap-2" aria-current={active ? "step" : undefined}>
              <div className="h-1 overflow-hidden rounded-sm bg-line">
                <div
                  className={`h-1 rounded-sm bg-accent ${active && fraction === null ? "w-1/3 animate-pulse" : ""}`}
                  style={{ width: done ? "100%" : active && fraction !== null ? `${fraction * 100}%` : active ? undefined : 0 }}
                />
              </div>
              <span className={`flex items-center gap-1.5 ${active ? "font-semibold text-accent" : done ? "font-medium" : "text-muted"}`}>
                {done && <Check size={14} className="text-accent" />}
                {STAGE_LABEL[stage]}
              </span>
              <span className="text-xs text-dim">{stageDetail(stage, scan, done, active)}</span>
            </li>
          );
        })}
        <li className="flex flex-col gap-2">
          <div className={`h-1 rounded-sm ${finished ? "bg-accent" : "bg-line"}`} />
          <span className={`flex items-center gap-1.5 ${finished ? "font-medium" : "text-muted"}`}>
            {finished && <Check size={14} className="text-accent" />}
            Listo
          </span>
          <span className="text-xs text-dim">
            {finished && session ? `${formatCount(session.summary.duplicate_groups)} grupos` : "en espera"}
          </span>
        </li>
      </ol>

      {running && p && p.stage !== "listing" && (
        <div className="grid grid-cols-[repeat(auto-fit,minmax(120px,1fr))] gap-px overflow-hidden rounded-lg border border-line bg-line">
          <Metric label="Archivos/s" value={formatCount(Math.round(filesPerSec))} />
          <Metric label="Lectura" value={`${formatBytes(bytesPerSec)}/s`} />
          <Metric label="Tiempo restante" value={eta === null ? "—" : formatDuration(eta)} />
          <Metric label="Progreso" value={`${formatCount(p.done)} / ${formatCount(p.total)}`} />
        </div>
      )}

      {finished && session && (
        <div className="flex flex-col gap-3">
          <div className="grid grid-cols-[repeat(auto-fit,minmax(120px,1fr))] gap-px overflow-hidden rounded-lg border border-line bg-line">
            <Metric label="Archivos" value={formatCount(session.summary.files_scanned)} />
            <Metric label="Exactos" value={formatCount(session.summary.exact_groups)} accent />
            {session.summary.similar_searched && (
              <Metric label="Similares" value={formatCount(session.summary.similar_groups)} accent />
            )}
            <Metric label="Recuperable" value={formatBytes(session.summary.reclaimable_bytes)} accent />
            <Metric label="Duración" value={formatDuration(session.summary.elapsed_ms)} />
          </div>
          {session.summary.error_count > 0 && (
            <p className="text-xs text-warn">
              {formatCount(session.summary.error_count)} archivos o carpetas no se pudieron leer.
            </p>
          )}
          {session.summary.duplicate_groups > 0 && (
            <button className="btn btn-primary self-start" onClick={() => setPage("duplicates")}>
              Revisar duplicados →
            </button>
          )}
        </div>
      )}

      {(scan.status === "failed" || scan.status === "cancelled") && (
        <p className={scan.status === "failed" ? "text-danger" : "text-muted"}>
          {scan.message}
          {scan.status === "cancelled" && " · Los hashes calculados quedan en caché: al reanudar no se vuelven a leer."}
        </p>
      )}

      {running && (
        <div className="flex items-center gap-2.5 rounded-lg border border-accent-line bg-accent-bg p-3">
          <Info size={16} className="shrink-0 text-accent" />
          <span>Puedes seguir trabajando; el escaneo continúa en segundo plano.</span>
        </div>
      )}
    </section>
  );
}

function stageDetail(stage: Stage, scan: ScanRun, done: boolean, active: boolean): string {
  const p = scan.progress;
  if (stage === "listing") {
    if (active) return `${formatCount(p?.done ?? 0)} archivos`;
    return done ? "completado" : "en espera";
  }
  if (active && p) return `${formatCount(p.done)} de ${formatCount(p.total)}`;
  if (done) return "completado";
  return "en espera";
}

function Metric({ label, value, accent }: { label: string; value: string; accent?: boolean }) {
  return (
    <div className="flex flex-col gap-1 bg-panel p-3.5">
      <span className="text-[11px] text-dim">{label}</span>
      <span className={`text-[22px] font-semibold ${accent ? "text-accent" : ""}`}>{value}</span>
    </div>
  );
}
