import { ArrowLeft, Check, Eye, EyeOff, Film, Loader2, Merge, MoreVertical, Pencil, Trash2, UserMinus, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { api, type FaceKind, type FacePage, media, type MediaFilter, type PersonGroup } from "../api";
import { Empty, formatClock, formatCount, Header, MediaChips, Sheet, SheetButton, useToast } from "../ui";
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
        key={`${open.key.kind}${open.key.id}`}
        group={open}
        named={(groups ?? []).filter((g) => g.name !== null && g.kind === open.kind)}
        media={open.kind === "human" ? media_ : "all"}
        onBack={() => setOpen(null)}
        onChanged={(next) => {
          reload();
          if (next === null) setOpen(null);
          else if (next) setOpen(next);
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
  named,
  media: mediaFilter,
  onBack,
  onChanged,
}: {
  group: PersonGroup;
  /** People (or characters) with a name, to merge or move faces into. */
  named: PersonGroup[];
  media: MediaFilter;
  onBack: () => void;
  /** Something changed; `next` is the group to show now (after naming or merging). */
  onChanged: (next?: PersonGroup | null) => void;
}) {
  const toast = useToast();
  const view = useViewer();
  const [page, setPage] = useState<FacePage | null>(null);
  const [filter, setFilter] = useState<MediaFilter>(mediaFilter);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [sheet, setSheet] = useState<"menu" | "name" | "merge" | "move" | null>(null);
  const [name, setName] = useState(group.name ?? "");
  const [version, setVersion] = useState(0);
  const press = useRef<number | null>(null);
  const person = group.key.kind === "person" ? group.key.id : null;
  const others = named.filter((g) => !(g.key.kind === group.key.kind && g.key.id === group.key.id));
  const word = group.kind === "human" ? "persona" : "personaje";

  useEffect(() => {
    let stale = false;
    api.personFaces(group.key, filter, 0, PAGE).then(
      (p) => {
        if (stale) return;
        setPage(p);
        setSelected(new Set());
      },
      (e) => toast({ kind: "error", text: String(e) }),
    );
    return () => {
      stale = true;
    };
  }, [group.key, filter, version, toast]);

  const more = async () => {
    if (!page) return;
    const next = await api.personFaces(group.key, filter, page.faces.length, PAGE);
    setPage({ total: next.total, faces: [...page.faces, ...next.faces] });
  };

  /** Runs a change, then refreshes this view and the list. */
  const act = async (f: () => Promise<PersonGroup | null | void>, done?: string) => {
    setSheet(null);
    try {
      const next = await f();
      if (done) toast({ kind: "ok", text: done });
      setVersion((v) => v + 1);
      onChanged(next === undefined ? undefined : next);
    } catch (e) {
      toast({ kind: "error", text: String(e) });
    }
  };

  const toggle = (id: number) => {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setSelected(next);
  };

  const faces = page?.faces ?? [];
  const ids = [...selected];
  const selecting = selected.size > 0;
  return (
    <div className="flex flex-col pb-24">
      <header className="sticky top-0 z-10 flex items-center gap-2 bg-bg/95 px-2 py-2 backdrop-blur">
        <button aria-label="Volver" className="flex h-11 w-11 items-center justify-center" onClick={onBack}>
          <ArrowLeft size={22} />
        </button>
        <img src={media.face(group.cover)} alt="" className="h-10 w-10 rounded-full object-cover" />
        <button className="flex min-w-0 grow flex-col text-left" onClick={() => setSheet("name")}>
          <span className={`truncate text-[17px] font-semibold ${group.name ? "" : "text-muted"}`}>{group.name ?? "Toca para ponerle nombre"}</span>
          <span className="text-xs text-dim">{mediaCount(group)}</span>
        </button>
        <button aria-label="Más opciones" className="flex h-11 w-11 items-center justify-center" onClick={() => setSheet("menu")}>
          <MoreVertical size={20} />
        </button>
      </header>
      {group.kind === "human" && group.photos > 0 && group.videos > 0 && (
        <div className="px-4 pb-3">
          <MediaChips value={filter} onChange={setFilter} />
        </div>
      )}
      {!selecting && faces.length > 0 && <p className="px-4 pb-2 text-xs text-dim">Mantén pulsada una cara para seleccionar.</p>}
      {page === null ? (
        <Empty>
          <Loader2 className="mx-auto animate-spin" />
        </Empty>
      ) : (
        <div className="grid grid-cols-4 gap-1 px-1">
          {faces.map((f, i) => {
            const on = selected.has(f.id);
            return (
              <button
                key={f.id}
                className={`relative aspect-square overflow-hidden rounded-md bg-panel-2 ${on ? "ring-3 ring-accent" : ""}`}
                onTouchStart={() => {
                  press.current = window.setTimeout(() => {
                    press.current = null;
                    toggle(f.id);
                  }, 450);
                }}
                onTouchEnd={() => {
                  if (press.current !== null) window.clearTimeout(press.current);
                }}
                onContextMenu={(e) => e.preventDefault()}
                onClick={() => {
                  if (press.current === null && !selecting) return; // the long press already toggled
                  if (selecting) toggle(f.id);
                  else view({ items: faces.map((x) => ({ path: x.path, ms: x.video_ms })), index: i });
                }}
              >
                <img src={media.face(f.id)} alt="" loading="lazy" className="h-full w-full object-cover" />
                {f.video_ms !== null && (
                  <span className="absolute bottom-1 left-1 flex items-center gap-0.5 rounded bg-black/60 px-1 text-[10px] font-semibold text-white">
                    <Film size={9} /> {formatClock(f.video_ms)}
                  </span>
                )}
                {on && (
                  <span className="absolute top-1 right-1 flex h-5 w-5 items-center justify-center rounded-full bg-accent text-accent-ink">
                    <Check size={13} strokeWidth={3} />
                  </span>
                )}
              </button>
            );
          })}
        </div>
      )}
      {page && faces.length < page.total && (
        <button className="btn mx-4 mt-3 h-11" onClick={() => void more()}>
          Cargar más ({formatCount(page.total - faces.length)})
        </button>
      )}

      {selecting && (
        <div
          className="fixed inset-x-0 z-20 flex gap-2 border-t border-line bg-panel px-3 py-3"
          style={{ bottom: "calc(56px + env(safe-area-inset-bottom))" }}
        >
          <button className="btn h-11 px-3" onClick={() => setSelected(new Set())} aria-label="Cancelar selección">
            <X size={18} />
          </button>
          <button
            className="btn h-11 grow text-danger"
            onClick={() => void act(() => api.facesRemove(ids), `${formatCount(ids.length)} caras quitadas`)}
          >
            <UserMinus size={17} /> No es {group.kind === "human" ? "esta persona" : "este personaje"}
          </button>
          {others.length > 0 && (
            <button className="btn h-11 px-3" onClick={() => setSheet("move")}>
              Mover…
            </button>
          )}
        </div>
      )}

      {sheet === "menu" && (
        <Sheet onClose={() => setSheet(null)}>
          <SheetButton onClick={() => setSheet("name")}>
            <Pencil size={18} /> {group.name ? "Cambiar nombre" : "Poner nombre"}
          </SheetButton>
          {others.length > 0 && (
            <SheetButton onClick={() => setSheet("merge")}>
              <Merge size={18} /> Unir con otro {word}…
            </SheetButton>
          )}
          {person !== null && (
            <>
              <SheetButton onClick={() => void act(() => api.personHide(person, !group.hidden), group.hidden ? "Se muestra de nuevo" : "Ocultado")}>
                {group.hidden ? <Eye size={18} /> : <EyeOff size={18} />} {group.hidden ? "Mostrar" : "Ocultar"}
              </SheetButton>
              <SheetButton danger onClick={() => void act(async () => {
                await api.personForget(person);
                return null;
              }, "Nombre olvidado")}>
                <Trash2 size={18} /> Olvidar nombre
              </SheetButton>
            </>
          )}
        </Sheet>
      )}
      {sheet === "name" && (
        <Sheet title={group.name ? "Cambiar nombre" : "¿Quién es?"} onClose={() => setSheet(null)}>
          <form
            className="flex flex-col gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              const n = name.trim();
              if (!n) return;
              void act(async () => {
                const id = await api.personName(group.key, n);
                return { ...group, key: { kind: "person", id }, name: n };
              }, "Nombre guardado");
            }}
          >
            <input className="input h-12 text-[16px]" autoFocus value={name} onChange={(e) => setName(e.target.value)} placeholder="Nombre" />
            <p className="text-xs text-dim">Si ya existe {group.kind === "human" ? "una persona" : "un personaje"} con ese nombre, se unen.</p>
            <button type="submit" className="btn btn-primary h-12" disabled={!name.trim()}>
              Guardar
            </button>
          </form>
        </Sheet>
      )}
      {(sheet === "merge" || sheet === "move") && (
        <Sheet title={sheet === "merge" ? `Unir con…` : `Mover ${formatCount(ids.length)} caras a…`} onClose={() => setSheet(null)}>
          {others.map((g) => (
            <SheetButton
              key={g.key.id}
              onClick={() =>
                void act(async () => {
                  if (sheet === "merge") {
                    await api.personMerge(group.key, g.key.id);
                    return g;
                  }
                  await api.facesMove(ids, g.key.id);
                }, sheet === "merge" ? `Unido con ${g.name}` : `Movidas a ${g.name}`)
              }
            >
              <img src={media.face(g.cover)} alt="" className="h-9 w-9 rounded-full object-cover" /> {g.name}
            </SheetButton>
          ))}
        </Sheet>
      )}
    </div>
  );
}
