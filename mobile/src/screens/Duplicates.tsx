import { Check, Loader2, Trash2, Undo2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { api, type DupGroup, fileName, isVideo, media, type Operation, type ScanSession } from "../api";
import { Empty, formatBytes, formatCount, Header, Sheet, useToast } from "../ui";
import { useViewer } from "../viewer";

const GROUPS_STEP = 30;

/** The desktop's last scan as kept on the NAS: review copies and send them to
 * quarantine (inside the NAS), with history to undo. */
export function Duplicates() {
  const toast = useToast();
  const view = useViewer();
  const [session, setSession] = useState<ScanSession | null | undefined>(undefined);
  const [ops, setOps] = useState<Operation[]>([]);
  const [marked, setMarked] = useState<Set<string>>(new Set());
  const [shown, setShown] = useState(GROUPS_STEP);
  const [confirm, setConfirm] = useState<"quarantine" | Operation | null>(null);
  const [busy, setBusy] = useState(false);

  const reload = useCallback(() => {
    api.session().then(setSession, (e) => {
      setSession(null);
      toast({ kind: "error", text: String(e) });
    });
    api.operations().then(setOps, () => setOps([]));
  }, [toast]);
  useEffect(reload, [reload]);

  if (session === undefined) {
    return (
      <Empty>
        <Loader2 className="mx-auto animate-spin" />
      </Empty>
    );
  }
  const groups = session?.groups ?? [];
  const reclaimable = groups.reduce((n, g) => n + g.reclaimable_bytes, 0);
  const sizes = new Map(groups.flatMap((g) => g.files.map((f) => [f.path, f.size] as const)));
  const markedBytes = [...marked].reduce((n, p) => n + (sizes.get(p) ?? 0), 0);

  const toggle = (path: string) => {
    const next = new Set(marked);
    if (next.has(path)) next.delete(path);
    else next.add(path);
    setMarked(next);
  };

  /** Every copy but the first of each exact group (similar ones need a look). */
  const markExact = () => {
    const next = new Set(marked);
    for (const g of groups) if (g.match_kind === "exact") g.files.slice(1).forEach((f) => next.add(f.path));
    setMarked(next);
  };

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    try {
      await f();
    } catch (e) {
      toast({ kind: "error", text: String(e) });
    }
    setBusy(false);
    setConfirm(null);
    reload();
  };

  const pending = ops.filter((o) => o.state === "quarantined");
  return (
    <div className="flex flex-col pb-28">
      <Header title="Duplicados" />
      {groups.length === 0 ? (
        <Empty>No hay duplicados pendientes. Escanea una carpeta desde Dupper en el PC (con la biblioteca en el NAS).</Empty>
      ) : (
        <>
          <div className="flex items-center gap-3 px-4 pb-3">
            <p className="grow text-[13px] text-muted">
              {formatCount(groups.length)} grupos · {formatBytes(reclaimable)} recuperables
            </p>
            <button className="btn h-9 text-[13px]" onClick={markExact}>
              Marcar copias exactas
            </button>
          </div>
          {groups.slice(0, shown).map((g) => (
            <GroupCard
              key={g.id + g.files[0]?.path}
              group={g}
              marked={marked}
              onToggle={toggle}
              onOpen={(i) => view({ items: g.files.map((f) => ({ path: f.path, ms: null })), index: i })}
            />
          ))}
          {groups.length > shown && (
            <button className="btn mx-4 h-11" onClick={() => setShown(shown + GROUPS_STEP)}>
              Ver más grupos ({formatCount(groups.length - shown)})
            </button>
          )}
        </>
      )}

      {ops.length > 0 && (
        <section className="mt-6 flex flex-col gap-2 px-4">
          <h2 className="label">Historial en el NAS</h2>
          {ops.slice(0, 20).map((op) => (
            <div key={op.id} className="card flex items-center gap-3 p-3">
              <div className="flex min-w-0 grow flex-col">
                <span className="text-[14px]">
                  {formatCount(op.files)} archivos · {formatBytes(op.bytes)}
                </span>
                <span className="text-xs text-dim">
                  {new Date(op.created_at * 1000).toLocaleDateString("es-MX")} ·{" "}
                  {op.state === "quarantined" ? "en cuarentena" : op.state === "restored" ? "deshecho" : op.state === "purged" ? "eliminado" : op.state}
                </span>
              </div>
              {op.state === "quarantined" && (
                <>
                  <button
                    aria-label="Deshacer"
                    className="btn h-10 w-10 px-0"
                    disabled={busy}
                    onClick={() =>
                      void run(async () => {
                        const out = await api.undo(op.id);
                        toast({ kind: "ok", text: `${formatCount(out.done)} archivos restaurados` });
                      })
                    }
                  >
                    <Undo2 size={16} />
                  </button>
                  <button aria-label="Vaciar" className="btn h-10 w-10 px-0 text-danger" disabled={busy} onClick={() => setConfirm(op)}>
                    <Trash2 size={16} />
                  </button>
                </>
              )}
            </div>
          ))}
          {pending.length > 0 && <p className="text-xs text-dim">Lo que está en cuarentena se puede deshacer hasta que lo vacíes.</p>}
        </section>
      )}

      {marked.size > 0 && (
        <div
          className="fixed inset-x-0 z-20 flex gap-2 border-t border-line bg-panel px-3 py-3"
          style={{ bottom: "calc(56px + env(safe-area-inset-bottom))" }}
        >
          <button className="btn h-11" onClick={() => setMarked(new Set())}>
            Ninguno
          </button>
          <button className="btn btn-danger h-11 grow" onClick={() => setConfirm("quarantine")}>
            <Trash2 size={17} /> Cuarentena: {formatCount(marked.size)} ({formatBytes(markedBytes)})
          </button>
        </div>
      )}

      {confirm === "quarantine" && (
        <Sheet title="Mandar a cuarentena" onClose={() => !busy && setConfirm(null)}>
          <p className="mb-4 text-[14px] text-muted">
            {formatCount(marked.size)} archivos ({formatBytes(markedBytes)}) se mueven a la cuarentena dentro del NAS. Puedes
            deshacerlo desde el historial.
          </p>
          <button
            className="btn btn-danger h-12 w-full"
            disabled={busy}
            onClick={() =>
              void run(async () => {
                const out = await api.quarantine([...marked]);
                setMarked(new Set());
                toast({
                  kind: out.failed.length ? "warn" : "ok",
                  text: `${formatCount(out.done)} archivos en cuarentena${out.failed.length ? `; ${out.failed.length} con error: ${out.failed[0].message}` : ""}`,
                });
              })
            }
          >
            {busy ? <Loader2 size={18} className="animate-spin" /> : "Mandar a cuarentena"}
          </button>
        </Sheet>
      )}
      {confirm && confirm !== "quarantine" && (
        <Sheet title="Eliminar definitivamente" onClose={() => !busy && setConfirm(null)}>
          <p className="mb-4 text-[14px] text-muted">
            Se borran {formatCount(confirm.files)} archivos ({formatBytes(confirm.bytes)}) de la cuarentena. No se puede deshacer.
          </p>
          <button
            className="btn btn-danger h-12 w-full"
            disabled={busy}
            onClick={() =>
              void run(async () => {
                const out = await api.purge(confirm.id);
                toast({ kind: "ok", text: `${formatCount(out.done)} archivos eliminados` });
              })
            }
          >
            Eliminar definitivamente
          </button>
        </Sheet>
      )}
    </div>
  );
}

