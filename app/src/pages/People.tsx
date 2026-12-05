import { open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  ArrowLeft,
  Check,
  Eye,
  EyeOff,
  Film,
  Folder,
  FolderOpen,
  Loader2,
  Play,
  ScanFace,
  UserMinus,
  X,
} from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { Modal } from "../components/Modal";
import { Preview } from "../components/Preview";
import {
  api,
  faceThumb,
  type FaceRef,
  type FacesProgress,
  type FaceKind,
  type FacesStatus,
  type GroupKey,
  type MediaFilter,
  type PersonGroup,
} from "../lib/api";
import { fileName, formatBytes, formatClock, formatCount, formatDuration } from "../lib/format";
import { type FacesJob, useStore } from "../store";

/** Faces fetched per page in a person's view. */
const FACES_PAGE = 120;
/** Unnamed groups shown before "show more". */
const UNNAMED_STEP = 48;

const sameKey = (a: GroupKey, b: GroupKey) => a.kind === b.kind && a.id === b.id;

const MEDIA_LABEL: Record<MediaFilter, string> = { all: "Todo", photos: "Imágenes", videos: "Videos" };

/** Whether a group has faces from the chosen media. */
const hasMedia = (g: PersonGroup, media: MediaFilter) =>
  media === "all" || (media === "photos" ? g.photos > 0 : g.videos > 0);

/** Todo / Imágenes / Videos, with how many items each option shows. */
function MediaTabs({
  value,
  counts,
  onChange,
}: {
  value: MediaFilter;
  counts: Record<MediaFilter, number>;
  onChange: (media: MediaFilter) => void;
}) {
  return (
    <div role="tablist" aria-label="Filtrar por tipo de archivo" className="flex rounded-lg border border-line-2 bg-control p-0.5">
      {(["all", "photos", "videos"] as const).map((m) => (
        <button
          key={m}
          role="tab"
          aria-selected={value === m}
          onClick={() => onChange(m)}
          className={`h-7 cursor-pointer rounded-md px-2.5 text-xs font-medium ${
            value === m ? "bg-accent-soft text-fg" : "text-muted hover:text-fg"
          }`}
        >
          {MEDIA_LABEL[m]} <span className="ml-0.5 text-dim">{formatCount(counts[m])}</span>
        </button>
      ))}
    </div>
  );
}

/** "12 fotos · 3 videos" (drawn characters come from images only). */
function mediaCount(g: PersonGroup): string {
  const photos = `${formatCount(g.photos)} ${g.kind === "human" ? (g.photos === 1 ? "foto" : "fotos") : g.photos === 1 ? "imagen" : "imágenes"}`;
  if (g.videos === 0) return photos;
  const videos = `${formatCount(g.videos)} ${g.videos === 1 ? "video" : "videos"}`;
  return g.photos === 0 ? videos : `${photos} · ${videos}`;
}

export function People() {
  const version = useStore((s) => s.facesVersion);
  const showToast = useStore((s) => s.showToast);
  const [groups, setGroups] = useState<PersonGroup[] | null>(null);
  const [openKey, setOpenKey] = useState<GroupKey | null>(null);

  const reload = useCallback(() => {
    void api.peopleList(true).then(setGroups, (e) => showToast({ kind: "error", text: String(e) }));
  }, [showToast]);
  useEffect(reload, [reload, version]);

  const [kind, setKind] = useState<FaceKind>("human");
  // Characters come from images only, so the filter applies to people.
  const [media, setMedia] = useState<MediaFilter>("all");
  const group = openKey && groups?.find((g) => sameKey(g.key, openKey));
  return (
    <div className="flex max-w-[1240px] flex-col gap-5 px-9 pt-7 pb-10">
      {group ? (
        <PersonDetail
          key={`${group.key.kind}-${group.key.id}`}
          group={group}
          media={group.kind === "human" && hasMedia(group, media) ? media : "all"}
          onMedia={setMedia}
          named={(groups ?? []).filter((g) => g.name !== null && g.kind === group.kind)}
          onBack={() => setOpenKey(null)}
          onNavigate={setOpenKey}
          onChanged={reload}
        />
      ) : (
        <Overview
          groups={groups?.filter((g) => g.kind === kind) ?? null}
          kind={kind}
          media={kind === "human" ? media : "all"}
          onMedia={setMedia}
          counts={{
            human: groups?.filter((g) => g.kind === "human").length ?? 0,
            anime: groups?.filter((g) => g.kind === "anime").length ?? 0,
          }}
          onKind={setKind}
          onOpen={setOpenKey}
        />
      )}
    </div>
  );
}

