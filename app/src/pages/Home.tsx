import { Folder, Search, Server } from "lucide-react";
import { useEffect, useState } from "react";
import { startScan } from "../lib/actions";
import { api } from "../lib/api";
import { formatAgo, formatBytes, formatCount, formatDuration } from "../lib/format";
import { useStore } from "../store";

export function Home() {
  const session = useStore((s) => s.session);
  const recents = useStore((s) => s.prefs.recents);
  const setPage = useStore((s) => s.setPage);
  const scanning = useStore((s) => s.scan?.status === "running");
  const summary = session?.summary;

  return (
    <div className="flex max-w-[1240px] flex-col gap-7 px-9 pt-7 pb-10">
      <header className="flex flex-wrap items-center justify-between gap-4">
        <div className="flex flex-col gap-1">
          <h1 className="text-[22px] font-semibold tracking-tight">Inicio</h1>
          <p className="text-muted">
            {summary
              ? `Último escaneo ${formatAgo(summary.finished_at)} · ${summary.root}`
              : "Encuentra fotos y videos duplicados en tus carpetas y en el NAS."}
          </p>
        </div>
        <button className="btn btn-primary h-11 px-5 text-sm" onClick={() => setPage("scan")}>
          <Search size={16} /> Nuevo escaneo
        </button>
      </header>

      {summary ? (
        <section aria-label="Resumen" className="grid grid-cols-[repeat(auto-fit,minmax(210px,1fr))] gap-3">
          <div className="card flex flex-col gap-1.5 border-accent-line bg-accent-bg p-[18px]">
            <span className="label">Espacio recuperable</span>
            <span className="text-[32px] font-semibold tracking-tight text-accent">
              {formatBytes(summary.reclaimable_bytes)}
            </span>
            <span className="text-muted">
              {formatCount(summary.exact_groups)} exactos
              {summary.similar_searched && ` · ${formatCount(summary.similar_groups)} similares`} ·{" "}
              {formatCount(summary.redundant_files)} copias
            </span>
            {summary.duplicate_groups > 0 && (
              <button
                onClick={() => setPage("duplicates")}
                className="mt-1.5 cursor-pointer self-start font-medium text-accent hover:text-accent-hover"
              >
                Revisar duplicados →
              </button>
            )}
          </div>
          <Stat label="Archivos analizados" value={formatCount(summary.files_scanned)}>
            {formatCount(summary.images)} fotos · {formatCount(summary.videos)} videos
          </Stat>
          <Stat label="Tamaño analizado" value={formatBytes(summary.bytes_scanned)}>
            Leídos {formatBytes(summary.bytes_read)} · {formatCount(summary.cache_hits)} desde caché
          </Stat>
          <Stat label="Duración" value={formatDuration(summary.elapsed_ms)}>
            {summary.error_count > 0 ? `${formatCount(summary.error_count)} errores de lectura` : "Sin errores de lectura"}
          </Stat>
        </section>
      ) : (
        <section className="card flex flex-col items-start gap-3 p-6">
          <span className="label">Primeros pasos</span>
          <p className="max-w-xl text-muted">
            Elige una carpeta local o de red (por ejemplo <span className="font-mono text-fg">Z:\</span> o{" "}
            <span className="font-mono text-fg">\\NAS\Fotos</span>). Dupper solo lee durante el escaneo; nada se borra
            sin tu confirmación y todo lo que mandes a la cuarentena se puede deshacer.
          </p>
        </section>
      )}

      {recents.length > 0 && (
        <section className="flex flex-col gap-3">
          <h2 className="label">Carpetas recientes</h2>
          <div className="grid grid-cols-[repeat(auto-fill,minmax(290px,1fr))] gap-3">
            {recents.map((root) => (
              <FolderCard key={root} root={root} disabled={scanning} />
            ))}
          </div>
        </section>
      )}
    </div>
  );
}

function Stat({ label, value, children }: { label: string; value: string; children: React.ReactNode }) {
  return (
    <div className="card flex flex-col gap-1.5 p-[18px]">
      <span className="label">{label}</span>
      <span className="text-[32px] font-semibold tracking-tight">{value}</span>
      <span className="text-muted">{children}</span>
    </div>
  );
}

function FolderCard({ root, disabled }: { root: string; disabled: boolean }) {
  const [info, setInfo] = useState<{ exists: boolean; network: boolean } | null>(null);
  useEffect(() => {
    void api.checkFolder(root).then(setInfo);
  }, [root]);
  const Icon = info?.network ? Server : Folder;

  return (
    <article className="card flex flex-col gap-4 p-4">
      <div className="flex items-start gap-3">
        <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-control text-muted">
          <Icon size={16} />
        </div>
        <div className="flex min-w-0 grow flex-col gap-1">
          <span className="truncate font-mono font-medium" title={root}>
            {root}
          </span>
          <span className="chip self-start">{info?.network ? "Red · SMB" : "Local"}</span>
        </div>
        {info && (
          <span className={`inline-flex items-center gap-1.5 text-xs ${info.exists ? "text-ok-fg" : "text-warn"}`}>
            <span className={`h-[7px] w-[7px] rounded-full ${info.exists ? "bg-ok" : "bg-warn"}`} />
            {info.exists ? "Disponible" : "Sin conexión"}
          </span>
        )}
      </div>
      <div className="flex justify-end border-t border-line pt-3">
        <button className="btn h-[30px] text-xs" disabled={disabled || !info?.exists} onClick={() => void startScan(root)}>
          Escanear
        </button>
      </div>
    </article>
  );
}
