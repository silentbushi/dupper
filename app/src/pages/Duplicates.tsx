import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { ChevronLeft, ChevronRight, Eye, FileImage, FileVideo, FolderOpen, Sparkles, Trash2, Undo2 } from "lucide-react";
import { type ReactNode, useMemo, useState } from "react";
import { Modal } from "../components/Modal";
import { formatBadge, Preview } from "../components/Preview";
import { api, type DupGroup, type FileEntry, type MatchKind, type MediaKind } from "../lib/api";
import {
  dirName,
  fileName,
  formatBitrate,
  formatBytes,
  formatClock,
  formatCount,
  formatMtime,
  relativeTo,
} from "../lib/format";
import { useStore } from "../store";
import { RulesModal } from "./RulesModal";

type KindFilter = "all" | MediaKind;
type MatchFilter = "all" | MatchKind;

export function Duplicates() {
  const session = useStore((s) => s.session);
  const selection = useStore((s) => s.selection);
  const setSelection = useStore((s) => s.setSelection);
  const setPage = useStore((s) => s.setPage);
  const [kindFilter, setKindFilter] = useState<KindFilter>("all");
  const [matchFilter, setMatchFilter] = useState<MatchFilter>("all");
  const [current, setCurrent] = useState<string | null>(null);
  const [rulesOpen, setRulesOpen] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);

  const groups = useMemo(
    () =>
      (session?.groups ?? []).filter(
        (g) => (kindFilter === "all" || g.kind === kindFilter) && (matchFilter === "all" || g.match_kind === matchFilter),
      ),
    [session, kindFilter, matchFilter],
  );
  const sizes = useMemo(() => {
    const m = new Map<string, number>();
    session?.groups.forEach((g) => g.files.forEach((f) => m.set(f.path, f.size)));
    return m;
  }, [session]);

  if (!session) {
    return (
      <Empty title="Aún no hay resultados" text="Escanea una carpeta para encontrar duplicados.">
        <button className="btn btn-primary" onClick={() => setPage("scan")}>
          Ir a Escanear
        </button>
      </Empty>
    );
  }
  if (session.groups.length === 0) {
    return <Empty title="Sin duplicados" text={`No quedan copias en ${session.summary.root}.`} />;
  }

  const index = Math.max(0, groups.findIndex((g) => g.id === current));
  const group = groups[index] as DupGroup | undefined;
  const selectedBytes = [...selection].reduce((sum, p) => sum + (sizes.get(p) ?? 0), 0);
  const all = session.groups;
  const kindCounts = {
    all: all.length,
    image: all.filter((g) => g.kind === "image").length,
    video: all.filter((g) => g.kind === "video").length,
  };
  const matchCounts = {
    all: all.length,
    exact: all.filter((g) => g.match_kind === "exact").length,
    similar: all.filter((g) => g.match_kind === "similar").length,
  };

  return (
    <div className="flex h-full flex-col">
      <header className="flex flex-wrap items-end justify-between gap-4 px-9 pt-7 pb-4">
        <div className="flex flex-col gap-1">
          <h1 className="text-[22px] font-semibold tracking-tight">Duplicados</h1>
          <p className="text-muted">
            {formatCount(session.summary.exact_groups)} grupos exactos
            {session.summary.similar_searched && ` · ${formatCount(session.summary.similar_groups)} similares`} ·{" "}
            <span className="text-accent">{formatBytes(session.summary.reclaimable_bytes)} recuperables</span>
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          {session.summary.similar_searched && (
            <Segmented
              value={matchFilter}
              onChange={setMatchFilter}
              options={[
                ["all", `Todos · ${matchCounts.all}`],
                ["exact", `Exactos · ${matchCounts.exact}`],
                ["similar", `Similares · ${matchCounts.similar}`],
              ]}
            />
          )}
          <Segmented
            value={kindFilter}
            onChange={setKindFilter}
            options={[
              ["all", `Todo · ${kindCounts.all}`],
              ["image", `Fotos · ${kindCounts.image}`],
              ["video", `Videos · ${kindCounts.video}`],
            ]}
          />
        </div>
      </header>

      <div className="flex min-h-0 grow gap-4 px-9">
        <aside aria-label="Grupos" className="card w-[320px] shrink-0 overflow-auto p-1.5">
          {groups.map((g) => (
            <GroupRow key={g.id} group={g} active={g === group} onClick={() => setCurrent(g.id)} />
          ))}
          {groups.length === 0 && <p className="p-4 text-center text-muted">Ningún grupo con este filtro.</p>}
        </aside>
        <section className="card min-w-0 grow overflow-auto">
          {group && (
            <GroupDetail
              key={group.id}
              group={group}
              root={session.summary.root}
              position={`${index + 1} de ${groups.length}`}
              onPrev={index > 0 ? () => setCurrent(groups[index - 1].id) : undefined}
              onNext={index < groups.length - 1 ? () => setCurrent(groups[index + 1].id) : undefined}
            />
          )}
        </section>
      </div>

      <footer className="flex flex-wrap items-center gap-2 px-9 py-4">
        <span className="mr-auto text-muted">
          {selection.size > 0 ? (
            <>
              <span className="font-semibold text-fg">{formatCount(selection.size)} archivos marcados</span> ·{" "}
              {formatBytes(selectedBytes)}
            </>
          ) : (
            "Marca copias para borrar, o usa la auto-selección por reglas."
          )}
        </span>
        <button className="btn" onClick={() => setRulesOpen(true)}>
          <Sparkles size={16} /> Auto-seleccionar…
        </button>
        <button className="btn btn-ghost" disabled={selection.size === 0} onClick={() => setSelection([])}>
          Desmarcar todo
        </button>
        <button className="btn btn-danger" disabled={selection.size === 0} onClick={() => setConfirmOpen(true)}>
          <Trash2 size={16} /> Mover a cuarentena ({formatBytes(selectedBytes)})
        </button>
      </footer>

      {rulesOpen && <RulesModal onClose={() => setRulesOpen(false)} />}
      {confirmOpen && (
        <ConfirmQuarantine
          root={session.summary.root}
          count={selection.size}
          bytes={selectedBytes}
          onClose={() => setConfirmOpen(false)}
        />
      )}
    </div>
  );
}