/** Words that change between people and drawn characters. */
const WORDS: Record<FaceKind, { title: string; one: string; intro: string; notThis: string }> = {
  human: {
    title: "Personas",
    one: "persona",
    intro:
      "Las caras de tus fotos y videos, agrupadas por parecido. Ponle nombre a un grupo y lo nuevo de esa persona se sumará solo.",
    notThis: "No es esta persona",
  },
  anime: {
    title: "Personajes",
    one: "personaje",
    intro:
      "Personajes de anime e ilustraciones, agrupados por parecido (cara, pelo y ropa). Ponles nombre y las imágenes nuevas se sumarán solas.",
    notThis: "No es este personaje",
  },
};

function Overview({
  groups,
  kind,
  media,
  onMedia,
  counts,
  onKind,
  onOpen,
}: {
  groups: PersonGroup[] | null;
  kind: FaceKind;
  media: MediaFilter;
  onMedia: (media: MediaFilter) => void;
  counts: Record<FaceKind, number>;
  onKind: (kind: FaceKind) => void;
  onOpen: (key: GroupKey) => void;
}) {
  const [showHidden, setShowHidden] = useState(false);
  const [unnamedShown, setUnnamedShown] = useState(UNNAMED_STEP);
  const shown = (groups ?? []).filter((g) => showHidden || !g.hidden);
  const visible = shown.filter((g) => hasMedia(g, media));
  const mediaCounts: Record<MediaFilter, number> = {
    all: shown.length,
    photos: shown.filter((g) => g.photos > 0).length,
    videos: shown.filter((g) => g.videos > 0).length,
  };
  const named = visible.filter((g) => g.name !== null);
  const unnamed = visible.filter((g) => g.name === null);
  const hiddenCount = (groups ?? []).filter((g) => g.hidden).length;
  const words = WORDS[kind];

  return (
    <>
      <header className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center gap-4">
          <h1 className="text-[22px] font-semibold tracking-tight">Personas y personajes</h1>
          <div role="tablist" className="flex rounded-lg border border-line-2 bg-control p-0.5">
            {(["human", "anime"] as const).map((k) => (
              <button
                key={k}
                role="tab"
                aria-selected={kind === k}
                onClick={() => {
                  onKind(k);
                  setUnnamedShown(UNNAMED_STEP);
                }}
                className={`h-8 cursor-pointer rounded-md px-3 text-[13px] font-medium ${
                  kind === k ? "bg-accent-soft text-fg" : "text-muted hover:text-fg"
                }`}
              >
                {WORDS[k].title} <span className="ml-1 text-xs text-dim">{formatCount(counts[k])}</span>
              </button>
            ))}
          </div>
        </div>
        <p className="text-muted">{words.intro} Todo se procesa en este PC.</p>
      </header>

      <SearchCard />

      {kind === "human" && shown.length > 0 && (
        <div className="flex flex-wrap items-center gap-3">
          <MediaTabs
            value={media}
            counts={mediaCounts}
            onChange={(m) => {
              onMedia(m);
              setUnnamedShown(UNNAMED_STEP);
            }}
          />
          <span className="text-xs text-dim">
            {media === "all"
              ? "Personas de fotos y videos"
              : media === "photos"
                ? "Solo personas que salen en alguna foto"
                : "Solo personas que salen en algún video"}
          </span>
        </div>
      )}

      {named.length > 0 && (
        <section className="flex flex-col gap-3">
          <div className="flex items-center gap-3">
            <h2 className="label">Con nombre · {formatCount(named.length)}</h2>
            {hiddenCount > 0 && (
              <label className="ml-auto flex cursor-pointer items-center gap-2 text-xs text-muted">
                <input type="checkbox" checked={showHidden} onChange={(e) => setShowHidden(e.target.checked)} />
                Mostrar ocultas ({hiddenCount})
              </label>
            )}
          </div>
          <Grid>
            {named.map((g) => (
              <PersonCard key={`p${g.key.id}`} group={g} onOpen={onOpen} />
            ))}
          </Grid>
        </section>
      )}

      {unnamed.length > 0 && (
        <section className="flex flex-col gap-3">
          <div className="flex flex-col gap-0.5">
            <h2 className="label">Sin nombre · {formatCount(unnamed.length)}</h2>
            <p className="text-xs text-dim">Abre un grupo para ponerle nombre, quitar caras que no son o unirlo a alguien.</p>
          </div>
          <Grid>
            {unnamed.slice(0, unnamedShown).map((g) => (
              <PersonCard key={`c${g.key.id}`} group={g} onOpen={onOpen} />
            ))}
          </Grid>
          {unnamed.length > unnamedShown && (
            <button className="btn self-start" onClick={() => setUnnamedShown((n) => n + UNNAMED_STEP * 2)}>
              Mostrar más ({formatCount(unnamed.length - unnamedShown)})
            </button>
          )}
        </section>
      )}

      {groups !== null && shown.length > 0 && visible.length === 0 && (
        <div className="card p-8 text-center text-muted">
          {media === "videos" ? "Nadie sale en tus videos todavía." : "Nadie sale en tus fotos todavía."}
        </div>
      )}

      {groups !== null && shown.length === 0 && (
        <div className="card flex flex-col items-center gap-2 p-8 text-center text-muted">
          <ScanFace size={28} strokeWidth={1.5} className="text-dim" />
          {kind === "human"
            ? "Todavía no hay grupos de caras. Busca caras en una carpeta para empezar."
            : "Todavía no hay grupos de personajes. Las imágenes dibujadas se analizan en la misma búsqueda."}
        </div>
      )}
    </>
  );
}

