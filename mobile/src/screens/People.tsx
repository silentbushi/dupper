import { ArrowLeft, Film, Loader2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { api, type FaceKind, type FacePage, media, type MediaFilter, type PersonGroup } from "../api";
import { Empty, formatClock, formatCount, Header, MediaChips, useToast } from "../ui";
import { useViewer } from "../viewer";

const PAGE = 120;
const STEP = 60;

function mediaCount(g: PersonGroup): string {
  const parts = [];
  if (g.photos > 0) parts.push(`${formatCount(g.photos)} ${g.photos === 1 ? (g.kind === "human" ? "foto" : "imagen") : g.kind === "human" ? "fotos" : "imágenes"}`);
  if (g.videos > 0) parts.push(`${formatCount(g.videos)} ${g.videos === 1 ? "video" : "videos"}`);
  return parts.join(" · ");
}

export function People() {
  const toast = useToast();
  const [groups, setGroups] = useState<PersonGroup[] | null>(null);
  const [kind, setKind] = useState<FaceKind>("human");
  const [media_, setMedia] = useState<MediaFilter>("all");
  const [open, setOpen] = useState<PersonGroup | null>(null);
  const [shown, setShown] = useState(STEP);

  const reload = useCallback(() => {
    void api.people(false).then(setGroups, (e) => {
      setGroups([]);
      toast({ kind: "error", text: String(e) });
    });
  }, [toast]);
  useEffect(reload, [reload]);

  if (open) {
    return (
      <PersonDetail
        group={open}
        media={open.kind === "human" ? media_ : "all"}
        onBack={() => setOpen(null)}
        onChanged={(next) => {
          reload();
          if (next) setOpen(next);
        }}
      />
    );
  }

  const visible = (groups ?? []).filter(
    (g) => g.kind === kind && (media_ === "all" || kind === "anime" || (media_ === "photos" ? g.photos > 0 : g.videos > 0)),
  );
  const named = visible.filter((g) => g.name !== null);
  const unnamed = visible.filter((g) => g.name === null);

  return (
    <div className="flex flex-col pb-6">
      <Header title={kind === "human" ? "Personas" : "Personajes"}>
        <div className="flex rounded-full border border-line-2 p-0.5">
          {(["human", "anime"] as const).map((k) => (
            <button
              key={k}
              onClick={() => {
                setKind(k);
                setShown(STEP);
              }}
              className={`h-8 rounded-full px-3 text-[13px] font-medium ${kind === k ? "bg-accent-soft text-fg" : "text-muted"}`}
            >
              {k === "human" ? "Personas" : "Personajes"}
            </button>
          ))}
        </div>
      </Header>
      {kind === "human" && (
        <div className="px-4 pb-3">
          <MediaChips value={media_} onChange={setMedia} />
        </div>
      )}
      {groups === null ? (
        <Empty>
          <Loader2 className="mx-auto animate-spin" />
        </Empty>
      ) : visible.length === 0 ? (
        <Empty>No hay grupos todavía. Busca caras desde Dupper en el PC.</Empty>
      ) : (
        <>
          {named.length > 0 && <Section title={`Con nombre · ${formatCount(named.length)}`} groups={named} onOpen={setOpen} />}
          {unnamed.length > 0 && (
            <Section title={`Sin nombre · ${formatCount(unnamed.length)}`} groups={unnamed.slice(0, shown)} onOpen={setOpen} />
          )}
          {unnamed.length > shown && (
            <button className="btn mx-4 mt-2 h-11" onClick={() => setShown(shown + STEP * 2)}>
              Ver más ({formatCount(unnamed.length - shown)})
            </button>
          )}
        </>
      )}
    </div>
  );
}

function Section({ title, groups, onOpen }: { title: string; groups: PersonGroup[]; onOpen: (g: PersonGroup) => void }) {
  return (
    <section className="flex flex-col gap-2 px-4 pb-4">
      <h2 className="label">{title}</h2>
      <div className="grid grid-cols-3 gap-2.5">
        {groups.map((g) => (
          <button key={`${g.key.kind}${g.key.id}`} onClick={() => onOpen(g)} className="flex flex-col gap-1 text-left">
            <img src={media.face(g.cover)} alt="" loading="lazy" className="aspect-square w-full rounded-xl bg-panel-2 object-cover" />
            <span className={`truncate text-[13px] font-medium ${g.name ? "" : "text-muted"}`}>{g.name ?? "Sin nombre"}</span>
            <span className="-mt-1 truncate text-[11px] text-dim">{mediaCount(g)}</span>
          </button>
        ))}
      </div>
    </section>
  );
}

export function PersonDetail({
  group,
  media: mediaFilter,
  onBack,
}: {
  group: PersonGroup;
  media: MediaFilter;
  onBack: () => void;
  onChanged: (next?: PersonGroup) => void;
}) {
  const toast = useToast();
  const view = useViewer();
  const [page, setPage] = useState<FacePage | null>(null);
  const [filter, setFilter] = useState<MediaFilter>(mediaFilter);

  useEffect(() => {
    let stale = false;
    api.personFaces(group.key, filter, 0, PAGE).then(
      (p) => !stale && setPage(p),
      (e) => toast({ kind: "error", text: String(e) }),
    );
    return () => {
      stale = true;
    };
  }, [group.key, filter, toast]);

  const more = async () => {
    if (!page) return;
    const next = await api.personFaces(group.key, filter, page.faces.length, PAGE);
    setPage({ total: next.total, faces: [...page.faces, ...next.faces] });
  };

  const faces = page?.faces ?? [];
  return (
    <div className="flex flex-col pb-6">
      <header className="sticky top-0 z-10 flex items-center gap-2 bg-bg/95 px-2 py-2 backdrop-blur">
        <button aria-label="Volver" className="flex h-11 w-11 items-center justify-center" onClick={onBack}>
          <ArrowLeft size={22} />
        </button>
        <img src={media.face(group.cover)} alt="" className="h-10 w-10 rounded-full object-cover" />
        <div className="flex min-w-0 grow flex-col">
          <span className={`truncate text-[17px] font-semibold ${group.name ? "" : "text-muted"}`}>{group.name ?? "Sin nombre"}</span>
          <span className="text-xs text-dim">{mediaCount(group)}</span>
        </div>
      </header>
      {group.kind === "human" && group.photos > 0 && group.videos > 0 && (
        <div className="px-4 pb-3">
          <MediaChips value={filter} onChange={setFilter} />
        </div>
      )}
      {page === null ? (
        <Empty>
          <Loader2 className="mx-auto animate-spin" />
        </Empty>
      ) : (
        <div className="grid grid-cols-4 gap-1 px-1">
          {faces.map((f, i) => (
            <button
              key={f.id}
              className="relative aspect-square overflow-hidden rounded-md bg-panel-2"
              onClick={() =>
                view({
                  items: faces.map((x) => ({ path: x.path, ms: x.video_ms })),
                  index: i,
                })
              }
            >
              <img src={media.face(f.id)} alt="" loading="lazy" className="h-full w-full object-cover" />
              {f.video_ms !== null && (
                <span className="absolute bottom-1 left-1 flex items-center gap-0.5 rounded bg-black/60 px-1 text-[10px] font-semibold text-white">
                  <Film size={9} /> {formatClock(f.video_ms)}
                </span>
              )}
            </button>
          ))}
        </div>
      )}
      {page && faces.length < page.total && (
        <button className="btn mx-4 mt-3 h-11" onClick={() => void more()}>
          Cargar más ({formatCount(page.total - faces.length)})
        </button>
      )}
    </div>
  );
}
