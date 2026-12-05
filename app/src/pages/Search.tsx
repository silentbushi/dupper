import { convertFileSrc } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Eye, Film, Folder, FolderOpen, ImageOff, Loader2, Play, Search as SearchIcon, Sparkles, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { MediaTabs } from "../components/MediaTabs";
import { Modal } from "../components/Modal";
import { Preview } from "../components/Preview";
import { api, type MediaFilter, type SearchHit, type SearchProgress, type SearchStatus } from "../lib/api";
import { fileName, formatBytes, formatClock, formatCount, formatDuration } from "../lib/format";
import { type SearchJob, useStore } from "../store";

/** Results fetched per page. */
const PAGE = 60;
/** Previews generated at once: each may read a photo from the NAS or run FFmpeg. */
const THUMB_CONCURRENCY = 6;

const EXAMPLES = ["perro en la playa", "pastel de cumpleaños", "atardecer", "concierto", "nieve", "captura de pantalla"];

/** What the results are ranked against. */
type Query = { kind: "text"; text: string } | { kind: "similar"; item: number; path: string; videoMs: number | null };

export function Search() {
  const version = useStore((s) => s.searchVersion);
  const showToast = useStore((s) => s.showToast);
  const [status, setStatus] = useState<SearchStatus | null>(null);
  const [text, setText] = useState("");
  const [query, setQuery] = useState<Query | null>(null);
  const [media, setMedia] = useState<MediaFilter>("all");
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [more, setMore] = useState(false);
  const [loading, setLoading] = useState(false);
  const [preview, setPreview] = useState<SearchHit | null>(null);

  useEffect(() => {
    void api.searchStatus().then(setStatus, () => setStatus(null));
  }, [version]);

  const fetchPage = useCallback(
    (q: Query, skip: number) =>
      q.kind === "text" ? api.searchText(q.text, media, skip, PAGE) : api.searchSimilar(q.item, media, skip, PAGE),
    [media],
  );

  useEffect(() => {
    if (!query) return;
    let stale = false;
    setLoading(true);
    fetchPage(query, 0).then(
      (page) => {
        if (stale) return;
        setHits(page);
        setMore(page.length === PAGE);
        setLoading(false);
      },
      (e) => {
        if (stale) return;
        setLoading(false);
        showToast({ kind: "error", text: String(e) });
      },
    );
    return () => {
      stale = true;
    };
  }, [query, fetchPage, version, showToast]);

  const loadMore = async () => {
    if (!query) return;
    const page = await fetchPage(query, hits.length);
    setHits([...hits, ...page]);
    setMore(page.length === PAGE);
  };

  const similarTo = (h: SearchHit) => {
    setPreview(null);
    setQuery({ kind: "similar", item: h.item, path: h.path, videoMs: h.video_ms });
  };

  const indexed = (status?.index.photos ?? 0) + (status?.index.videos ?? 0);
  return (
    <div className="flex max-w-[1240px] flex-col gap-5 px-9 pt-7 pb-10">
      <header className="flex flex-col gap-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Buscar por contenido</h1>
        <p className="text-muted">
          Describe lo que buscas, en español o en inglés, o pide fotos parecidas a una. Funciona con lo que se ve, no con el
          nombre del archivo. Todo se procesa en este PC.
        </p>
      </header>

      <PrepareCard status={status} />

      {indexed > 0 && (
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            if (text.trim()) setQuery({ kind: "text", text: text.trim() });
          }}
        >
          <div className="flex gap-2">
            <div className="relative grow">
              <SearchIcon size={16} className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-dim" />
              <input
                className="input h-11 pl-9 text-[15px]"
                value={text}
                placeholder="¿Qué buscas? Por ejemplo: perro en la playa"
                aria-label="Describe lo que buscas"
                spellCheck={false}
                onChange={(e) => setText(e.target.value)}
              />
            </div>
            <button type="submit" className="btn btn-primary h-11" disabled={!text.trim()}>
              <Sparkles size={16} /> Buscar
            </button>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <MediaTabs value={media} onChange={setMedia} />
            {query?.kind === "similar" ? (
              <span className="chip flex items-center gap-1.5 bg-accent-soft text-fg">
                Parecidas a <span className="font-mono">{fileName(query.path)}</span>
                {query.videoMs !== null && ` · ${formatClock(query.videoMs)}`}
                <button aria-label="Quitar" className="cursor-pointer text-muted hover:text-fg" onClick={() => setQuery(null)}>
                  <X size={12} />
                </button>
              </span>
            ) : (
              !query && (
                <span className="flex flex-wrap items-center gap-1.5 text-xs text-dim">
                  Prueba:
                  {EXAMPLES.map((ex) => (
                    <button
                      key={ex}
                      type="button"
                      className="btn btn-ghost h-[26px] border-line-2 px-2 text-xs font-normal"
                      onClick={() => {
                        setText(ex);
                        setQuery({ kind: "text", text: ex });
                      }}
                    >
                      {ex}
                    </button>
                  ))}
                </span>
              )
            )}
            {loading && <Loader2 size={14} className="animate-spin text-accent" />}
          </div>
        </form>
      )}

      {query && !loading && hits.length === 0 && (
        <div className="card p-8 text-center text-muted">No hay resultados con este filtro.</div>
      )}

      {hits.length > 0 && (
        <>
          <p className="text-xs text-dim">
            Ordenadas de más a menos parecidas. Doble clic para ver; pasa el cursor para buscar otras parecidas.
          </p>
          <div className="grid grid-cols-[repeat(auto-fill,minmax(168px,1fr))] gap-2">
            {hits.map((h) => (
              <HitTile key={`${h.item}`} hit={h} onOpen={() => setPreview(h)} onSimilar={() => similarTo(h)} />
            ))}
          </div>
          {more && (
            <button className="btn self-start" onClick={() => void loadMore()}>
              Cargar más
            </button>
          )}
        </>
      )}

      {preview && (
        <Modal
          title={fileName(preview.path)}
          description={
            <span className="font-mono text-xs">
              {preview.path}
              {preview.video_ms !== null && ` · ${formatClock(preview.video_ms)}`}
            </span>
          }
          width={960}
          onClose={() => setPreview(null)}
          footer={
            <>
              <button className="btn" onClick={() => void revealItemInDir(preview.path)}>
                <FolderOpen size={15} /> Mostrar en carpeta
              </button>
              <button className="btn" onClick={() => similarTo(preview)}>
                <Sparkles size={15} /> Más como esta
              </button>
              <button className="btn ml-auto" onClick={() => setPreview(null)}>
                Cerrar
              </button>
            </>
          }
        >
          <div className="h-[62vh]">
            <Preview
              key={preview.item}
              file={{ path: preview.path, size: 0, mtime: 0, kind: preview.video_ms === null ? "image" : "video" }}
              startMs={preview.video_ms ?? undefined}
            />
          </div>
        </Modal>
      )}
    </div>
  );
}