function Segmented<T extends string>(props: { value: T; onChange: (v: T) => void; options: [T, string][] }) {
  return (
    <div role="tablist" className="flex gap-1 rounded-lg border border-line bg-panel p-1">
      {props.options.map(([value, label]) => (
        <button
          key={value}
          role="tab"
          aria-selected={props.value === value}
          onClick={() => props.onChange(value)}
          className={`h-7 cursor-pointer rounded-md px-3 text-xs font-medium ${
            props.value === value ? "bg-control-hover text-fg" : "text-muted hover:text-fg"
          }`}
        >
          {label}
        </button>
      ))}
    </div>
  );
}

function GroupRow({ group, active, onClick }: { group: DupGroup; active: boolean; onClick: () => void }) {
  const selection = useStore((s) => s.selection);
  const keepers = useStore((s) => s.keepers);
  const keeper = group.files.find((f) => keepers.has(f.path)) ?? group.files[0];
  const marked = group.files.filter((f) => selection.has(f.path)).length;
  const Icon = group.kind === "video" ? FileVideo : FileImage;
  const similar = group.match_kind === "similar";

  return (
    <button
      onClick={onClick}
      className={`flex w-full cursor-pointer items-center gap-3 rounded-md px-2.5 py-2 text-left ${
        active ? "bg-accent-soft" : "hover:bg-control"
      }`}
    >
      <Icon size={16} className={active ? "shrink-0 text-accent" : "shrink-0 text-dim"} />
      <div className="flex min-w-0 grow flex-col">
        <span className="truncate font-medium">{fileName(keeper.path)}</span>
        <span className="flex items-center gap-1.5 text-xs text-dim">
          {similar && <span className="rounded bg-[#2a2440] px-1.5 text-[10px] font-semibold text-[#c4b5fd]">SIMILAR</span>}
          {similar ? `${group.files.length} versiones` : `${group.files.length} copias · ${formatBytes(group.size)} c/u`}
        </span>
      </div>
      <div className="flex shrink-0 flex-col items-end">
        <span className="text-xs font-semibold text-accent">{formatBytes(group.reclaimable_bytes)}</span>
        {marked > 0 && <span className="text-[11px] text-danger">{marked} marcados</span>}
      </div>
    </button>
  );
}

interface DetailProps {
  group: DupGroup;
  root: string;
  position: string;
  onPrev?: () => void;
  onNext?: () => void;
}

