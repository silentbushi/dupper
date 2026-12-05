import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { FolderOpen, X } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { Modal } from "../components/Modal";
import { NasSettings } from "./NasSettings";
import { PreferredFolders, RulesList, Switch } from "../components/RulesEditor";
import { api, type StorageInfo, type StorageKind } from "../lib/api";
import { formatBytes, formatCount } from "../lib/format";
import { DEFAULT_RULES } from "../lib/rules";
import { useStore } from "../store";

const PURGE_OPTIONS: { days: number | null; label: string }[] = [
  { days: null, label: "Nunca" },
  { days: 7, label: "Pasados 7 días" },
  { days: 30, label: "Pasados 30 días" },
  { days: 90, label: "Pasados 90 días" },
];

const STORAGE: Record<StorageKind, { title: string; text: string; action?: { label: string; confirm?: string } }> = {
  cache: {
    title: "Caché de análisis",
    text: "Huellas y metadatos de los archivos ya analizados. Sin ella, el próximo escaneo vuelve a leer todo.",
    action: {
      label: "Vaciar",
      confirm: "Los próximos escaneos y renombrados volverán a leer cada archivo (en el NAS puede tardar bastante).",
    },
  },
  thumbs: {
    title: "Vistas previas",
    text: "Miniaturas de HEIC, RAW y videos que el visor no muestra solo. Se regeneran al verlas.",
    action: { label: "Vaciar" },
  },
  faces: {
    title: "Biblioteca de caras",
    text: "Caras encontradas, personas, personajes y sus nombres.",
    action: {
      label: "Borrar",
      confirm: "Se pierden todas las caras y los nombres que pusiste. Tus fotos no se tocan; tendrás que volver a buscar caras.",
    },
  },
  search: {
    title: "Índice de búsqueda",
    text: "Lo que permite buscar fotos y videos por lo que muestran.",
    action: {
      label: "Borrar",
      confirm: "Para volver a buscar por contenido tendrás que preparar de nuevo tus carpetas. Tus fotos no se tocan.",
    },
  },
  models: {
    title: "Modelos",
    text: "Se descargan una sola vez: caras (≈ 490 MB) y búsqueda por contenido (≈ 690 MB).",
    action: {
      label: "Borrar",
      confirm: "Se volverán a descargar la próxima vez que busques caras o prepares una carpeta para buscar. Las caras, los nombres y el índice se conservan.",
    },
  },
  journal: {
    title: "Historial de operaciones",
    text: "Lo necesario para deshacer cuarentenas y renombrados. No se puede vaciar desde aquí.",
  },
};

interface Confirm {
  title: string;
  text: ReactNode;
  label: string;
  run: () => Promise<void>;
}