function Grid({ children }: { children: ReactNode }) {
  return <div className="grid grid-cols-[repeat(auto-fill,minmax(128px,1fr))] gap-3">{children}</div>;
}

function PersonCard({ group, onOpen }: { group: PersonGroup; onOpen: (key: GroupKey) => void }) {
  return (
    <button
      onClick={() => onOpen(group.key)}
      className={`card flex cursor-pointer flex-col gap-2 p-2 text-left hover:border-line-2 hover:bg-panel-2 ${
        group.hidden ? "opacity-60" : ""
      }`}
    >
      <img
        src={faceThumb(group.cover)}
        alt=""
        loading="lazy"
        draggable={false}
        className="aspect-square w-full rounded-md bg-panel-2 object-cover"
      />
      <div className="flex min-w-0 flex-col px-0.5 pb-0.5">
        <span className={`truncate font-medium ${group.name ? "" : "text-muted"}`}>{group.name ?? "Sin nombre"}</span>
        <span className="text-xs text-dim">{mediaCount(group)}</span>
      </div>
    </button>
  );
}

const STEP_LABEL: Record<FacesProgress["step"], string> = {
  models: "Descargando modelos de reconocimiento (una sola vez)",
  loading: "Cargando modelos en la GPU",
  listing: "Listando fotos",
  faces: "Buscando caras en fotos",
  videos: "Buscando caras en videos",
  grouping: "Agrupando por persona",
};

