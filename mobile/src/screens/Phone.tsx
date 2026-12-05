import { invoke } from "@tauri-apps/api/core";
import { Check, Film, Loader2, Search as SearchIcon, Trash2 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { media } from "../api";
import { Empty, formatBytes, formatCount, Header, Sheet, useToast } from "../ui";

/** A photo or video on the phone (MediaStore). */
export interface PhoneItem {
  id: number;
  video: boolean;
  name: string;
  size: number;
  /** Milliseconds since the epoch: when it was taken, or modified. */
  date: number;
  width: number;
  height: number;
  album: string;
  mime: string;
}

type Ref = { id: number; video: boolean };
const ref = (i: PhoneItem): Ref => ({ id: i.id, video: i.video });
const key = (i: PhoneItem) => `${i.video ? "v" : "i"}${i.id}`;
const thumb = (i: PhoneItem, size = 256) => media.phone(key(i), size);

const phoneApi = {
  media: () => invoke<{ items: PhoneItem[] }>("phone_media"),
  hashes: (items: Ref[]) => invoke<{ hashes: string[] }>("phone_hashes", { items }),
  imageHashes: (items: Ref[]) => invoke<{ hashes: string[] }>("phone_image_hashes", { items }),
  trash: (items: Ref[]) => invoke<{ done: boolean }>("phone_trash", { items }),
  open: (i: PhoneItem) => invoke<void>("phone_open", { id: i.id, video: i.video }),
};

/** Duplicates found on the phone, kept while the app runs. */
interface PhoneGroup {
  kind: "exact" | "similar";
  items: PhoneItem[];
}
let cachedGroups: PhoneGroup[] | null = null;

const MONTH = new Intl.DateTimeFormat("es-MX", { month: "long", year: "numeric" });

export function Phone() {
  const toast = useToast();
  const [items, setItems] = useState<PhoneItem[] | null>(null);
  const [tab, setTab] = useState<"photos" | "dupes">("photos");
  const [shown, setShown] = useState(240);

  const reload = () =>
    phoneApi.media().then(
      (r) => setItems(r.items.sort((a, b) => b.date - a.date)),
      (e) => {
        setItems([]);
        toast({ kind: "error", text: String(e) });
      },
    );
  useEffect(() => {
    void reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const months = useMemo(() => {
    const out: { label: string; items: PhoneItem[] }[] = [];
    for (const i of (items ?? []).slice(0, shown)) {
      const label = MONTH.format(new Date(i.date));
      if (out.length === 0 || out[out.length - 1].label !== label) out.push({ label, items: [] });
      out[out.length - 1].items.push(i);
    }
    return out;
  }, [items, shown]);

  return (
    <div className="flex flex-col pb-6">
      <Header title="Este teléfono">
        <div className="flex rounded-full border border-line-2 p-0.5">
          {(["photos", "dupes"] as const).map((t) => (
            <button
              key={t}
              onClick={() => setTab(t)}
              className={`h-8 rounded-full px-3 text-[13px] font-medium ${tab === t ? "bg-accent-soft text-fg" : "text-muted"}`}
            >
              {t === "photos" ? "Fotos" : "Duplicados"}
            </button>
          ))}
        </div>
      </Header>
      {items === null ? (
        <Empty>
          <Loader2 className="mx-auto animate-spin" />
        </Empty>
      ) : items.length === 0 ? (
        <Empty>No hay fotos en el teléfono, o falta el permiso para verlas.</Empty>
      ) : tab === "photos" ? (
        <>
          <p className="px-4 pb-2 text-xs text-dim">
            {formatCount(items.filter((i) => !i.video).length)} fotos y {formatCount(items.filter((i) => i.video).length)} videos ·{" "}
            {formatBytes(items.reduce((n, i) => n + i.size, 0))}
          </p>
          {months.map((m) => (
            <section key={m.label} className="pb-3">
              <h2 className="label px-4 pb-1.5 capitalize">{m.label}</h2>
              <div className="grid grid-cols-4 gap-0.5">
                {m.items.map((i) => (
                  <button key={key(i)} className="relative aspect-square bg-panel-2" onClick={() => void phoneApi.open(i)}>
                    <img src={thumb(i)} alt="" loading="lazy" className="h-full w-full object-cover" />
                    {i.video && (
                      <span className="absolute right-1 bottom-1 rounded bg-black/60 p-0.5 text-white">
                        <Film size={11} />
                      </span>
                    )}
                  </button>
                ))}
              </div>
            </section>
          ))}
          {items.length > shown && (
            <button className="btn mx-4 h-11" onClick={() => setShown(shown + 480)}>
              Ver más ({formatCount(items.length - shown)})
            </button>
          )}
        </>
      ) : (
        <PhoneDuplicates items={items} onTrashed={() => void reload()} />
      )}
    </div>
  );
}

/** Groups of 64-bit hashes (hex) within `max` differing bits. */
function similarGroups(hashes: { i: number; h: string }[], max: number): number[][] {
  const parsed = hashes.map(({ i, h }) => ({ i, hi: parseInt(h.slice(0, 8), 16) >>> 0, lo: parseInt(h.slice(8), 16) >>> 0 }));
  const pop = (x: number) => {
    x -= (x >>> 1) & 0x55555555;
    x = (x & 0x33333333) + ((x >>> 2) & 0x33333333);
    return (((x + (x >>> 4)) & 0x0f0f0f0f) * 0x01010101) >>> 24;
  };
  const parent = parsed.map((_, k) => k);
  const root = (k: number): number => (parent[k] === k ? k : (parent[k] = root(parent[k])));
  for (let a = 0; a < parsed.length; a++) {
    for (let b = a + 1; b < parsed.length; b++) {
      if (pop(parsed[a].hi ^ parsed[b].hi) + pop(parsed[a].lo ^ parsed[b].lo) <= max) parent[root(a)] = root(b);
    }
  }
  const groups = new Map<number, number[]>();
  parsed.forEach((p, k) => groups.set(root(k), [...(groups.get(root(k)) ?? []), p.i]));
  return [...groups.values()].filter((g) => g.length > 1);
}

function PhoneDuplicates({ items, onTrashed }: { items: PhoneItem[]; onTrashed: () => void }) {
  const toast = useToast();
  const [groups, setGroups] = useState<PhoneGroup[] | null>(cachedGroups);
  const [progress, setProgress] = useState<string | null>(null);
  const [marked, setMarked] = useState<Set<string>>(new Set());
  const [confirm, setConfirm] = useState(false);

  const find = async () => {
    try {
      // Exact: same size first, then the same SHA-256.
      const bySize = new Map<number, PhoneItem[]>();
      for (const i of items) bySize.set(i.size, [...(bySize.get(i.size) ?? []), i]);
      const candidates = [...bySize.values()].filter((g) => g.length > 1).flat();
      const exact = new Map<string, PhoneItem[]>();
      for (let k = 0; k < candidates.length; k += 40) {
        setProgress(`Comparando copias exactas: ${formatCount(k)} de ${formatCount(candidates.length)}`);
        const chunk = candidates.slice(k, k + 40);
        const { hashes } = await phoneApi.hashes(chunk.map(ref));
        chunk.forEach((i, n) => {
          if (hashes[n]) exact.set(hashes[n], [...(exact.get(hashes[n]) ?? []), i]);
        });
      }
      const exactGroups = [...exact.values()].filter((g) => g.length > 1);
      const inExact = new Set(exactGroups.flat().map(key));

      // Similar photos: nearby difference hashes.
      const photos = items.filter((i) => !i.video);
      const found: { i: number; h: string }[] = [];
      for (let k = 0; k < photos.length; k += 100) {
        setProgress(`Buscando fotos parecidas: ${formatCount(k)} de ${formatCount(photos.length)}`);
        const chunk = photos.slice(k, k + 100);
        const { hashes } = await phoneApi.imageHashes(chunk.map(ref));
        chunk.forEach((_, n) => hashes[n] && found.push({ i: k + n, h: hashes[n] }));
      }
      const similar = similarGroups(found, 5)
        .map((g) => g.map((n) => photos[n]))
        // A group that's all one exact group adds nothing.
        .filter((g) => g.some((i) => !inExact.has(key(i))));
      const result: PhoneGroup[] = [
        ...exactGroups.map((g) => ({ kind: "exact" as const, items: g.sort((a, b) => a.date - b.date) })),
        ...similar.map((g) => ({ kind: "similar" as const, items: g.sort((a, b) => b.width * b.height - a.width * a.height) })),
      ];
      cachedGroups = result;
      setGroups(result);
    } catch (e) {
      toast({ kind: "error", text: String(e) });
    }
    setProgress(null);
  };

  const toggle = (i: PhoneItem) => {
    const next = new Set(marked);
    if (next.has(key(i))) next.delete(key(i));
    else next.add(key(i));
    setMarked(next);
  };
  const markExact = () => {
    const next = new Set(marked);
    for (const g of groups ?? []) if (g.kind === "exact") g.items.slice(1).forEach((i) => next.add(key(i)));
    setMarked(next);
  };
  const markedItems = items.filter((i) => marked.has(key(i)));

  if (progress) {
    return (
      <div className="flex flex-col items-center gap-3 px-6 py-16 text-center text-muted">
        <Loader2 className="animate-spin text-accent" />
        {progress}
      </div>
    );
  }
  if (!groups) {
    return (
      <div className="flex flex-col items-center gap-4 px-6 py-12 text-center">
        <p className="text-muted">
          Busca copias exactas y fotos parecidas entre las {formatCount(items.length)} del teléfono. Todo se hace en el
          teléfono, sin subir nada.
        </p>
        <button className="btn btn-primary h-12 px-6" onClick={() => void find()}>
          <SearchIcon size={18} /> Buscar duplicados
        </button>
      </div>
    );
  }
  return (
    <div className="flex flex-col pb-24">
      <div className="flex items-center gap-3 px-4 pb-3">
        <p className="grow text-[13px] text-muted">
          {formatCount(groups.filter((g) => g.kind === "exact").length)} grupos exactos ·{" "}
          {formatCount(groups.filter((g) => g.kind === "similar").length)} parecidos
        </p>
        <button className="btn h-9 text-[13px]" onClick={markExact}>
          Marcar copias exactas
        </button>
      </div>
      {groups.length === 0 && <Empty>No hay duplicados en el teléfono.</Empty>}
      {groups.map((g) => (
        <section key={g.items.map(key).join()} className="card mx-4 mb-3 flex flex-col">
          <div className="border-b border-line px-3 py-2 text-xs text-dim">
            <span className={`chip ${g.kind === "exact" ? "" : "bg-warn-bg text-warn"}`}>{g.kind === "exact" ? "Exactos" : "Parecidos"}</span>
          </div>
          {g.items.map((i) => {
            const on = marked.has(key(i));
            return (
              <div key={key(i)} className="flex items-center gap-3 px-3 py-2">
                <button className="h-14 w-14 shrink-0 overflow-hidden rounded-md bg-panel-2" onClick={() => void phoneApi.open(i)}>
                  <img src={thumb(i)} alt="" loading="lazy" className="h-full w-full object-cover" />
                </button>
                <div className="flex min-w-0 grow flex-col">
                  <span className="truncate text-[14px]">{i.name}</span>
                  <span className="truncate text-xs text-dim">
                    {formatBytes(i.size)} · {i.width}×{i.height} · {i.album}
                  </span>
                </div>
                <button
                  aria-label={on ? "Conservar" : "Marcar para la papelera"}
                  onClick={() => toggle(i)}
                  className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border ${
                    on ? "border-danger-strong bg-danger-strong text-white" : "border-line-2 text-dim"
                  }`}
                >
                  {on ? <Trash2 size={15} /> : <Check size={15} />}
                </button>
              </div>
            );
          })}
        </section>
      ))}
      {marked.size > 0 && (
        <div
          className="fixed inset-x-0 z-20 flex gap-2 border-t border-line bg-panel px-3 py-3"
          style={{ bottom: "calc(56px + env(safe-area-inset-bottom))" }}
        >
          <button className="btn h-11" onClick={() => setMarked(new Set())}>
            Ninguno
          </button>
          <button className="btn btn-danger h-11 grow" onClick={() => setConfirm(true)}>
            <Trash2 size={17} /> Papelera: {formatCount(marked.size)} ({formatBytes(markedItems.reduce((n, i) => n + i.size, 0))})
          </button>
        </div>
      )}
      {confirm && (
        <Sheet title="Mover a la papelera" onClose={() => setConfirm(false)}>
          <p className="mb-4 text-[14px] text-muted">
            Android te pedirá confirmar. Lo que mandes a la papelera se puede recuperar durante 30 días desde la app de
            Galería.
          </p>
          <button
            className="btn btn-danger h-12 w-full"
            onClick={async () => {
              setConfirm(false);
              try {
                const r = await phoneApi.trash(markedItems.map(ref));
                if (r.done) {
                  toast({ kind: "ok", text: `${formatCount(markedItems.length)} archivos en la papelera` });
                  const gone = new Set(markedItems.map(key));
                  const next = (groups ?? [])
                    .map((g) => ({ ...g, items: g.items.filter((i) => !gone.has(key(i))) }))
                    .filter((g) => g.items.length > 1);
                  cachedGroups = next;
                  setGroups(next);
                  setMarked(new Set());
                  onTrashed();
                }
              } catch (e) {
                toast({ kind: "error", text: String(e) });
              }
            }}
          >
            Continuar
          </button>
        </Sheet>
      )}
    </div>
  );
}