export function Settings() {
  const prefs = useStore((s) => s.prefs);
  const updatePrefs = useStore((s) => s.updatePrefs);
  const showToast = useStore((s) => s.showToast);
  const facesChanged = useStore((s) => s.facesChanged);
  const [storage, setStorage] = useState<StorageInfo | null>(null);
  const [pending, setPending] = useState<{ files: number; bytes: number } | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [busy, setBusy] = useState(false);

  const reload = useCallback(() => {
    void api.storageInfo().then(setStorage, (e) => showToast({ kind: "error", text: String(e) }));
    void api.listOperations().then((ops) => {
      const q = ops.filter((o) => o.state === "quarantined");
      setPending({ files: q.reduce((n, o) => n + o.files, 0), bytes: q.reduce((n, o) => n + o.bytes, 0) });
    });
  }, [showToast]);
  useEffect(reload, [reload]);

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    try {
      await f();
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
    setBusy(false);
    setConfirm(null);
    reload();
  };

  const choosePurge = async (days: number | null) => {
    if (days === null) {
      updatePrefs({ quarantineDays: null });
      return;
    }
    try {
      const due = await api.quarantineExpired(days, false);
      if (due.files === 0) {
        updatePrefs({ quarantineDays: days });
        return;
      }
      setConfirm({
        title: "Vaciar la cuarentena automáticamente",
        text: (
          <>
            Ya hay {formatCount(due.files)} archivos ({formatBytes(due.bytes)}) en cuarentena desde hace más de {days}{" "}
            días. Se borrarán definitivamente ahora, y en adelante al abrir Dupper. Esto no se puede deshacer.
          </>
        ),
        label: `Borrar ${formatCount(due.files)} archivos`,
        run: async () => {
          const out = await api.quarantineExpired(days, true);
          updatePrefs({ quarantineDays: days });
          showToast({
            kind: out.failed.length > 0 ? "warn" : "ok",
            text:
              `${formatCount(out.files)} archivos eliminados definitivamente (${formatBytes(out.bytes)}).` +
              (out.failed.length > 0 ? ` ${formatCount(out.failed.length)} con error: ${out.failed[0].message}` : ""),
          });
        },
      });
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
  };

  const clear = (kind: StorageKind) => {
    const info = STORAGE[kind];
    const action = async () => {
      await api.clearStorage(kind);
      if (kind === "faces" || kind === "models") facesChanged();
      if (kind === "search" || kind === "models") useStore.getState().searchChanged();
      showToast({ kind: "ok", text: `${info.title}: listo.` });
    };
    if (info.action?.confirm) {
      setConfirm({ title: `${info.action.label} ${info.title.toLowerCase()}`, text: info.action.confirm, label: info.action.label, run: action });
    } else {
      void run(action);
    }
  };

  const ffmpeg = storage?.ffmpeg ?? null;
  return (
    <div className="flex max-w-[880px] flex-col gap-6 px-9 pt-7 pb-10">
      <header className="flex flex-col gap-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Ajustes</h1>
        <p className="text-muted">Se guardan solos en este PC.</p>
      </header>

      <Section title="Escaneo">
        <Row title="Buscar similares al escanear" text="Además de las copias exactas, fotos redimensionadas o recomprimidas y videos en otra resolución.">
          <Switch checked={prefs.scanSimilar} label="Buscar similares" onChange={(v) => updatePrefs({ scanSimilar: v })} />
        </Row>
        <Row
          title="FFmpeg"
          text={
            ffmpeg ? (
              <span className="font-mono">{ffmpeg}</span>
            ) : (
              <>
                No está instalado: sin él no se comparan videos ni fotos HEIC, ni se buscan caras en videos. Instálalo con{" "}
                <span className="font-mono">winget install Gyan.FFmpeg</span> y reinicia Dupper.
              </>
            )
          }
        >
          {storage && <span className={`chip ${ffmpeg ? "bg-accent-soft text-accent" : "bg-warn-bg text-warn"}`}>{ffmpeg ? "Encontrado" : "Falta"}</span>}
        </Row>
      </Section>

      <Section
        title="Auto-selección de duplicados"
        text="En cada grupo de copias exactas se conserva el archivo que gane según este orden. También decide cuál se recomienda conservar en los similares."
        aside={
          <button className="btn btn-ghost h-8 text-xs" onClick={() => updatePrefs({ rules: DEFAULT_RULES })}>
            Restablecer orden
          </button>
        }
      >
        <div className="p-4">
          <RulesList rules={prefs.rules} folders={prefs.preferredFolders} onChange={(rules) => updatePrefs({ rules })} />
        </div>
        <div className="flex flex-col gap-2 border-t border-line p-4">
          <span className="label">Carpetas preferidas</span>
          <PreferredFolders folders={prefs.preferredFolders} onChange={(preferredFolders) => updatePrefs({ preferredFolders })} />
        </div>
      </Section>

      <Section title="Cuarentena">
        <Row
          title="Vaciar automáticamente"
          text="Borra para siempre lo que lleve en cuarentena más de ese tiempo, al abrir Dupper. Hasta entonces se puede deshacer desde Historial."
        >
          <select
            className="input h-9 w-auto"
            aria-label="Vaciar la cuarentena automáticamente"
            value={prefs.quarantineDays ?? ""}
            onChange={(e) => void choosePurge(e.target.value === "" ? null : Number(e.target.value))}
          >
            {PURGE_OPTIONS.map((o) => (
              <option key={o.label} value={o.days ?? ""}>
                {o.label}
              </option>
            ))}
          </select>
        </Row>
        <Row
          title="En cuarentena ahora"
          text={
            pending === null
              ? "…"
              : pending.files === 0
                ? "Nada."
                : `${formatCount(pending.files)} archivos · ${formatBytes(pending.bytes)}`
          }
        >
          <button className="btn h-8 text-xs" onClick={() => useStore.getState().setPage("history")}>
            Ver historial
          </button>
        </Row>
      </Section>

      <Section title="Caras">
        <Row
          title="Buscar también en videos"
          text={
            ffmpeg
              ? "Revisa un fotograma cada 2 segundos de cada video (en el NAS, alrededor de un video por segundo la primera vez). Solo personas: los personajes salen de las imágenes."
              : "Necesita FFmpeg."
          }
        >
          <Switch
            checked={prefs.facesVideos && ffmpeg !== null}
            disabled={!ffmpeg}
            label="Buscar caras en videos"
            onChange={(v) => updatePrefs({ facesVideos: v })}
          />
        </Row>
      </Section>

      <NasSettings Section={Section} Row={Row} />

      <Section
        title="Almacenamiento"
        text={storage ? <span className="font-mono">{storage.data_dir}</span> : undefined}
        aside={
          storage && (
            <button className="btn h-8 text-xs" onClick={() => void revealItemInDir(storage.data_dir)}>
              <FolderOpen size={14} /> Abrir carpeta
            </button>
          )
        }
      >
        {storage?.items.map(({ kind, bytes }) => {
          const info = STORAGE[kind];
          return (
            <Row key={kind} title={info.title} text={info.text}>
              <span className="font-mono text-xs text-muted">{formatBytes(bytes)}</span>
              {info.action && (
                <button
                  className={`btn h-8 text-xs ${info.action.confirm ? "btn-ghost text-danger" : ""}`}
                  disabled={busy || bytes === 0}
                  onClick={() => clear(kind)}
                >
                  {info.action.label}
                </button>
              )}
            </Row>
          );
        })}
      </Section>

      <Section title="Carpetas recientes" text="Las que aparecen como atajo al elegir una carpeta.">
        <div className="flex flex-wrap items-center gap-1.5 p-4">
          {prefs.recents.length === 0 && <span className="text-xs text-dim">Ninguna todavía.</span>}
          {prefs.recents.map((r) => (
            <span key={r} className="flex items-center gap-1 rounded-md border border-line-2 py-0.5 pr-0.5 pl-2 font-mono text-xs">
              {r}
              <button
                aria-label={`Quitar ${r}`}
                onClick={() => updatePrefs({ recents: prefs.recents.filter((x) => x !== r) })}
                className="inline-flex h-5 w-5 cursor-pointer items-center justify-center rounded text-muted hover:bg-control-hover hover:text-fg"
              >
                <X size={12} />
              </button>
            </span>
          ))}
          {prefs.recents.length > 0 && (
            <button className="btn btn-ghost ml-auto h-8 text-xs" onClick={() => updatePrefs({ recents: [] })}>
              Borrar lista
            </button>
          )}
        </div>
      </Section>

      <p className="text-xs text-dim">Dupper v0.7 · todo se procesa en este PC y tu NAS.</p>

      {confirm && (
        <Modal
          title={confirm.title}
          description={confirm.text}
          onClose={() => !busy && setConfirm(null)}
          footer={
            <>
              <button className="btn ml-auto" disabled={busy} onClick={() => setConfirm(null)}>
                Cancelar
              </button>
              <button className="btn btn-danger" disabled={busy} onClick={() => void run(confirm.run)}>
                {busy ? "Un momento…" : confirm.label}
              </button>
            </>
          }
        />
      )}
    </div>
  );
}

function Section({ title, text, aside, children }: { title: string; text?: ReactNode; aside?: ReactNode; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-2">
      <div className="flex items-end gap-3">
        <div className="flex min-w-0 grow flex-col gap-0.5">
          <h2 className="text-[15px] font-semibold">{title}</h2>
          {text && <p className="text-xs text-dim">{text}</p>}
        </div>
        {aside}
      </div>
      <div className="card flex flex-col [&>*+*]:border-t [&>*+*]:border-line">{children}</div>
    </section>
  );
}

function Row({ title, text, children }: { title: string; text: ReactNode; children?: ReactNode }) {
  return (
    <div className="flex items-center gap-4 px-4 py-3">
      <div className="flex min-w-0 grow flex-col gap-0.5">
        <span className="font-medium">{title}</span>
        <span className="text-xs text-dim">{text}</span>
      </div>
      {children && <div className="flex shrink-0 items-center gap-3">{children}</div>}
    </div>
  );
}