function SearchCard() {
  const recents = useStore((s) => s.prefs.recents);
  const addRecent = useStore((s) => s.addRecent);
  const job = useStore((s) => s.facesJob);
  const setFacesJob = useStore((s) => s.setFacesJob);
  const version = useStore((s) => s.facesVersion);
  const showToast = useStore((s) => s.showToast);
  const [root, setRoot] = useState(recents[0] ?? "");
  const [exists, setExists] = useState<boolean | null>(null);
  const [status, setStatus] = useState<FacesStatus | null>(null);

  useEffect(() => {
    void api.facesStatus().then(setStatus, () => setStatus(null));
  }, [version]);

  useEffect(() => {
    if (!root.trim()) {
      setExists(null);
      return;
    }
    const t = setTimeout(() => void api.checkFolder(root.trim()).then((i) => setExists(i.exists)), 250);
    return () => clearTimeout(t);
  }, [root]);

  const browse = async () => {
    const picked = await open({ directory: true, title: "Elige la carpeta con fotos" });
    if (typeof picked === "string") setRoot(picked);
  };

  const start = async () => {
    const folder = root.trim();
    try {
      await api.facesAnalyze(folder, useStore.getState().prefs.facesVideos);
      setFacesJob({ root: folder, progress: null, startedAt: Date.now() });
      addRecent(folder);
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
  };

  const lib = status?.library;
  return (
    <section className="card flex flex-col gap-4 p-5">
      {job ? (
        <FacesProgressView job={job} />
      ) : (
        <form
          className="flex flex-col gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (exists) void start();
          }}
        >
          <label htmlFor="faces-root" className="label">
            Buscar caras en
          </label>
          <div className="flex gap-2">
            <input
              id="faces-root"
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
              <Play size={16} /> Buscar caras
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
        {lib && (
          <span>
            {formatCount(lib.photos)} imágenes ({formatCount(lib.drawn)} dibujos) y {formatCount(lib.videos)} videos
            analizados · {formatCount(lib.faces)} caras ({formatCount(lib.video_faces)} en videos) y{" "}
            {formatCount(lib.anime_faces)} de personajes ·{" "}
            {formatCount(lib.people)} personas y {formatCount(lib.characters)} personajes con nombre
          </span>
        )}
        {status?.provider && <span className="chip ml-auto">{status.provider}</span>}
        {status && !status.models && (
          <span className="ml-auto">La primera búsqueda descarga los modelos de reconocimiento (≈ 490 MB).</span>
        )}
      </div>
    </section>
  );
}

function FacesProgressView({ job }: { job: FacesJob }) {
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
        <button className="btn h-8 text-xs" onClick={() => void api.facesCancel()}>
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
        {formatDuration(Date.now() - job.startedAt)} transcurridos · si cancelas, lo analizado se conserva
      </span>
    </div>
  );
}