// Runs at most THUMB_CONCURRENCY preview requests at once; requests whose tile
// went away before their turn are dropped.
let active = 0;
const waiting: (() => void)[] = [];
function limited<T>(task: () => Promise<T>, gone: () => boolean): Promise<T> {
  return new Promise((resolve, reject) => {
    const run = () => {
      if (gone()) {
        reject(new Error("gone"));
        waiting.shift()?.();
        return;
      }
      active++;
      task()
        .then(resolve, reject)
        .finally(() => {
          active--;
          waiting.shift()?.();
        });
    };
    if (active < THUMB_CONCURRENCY) run();
    else waiting.push(run);
  });
}

function HitTile({ hit, onOpen, onSimilar }: { hit: SearchHit; onOpen: () => void; onSimilar: () => void }) {
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    limited(
      () => api.thumbnail(hit.path, hit.video_ms ?? undefined),
      () => !mounted.current,
    ).then(
      (p) => mounted.current && setSrc(convertFileSrc(p)),
      () => mounted.current && setFailed(true),
    );
    return () => {
      mounted.current = false;
    };
  }, [hit.path, hit.video_ms]);

  return (
    <div
      onDoubleClick={onOpen}
      title={hit.video_ms === null ? hit.path : `${hit.path} · ${formatClock(hit.video_ms)}`}
      className="group relative aspect-square overflow-hidden rounded-lg border border-line bg-panel-2"
    >
      {src ? (
        <img src={src} alt="" draggable={false} className="h-full w-full object-cover" />
      ) : (
        <div className="flex h-full items-center justify-center text-dim">
          {failed ? <ImageOff size={20} /> : <Loader2 size={18} className="animate-spin" />}
        </div>
      )}
      {hit.video_ms !== null && (
        <span className="absolute bottom-1.5 left-1.5 flex items-center gap-1 rounded bg-black/55 px-1 text-[10px] font-semibold text-white">
          <Film size={10} /> {formatClock(hit.video_ms)}
        </span>
      )}
      <div className="absolute top-1.5 right-1.5 flex gap-1 opacity-0 group-hover:opacity-100">
        <button
          aria-label="Buscar parecidas"
          title="Buscar parecidas"
          onClick={onSimilar}
          className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-md bg-black/60 text-white hover:bg-black/80"
        >
          <Sparkles size={14} />
        </button>
        <button
          aria-label="Ver"
          title="Ver"
          onClick={onOpen}
          className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-md bg-black/60 text-white hover:bg-black/80"
        >
          <Eye size={14} />
        </button>
      </div>
    </div>
  );
}