function GroupDetail({ group, root, position, onPrev, onNext }: DetailProps) {
  const selection = useStore((s) => s.selection);
  const keepers = useStore((s) => s.keepers);
  const setSelection = useStore((s) => s.setSelection);
  const toggleSelected = useStore((s) => s.toggleSelected);
  const showToast = useStore((s) => s.showToast);
  const similar = group.match_kind === "similar";

  // Best values in the group, highlighted on each card.
  const best = {
    pixels: Math.max(...group.files.map(pixels)),
    bitrate: Math.max(...group.files.map((f) => f.video?.bitrate ?? 0)),
  };

  const toggle = (f: FileEntry) => {
    const wouldMarkAll = !selection.has(f.path) && group.files.every((x) => x.path === f.path || selection.has(x.path));
    if (wouldMarkAll) {
      showToast({ kind: "warn", text: "Conserva al menos una copia de cada grupo." });
      return;
    }
    toggleSelected(f.path);
  };

  const keepRecommended = () => {
    const next = new Set(selection);
    group.files.forEach((f) => (keepers.has(f.path) ? next.delete(f.path) : next.add(f.path)));
    setSelection(next);
  };
  const unmarkGroup = () => {
    const next = new Set(selection);
    group.files.forEach((f) => next.delete(f.path));
    setSelection(next);
  };

  return (
    <div className="flex flex-col gap-4 p-5">
      <div className="flex flex-wrap items-center gap-2">
        <div className="mr-auto flex flex-col">
          <span className="label">Grupo {position}</span>
          <span className="text-muted">
            {similar ? (
              `${group.files.length} versiones de ${group.kind === "video" ? "el mismo video" : "la misma imagen"}`
            ) : (
              <>
                {group.files.length} copias idénticas de {formatBytes(group.size)} ·{" "}
                <span className="font-mono text-xs" title={group.id}>
                  BLAKE3 {group.id.slice(0, 12)}…
                </span>
              </>
            )}
          </span>
        </div>
        <button className="btn h-8 text-xs" onClick={keepRecommended}>
          Conservar solo el recomendado
        </button>
        <button className="btn btn-ghost h-8 text-xs" onClick={unmarkGroup}>
          Desmarcar grupo
        </button>
        <button aria-label="Grupo anterior" className="btn h-8 w-8 px-0" disabled={!onPrev} onClick={onPrev}>
          <ChevronLeft size={16} />
        </button>
        <button aria-label="Grupo siguiente" className="btn h-8 w-8 px-0" disabled={!onNext} onClick={onNext}>
          <ChevronRight size={16} />
        </button>
      </div>

      {similar && (
        <div className="flex items-start gap-2.5 rounded-lg border border-[#3b3360] bg-[#1a1726] p-3 text-[#ddd6fe]">
          <Eye size={16} className="mt-px shrink-0 text-[#c4b5fd]" />
          <span className="text-xs">
            Contenido parecido, no idéntico (recomprimido o en otra resolución).{" "}
            {group.kind === "video" ? "Reprodúcelos" : "Compáralos"} antes de borrar: la auto-selección nunca marca estos
            grupos.
          </span>
        </div>
      )}

      <div className="grid grid-cols-[repeat(auto-fill,minmax(280px,1fr))] gap-3">
        {group.files.map((f) => {
          const marked = selection.has(f.path);
          const recommended = keepers.has(f.path);
          const v = f.video;
          return (
            <article
              key={f.path}
              className={`flex flex-col overflow-hidden rounded-lg border ${
                marked
                  ? "border-danger-line bg-danger-bg"
                  : recommended
                    ? "border-accent-line bg-panel-2"
                    : "border-line-2 bg-panel-2"
              }`}
            >
              <div className="relative h-56 bg-[#0b0e10]">
                <Preview file={f} />
                <div className="pointer-events-none absolute top-2 left-2 flex gap-1.5">
                  <span className="chip bg-[rgba(14,17,19,0.85)]">{formatBadge(f.path)}</span>
                  {recommended && <span className="chip bg-accent text-accent-ink">Recomendado conservar</span>}
                  {marked && <span className="chip bg-danger-strong text-white">A cuarentena</span>}
                </div>
              </div>
              <div className="flex flex-col gap-2 p-3">
                <span className="selectable font-medium break-all">{fileName(f.path)}</span>
                <span className="selectable font-mono text-xs break-all text-muted" title={f.path}>
                  {relativeTo(root, dirName(f.path)) || "(raíz)"}
                </span>
                <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5 text-xs">
                  <Meta label="Tamaño">{formatBytes(f.size)}</Meta>
                  {v && (
                    <>
                      <Meta label="Resolución" best={similar && v.width * v.height === best.pixels}>
                        {v.width}×{v.height}
                      </Meta>
                      <Meta label="Bitrate" best={similar && v.bitrate === best.bitrate}>
                        {formatBitrate(v.bitrate)}
                      </Meta>
                      <Meta label="Duración">{formatClock(v.duration_ms)}</Meta>
                      <Meta label="Códec">{v.codec.toUpperCase() || "—"}</Meta>
                    </>
                  )}
                  {f.image && (
                    <>
                      <Meta label="Resolución" best={similar && pixels(f) === best.pixels}>
                        {f.image.width}×{f.image.height}
                      </Meta>
                      {f.image.taken_at && <Meta label="Capturada">{f.image.taken_at}</Meta>}
                      {f.image.camera && <Meta label="Cámara">{f.image.camera}</Meta>}
                    </>
                  )}
                  <Meta label="Modificado">{formatMtime(f.mtime)}</Meta>
                </dl>
                <div className="mt-1 flex gap-2">
                  <button
                    className={`btn h-8 grow text-xs ${marked ? "" : "border-danger-line text-danger"}`}
                    onClick={() => toggle(f)}
                  >
                    {marked ? (
                      <>
                        <Undo2 size={14} /> Conservar
                      </>
                    ) : (
                      <>
                        <Trash2 size={14} /> Marcar para borrar
                      </>
                    )}
                  </button>
                  <button
                    aria-label="Mostrar en el Explorador"
                    title="Mostrar en el Explorador"
                    className="btn h-8 w-8 px-0"
                    onClick={() => void revealItemInDir(f.path)}
                  >
                    <FolderOpen size={14} />
                  </button>
                </div>
              </div>
            </article>
          );
        })}
      </div>
    </div>
  );
}