function PersonDetail({
  group,
  media,
  onMedia,
  named,
  onBack,
  onNavigate,
  onChanged,
}: {
  group: PersonGroup;
  media: MediaFilter;
  onMedia: (media: MediaFilter) => void;
  named: PersonGroup[];
  onBack: () => void;
  onNavigate: (key: GroupKey) => void;
  onChanged: () => void;
}) {
  const showToast = useStore((s) => s.showToast);
  const [name, setName] = useState(group.name ?? "");
  const [faces, setFaces] = useState<FaceRef[]>([]);
  const [total, setTotal] = useState(0);
  const [version, setVersion] = useState(0);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [preview, setPreview] = useState<FaceRef | null>(null);
  const [forgetting, setForgetting] = useState(false);
  const [busy, setBusy] = useState(false);
  const person = group.key.kind === "person" ? group.key.id : null;
  const others = named.filter((g) => !sameKey(g.key, group.key));
  const words = WORDS[group.kind];

  useEffect(() => {
    let stale = false;
    api.personFaces(group.key, media, 0, FACES_PAGE).then(
      (page) => {
        if (stale) return;
        setFaces(page.faces);
        setTotal(page.total);
        setSelected(new Set());
      },
      (e) => showToast({ kind: "error", text: String(e) }),
    );
    return () => {
      stale = true;
    };
  }, [group.key, media, version, group.faces, showToast]);

  const more = async () => {
    const page = await api.personFaces(group.key, media, faces.length, FACES_PAGE);
    setFaces([...faces, ...page.faces]);
    setTotal(page.total);
  };

  /** Runs a change, then refreshes the list and this view. */
  const act = async (f: () => Promise<void>) => {
    setBusy(true);
    try {
      await f();
      onChanged();
      setVersion((v) => v + 1);
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
    setBusy(false);
  };

  const saveName = () =>
    act(async () => {
      const id = await api.personName(group.key, name);
      onNavigate({ kind: "person", id });
    });

  const toggle = (id: number) => {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setSelected(next);
  };

  const ids = [...selected];
  const dirty = name.trim() !== "" && name.trim() !== (group.name ?? "");

  return (
    <>
      <button className="btn btn-ghost -ml-2 self-start" onClick={onBack}>
        <ArrowLeft size={16} /> {words.title}
      </button>

      <header className="flex flex-wrap items-center gap-4">
        <img
          src={faceThumb(group.cover)}
          alt=""
          draggable={false}
          className="h-[72px] w-[72px] rounded-xl bg-panel-2 object-cover"
        />
        <form
          className="flex min-w-[280px] grow flex-col gap-1.5"
          onSubmit={(e) => {
            e.preventDefault();
            if (dirty && !busy) void saveName();
          }}
        >
          <div className="flex gap-2">
            <input
              className="input max-w-[360px] text-[15px] font-semibold"
              value={name}
              placeholder={group.kind === "human" ? "¿Quién es?" : "¿Qué personaje es?"}
              aria-label="Nombre"
              onChange={(e) => setName(e.target.value)}
            />
            <button type="submit" className="btn btn-primary h-10" disabled={!dirty || busy}>
              <Check size={16} /> {group.name ? "Renombrar" : "Poner nombre"}
            </button>
          </div>
          <span className="text-xs text-dim">
            {formatCount(group.faces)} caras en {mediaCount(group)}
            {group.name === null && ` · usar el nombre de un ${words.one} que ya existe une los dos grupos`}
          </span>
        </form>
        <div className="flex flex-wrap gap-2">
          {others.length > 0 && (
            <select
              className="input h-9 w-auto"
              value=""
              disabled={busy}
              aria-label={`Unir con otro ${words.one}`}
              onChange={(e) => {
                const into = Number(e.target.value);
                if (into) void act(async () => {
                  await api.personMerge(group.key, into);
                  onNavigate({ kind: "person", id: into });
                });
              }}
            >
              <option value="">Unir con…</option>
              {others.map((g) => (
                <option key={g.key.id} value={g.key.id}>
                  {g.name}
                </option>
              ))}
            </select>
          )}
          {person !== null && (
            <>
              <button
                className="btn h-9"
                disabled={busy}
                onClick={() => void act(() => api.personHide(person, !group.hidden))}
              >
                {group.hidden ? <Eye size={15} /> : <EyeOff size={15} />} {group.hidden ? "Mostrar" : "Ocultar"}
              </button>
              <button className="btn btn-ghost h-9" disabled={busy} onClick={() => setForgetting(true)}>
                Olvidar nombre
              </button>
            </>
          )}
        </div>
      </header>

      <div className="sticky top-0 z-10 -mx-2 flex min-h-12 flex-wrap items-center gap-2 bg-bg px-2 py-2">
        {group.kind === "human" && group.photos > 0 && group.videos > 0 && (
          <MediaTabs
            value={media}
            counts={{ all: group.photos + group.videos, photos: group.photos, videos: group.videos }}
            onChange={onMedia}
          />
        )}
        {selected.size === 0 ? (
          <span className="text-xs text-dim">
            Haz clic en las caras para seleccionarlas; doble clic para ver la foto o el video.
            {person !== null && " Las marcadas con ? se sumaron por parecido."}
          </span>
        ) : (
          <>
            <span className="text-[13px] font-medium">{formatCount(selected.size)} seleccionadas</span>
            <button
              className="btn h-8 text-xs"
              disabled={busy}
              onClick={() => void act(() => api.facesRemove(ids))}
              title="Las caras salen de este grupo y no vuelven a agruparse"
            >
              <UserMinus size={14} /> {words.notThis}
            </button>
            {named.length > 0 && (
              <select
                className="input h-8 w-auto text-xs"
                value=""
                disabled={busy}
                aria-label={`Mover a otro ${words.one}`}
                onChange={(e) => {
                  const to = Number(e.target.value);
                  if (to) void act(() => api.facesMove(ids, to));
                }}
              >
                <option value="">Mover a…</option>
                {named
                  .filter((g) => g.key.id !== person)
                  .map((g) => (
                    <option key={g.key.id} value={g.key.id}>
                      {g.name}
                    </option>
                  ))}
              </select>
            )}
            <button className="btn btn-ghost h-8 text-xs" onClick={() => setSelected(new Set())}>
              Deseleccionar
            </button>
          </>
        )}
        {faces.length > 0 && (
          <button
            className="btn btn-ghost ml-auto h-8 text-xs"
            onClick={() => setSelected(selected.size === faces.length ? new Set() : new Set(faces.map((f) => f.id)))}
          >
            {selected.size === faces.length ? "Ninguna" : "Seleccionar todas"}
          </button>
        )}
      </div>

      <div className="grid grid-cols-[repeat(auto-fill,minmax(104px,1fr))] gap-2">
        {faces.map((f) => {
          const on = selected.has(f.id);
          return (
            <button
              key={f.id}
              onClick={() => toggle(f.id)}
              onDoubleClick={() => setPreview(f)}
              title={f.video_ms === null ? f.path : `${f.path} · ${formatClock(f.video_ms)}`}
              className={`group relative aspect-square cursor-pointer overflow-hidden rounded-lg border-2 bg-panel-2 ${
                on ? "border-accent" : "border-transparent hover:border-line-2"
              }`}
            >
              <img src={faceThumb(f.id)} alt="" loading="lazy" draggable={false} className="h-full w-full object-cover" />
              <span
                className={`absolute top-1.5 left-1.5 flex h-[18px] w-[18px] items-center justify-center rounded border ${
                  on ? "border-accent bg-accent text-accent-ink" : "border-white/60 bg-black/30 opacity-0 group-hover:opacity-100"
                }`}
              >
                {on && <Check size={12} strokeWidth={3} />}
              </span>
              {person !== null && !f.confirmed && (
                <span
                  title="Sumada por parecido"
                  className="absolute top-1.5 right-1.5 rounded bg-black/55 px-1 text-[10px] font-semibold text-white"
                >
                  ?
                </span>
              )}
              {f.video_ms !== null && (
                <span className="absolute bottom-1.5 left-1.5 flex items-center gap-1 rounded bg-black/55 px-1 text-[10px] font-semibold text-white">
                  <Film size={10} /> {formatClock(f.video_ms)}
                </span>
              )}
              <span
                role="button"
                aria-label={f.video_ms === null ? "Ver foto" : "Ver video"}
                onClick={(e) => {
                  e.stopPropagation();
                  setPreview(f);
                }}
                className="absolute right-1.5 bottom-1.5 flex h-6 w-6 items-center justify-center rounded-md bg-black/55 text-white opacity-0 group-hover:opacity-100"
              >
                <Eye size={13} />
              </span>
            </button>
          );
        })}
      </div>
      {faces.length < total && (
        <button className="btn self-start" onClick={() => void more()}>
          Cargar más ({formatCount(total - faces.length)})
        </button>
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
              <button className="btn ml-auto" onClick={() => setPreview(null)}>
                Cerrar
              </button>
            </>
          }
        >
          <div className="h-[62vh]">
            <Preview
              key={preview.id}
              file={{ path: preview.path, size: 0, mtime: 0, kind: preview.video_ms === null ? "image" : "video" }}
              startMs={preview.video_ms ?? undefined}
            />
          </div>
        </Modal>
      )}

      {forgetting && person !== null && (
        <Modal
          title={`Olvidar a ${group.name}`}
          description="Se borra el nombre; sus caras vuelven a los grupos sin nombre. Las fotos no se tocan."
          onClose={() => !busy && setForgetting(false)}
          footer={
            <>
              <button className="btn ml-auto" disabled={busy} onClick={() => setForgetting(false)}>
                Cancelar
              </button>
              <button
                className="btn btn-danger"
                disabled={busy}
                onClick={() =>
                  void act(async () => {
                    await api.personForget(person);
                    setForgetting(false);
                    onBack();
                  })
                }
              >
                Olvidar nombre
              </button>
            </>
          }
        />
      )}
    </>
  );
}