const STEP_LABEL: Record<SearchProgress["step"], string> = {
  models: "Descargando el modelo de búsqueda (una sola vez)",
  loading: "Cargando el modelo en la GPU",
  listing: "Listando archivos",
  indexing: "Preparando fotos y videos",
};

function PrepareCard({ status }: { status: SearchStatus | null }) {
  const recents = useStore((s) => s.prefs.recents);
  const addRecent = useStore((s) => s.addRecent);
  const job = useStore((s) => s.searchJob);
  const setSearchJob = useStore((s) => s.setSearchJob);
  const showToast = useStore((s) => s.showToast);
  const [root, setRoot] = useState(recents[0] ?? "");
  const [exists, setExists] = useState<boolean | null>(null);

  useEffect(() => {
    if (!root.trim()) {
      setExists(null);
      return;
    }
    const t = setTimeout(() => void api.checkFolder(root.trim()).then((i) => setExists(i.exists)), 250);
    return () => clearTimeout(t);
  }, [root]);

  const browse = async () => {
    const picked = await open({ directory: true, title: "Elige la carpeta con fotos y videos" });
    if (typeof picked === "string") setRoot(picked);
  };

  const start = async () => {
    const folder = root.trim();
    try {
      await api.searchIndex(folder);
      setSearchJob({ root: folder, progress: null, startedAt: Date.now() });
      addRecent(folder);
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
  };

  const index = status?.index;
  return (
    <section className="card flex flex-col gap-4 p-5">
      {job ? (
        <JobProgress job={job} />
      ) : (
        <form
          className="flex flex-col gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (exists) void start();
          }}
        >
          <label htmlFor="search-root" className="label">
            Preparar para buscar
          </label>
          <div className="flex gap-2">
            <input
              id="search-root"
              className="input"
              value={root}
              placeholder="Z:\  o  \\NAS\Fotos"
              spellCheck={false}
              onChange={(e) => setRoot(e.target.value)}
            />
            <button type="button" className="btn h-10" onClick={() => void browse()}>
              <Folder size={16} /> Examinar
            </button>
            <button type="submit" className="btn btn-primary h-10" disabled={!exists}>
              <Play size={16} /> Preparar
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
          {exists === false && (
            <p className="flex items-center gap-1.5 text-xs text-warn">
              <span className="h-[7px] w-[7px] rounded-full bg-warn" /> No se encuentra la carpeta o no hay acceso
            </p>
          )}
        </form>
      )}
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t border-line pt-3 text-xs text-dim">
        {index && (
          <span>
            {formatCount(index.photos)} fotos y {formatCount(index.videos)} videos listos para buscar. Prepara de nuevo una
            carpeta para sumar lo nuevo (lo ya preparado no se repite).
          </span>
        )}
        {status?.provider && <span className="chip ml-auto">{status.provider}</span>}
        {status && !status.models && <span className="ml-auto">La primera vez se descarga el modelo (≈ 690 MB).</span>}
        {status && !status.ffmpeg && <span>Sin FFmpeg solo se preparan fotos.</span>}
      </div>
    </section>
  );
}

function JobProgress({ job }: { job: SearchJob }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const p = job.progress;
  const fraction = p && p.total > 0 ? Math.min(1, p.done / p.total) : null;
  const step = p?.step ?? "listing";
  const count = !p
    ? ""
    : step === "models"
      ? `${formatBytes(p.done)} / ${formatBytes(p.total)}`
      : p.total > 0
        ? `${formatCount(p.done)} / ${formatCount(p.total)}`
        : p.done > 0
          ? formatCount(p.done)
          : "";

  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center gap-3">
        <Loader2 size={16} className="animate-spin text-accent" />
        <div className="flex min-w-0 grow flex-col">
          <span className="font-medium">{STEP_LABEL[step]}</span>
          {job.root && <span className="truncate font-mono text-xs text-dim">{job.root}</span>}
        </div>
        <span className="font-mono text-xs text-muted">{count}</span>
        <button className="btn h-8 text-xs" onClick={() => void api.searchCancel()}>
          <X size={14} /> Cancelar
        </button>
      </div>
      <div className="h-1 overflow-hidden rounded-sm bg-line">
        <div
          className={`h-1 rounded-sm bg-accent ${fraction === null ? "w-1/3 animate-pulse" : ""}`}
          style={fraction === null ? undefined : { width: `${fraction * 100}%` }}
        />
      </div>
      <span className="text-xs text-dim">
        {formatDuration(Date.now() - job.startedAt)} transcurridos · si cancelas, lo preparado se conserva
      </span>
    </div>
  );
}