function pixels(f: FileEntry): number {
  const m = f.video ?? f.image;
  return m ? m.width * m.height : 0;
}

function Meta({ label, best, children }: { label: string; best?: boolean; children: ReactNode }) {
  return (
    <>
      <dt className="text-dim">{label}</dt>
      <dd className={best ? "font-semibold text-accent" : ""}>{children}</dd>
    </>
  );
}

function ConfirmQuarantine(props: { root: string; count: number; bytes: number; onClose: () => void }) {
  const selection = useStore((s) => s.selection);
  const loadSession = useStore((s) => s.loadSession);
  const showToast = useStore((s) => s.showToast);
  const [busy, setBusy] = useState(false);

  const run = async () => {
    setBusy(true);
    try {
      const out = await api.quarantine([...selection]);
      await loadSession();
      if (out.failed.length === 0) {
        showToast({
          kind: "ok",
          text: `${formatCount(out.done)} archivos (${formatBytes(out.bytes)}) movidos a la cuarentena. Puedes deshacerlo en Historial.`,
        });
      } else {
        showToast({
          kind: "warn",
          text: `Movidos ${formatCount(out.done)}; ${formatCount(out.failed.length)} no se pudieron mover (siguen marcados). Primer error: ${out.failed[0].message}`,
        });
      }
      props.onClose();
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
      setBusy(false);
    }
  };

  return (
    <Modal
      title={`Mover ${formatCount(props.count)} archivos a la cuarentena`}
      description={
        <>
          Los archivos ({formatBytes(props.bytes)}) se mueven a{" "}
          <span className="font-mono text-fg">{props.root.replace(/[\\/]+$/, "")}\.dupper-trash</span>. Desde
          Historial puedes restaurarlos, o vaciar la cuarentena para liberar el espacio. Siempre queda al menos una
          copia de cada grupo.
        </>
      }
      onClose={busy ? () => {} : props.onClose}
      footer={
        <>
          <button className="btn ml-auto" onClick={props.onClose} disabled={busy}>
            Cancelar
          </button>
          <button className="btn btn-danger" onClick={() => void run()} disabled={busy}>
            <Trash2 size={16} /> {busy ? "Moviendo…" : "Mover a cuarentena"}
          </button>
        </>
      }
    />
  );
}

function Empty({ title, text, children }: { title: string; text: string; children?: ReactNode }) {
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 p-10 text-center">
      <h1 className="text-lg font-semibold">{title}</h1>
      <p className="max-w-md text-muted">{text}</p>
      {children}
    </div>
  );
}