function GroupCard({
  group,
  marked,
  onToggle,
  onOpen,
}: {
  group: DupGroup;
  marked: Set<string>;
  onToggle: (path: string) => void;
  onOpen: (index: number) => void;
}) {
  const left = group.files.filter((f) => !marked.has(f.path)).length;
  return (
    <section className="card mx-4 mb-3 flex flex-col">
      <div className="flex items-center gap-2 border-b border-line px-3 py-2 text-xs text-dim">
        <span className={`chip ${group.match_kind === "exact" ? "" : "bg-warn-bg text-warn"}`}>
          {group.match_kind === "exact" ? "Exactos" : "Parecidos"}
        </span>
        {formatCount(group.files.length)} archivos · {formatBytes(group.reclaimable_bytes)}
        {left === 0 && <span className="ml-auto text-warn">deja al menos uno</span>}
      </div>
      {group.files.map((f, i) => {
        const on = marked.has(f.path);
        return (
          <div key={f.path} className="flex items-center gap-3 px-3 py-2">
            <button className="h-14 w-14 shrink-0 overflow-hidden rounded-md bg-panel-2" onClick={() => onOpen(i)}>
              <img src={media.thumb(f.path)} alt="" loading="lazy" className="h-full w-full object-cover" />
            </button>
            <button className="flex min-w-0 grow flex-col text-left" onClick={() => onOpen(i)}>
              <span className="truncate text-[14px]">{fileName(f.path)}</span>
              <span className="truncate text-xs text-dim">
                {formatBytes(f.size)}
                {isVideo(f.path) ? " · video" : ""} · {f.path.split(/[\\/]/).slice(-2, -1)[0]}
              </span>
            </button>
            <button
              aria-label={on ? "Conservar" : "Marcar para cuarentena"}
              onClick={() => onToggle(f.path)}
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
  );
}
