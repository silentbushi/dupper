import { CloudUpload, Link2, Loader2, Server, Unlink, X } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { Modal } from "../components/Modal";
import { Switch } from "../components/RulesEditor";
import { api, type NasDevice, type NasStatus } from "../lib/api";
import { formatAgo, formatBytes, formatCount } from "../lib/format";
import { useStore } from "../store";

const DEFAULT_URL = "https://192.168.0.48:8790";

/** Settings › Biblioteca en el NAS. */
export function NasSettings({
  Section,
  Row,
}: {
  Section: (p: { title: string; text?: ReactNode; aside?: ReactNode; children: ReactNode }) => ReactNode;
  Row: (p: { title: string; text: ReactNode; children?: ReactNode }) => ReactNode;
}) {
  const showToast = useStore((s) => s.showToast);
  const [status, setStatus] = useState<NasStatus | null>(null);
  const [devices, setDevices] = useState<NasDevice[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [confirmUpload, setConfirmUpload] = useState(false);
  const [url, setUrl] = useState(DEFAULT_URL);
  const [url2, setUrl2] = useState("https://100.65.75.24:8790");
  const [code, setCode] = useState("");
  const [phoneCode, setPhoneCode] = useState<{ code: string; expires_at: number } | null>(null);

  const libraryChanged = () => {
    const s = useStore.getState();
    s.facesChanged();
    s.searchChanged();
    void s.loadSession();
  };

  const reload = useCallback(() => {
    void api.nasStatus().then(
      (st) => {
        setStatus(st);
        if (st.connected) void api.nasDevices().then(setDevices, () => setDevices([]));
      },
      (e) => showToast({ kind: "error", text: String(e) }),
    );
  }, [showToast]);
  useEffect(reload, [reload]);

  const run = async (what: string, f: () => Promise<void>) => {
    setBusy(what);
    try {
      await f();
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
    setBusy(null);
  };

  if (!status) {
    return (
      <Section title="Biblioteca en el NAS">
        <div className="flex items-center gap-2 p-4 text-xs text-dim">
          <Loader2 size={14} className="animate-spin" /> Conectando…
        </div>
      </Section>
    );
  }

  if (!status.paired) {
    return (
      <Section
        title="Biblioteca en el NAS"
        text="Con el servidor de Dupper en el NAS, caras, nombres, búsqueda y cuarentena viven allí: se ven desde el teléfono, incluso con este PC apagado. Este PC sigue analizando con la GPU."
      >
        <form
          className="flex flex-col gap-2 p-4"
          onSubmit={(e) => {
            e.preventDefault();
            void run("pair", async () => {
              const st = await api.nasPair([url, url2], code);
              setStatus(st);
              showToast({ kind: "ok", text: "PC emparejado con el NAS. Sube tu biblioteca y actívala abajo." });
            });
          }}
        >
          <div className="grid grid-cols-[1fr_1fr_160px_auto] gap-2">
            <input className="input" value={url} aria-label="Dirección del NAS" onChange={(e) => setUrl(e.target.value)} spellCheck={false} />
            <input
              className="input"
              value={url2}
              placeholder="Otra dirección (Tailscale)"
              aria-label="Otra dirección (Tailscale)"
              onChange={(e) => setUrl2(e.target.value)}
              spellCheck={false}
            />
            <input
              className="input font-mono uppercase"
              value={code}
              placeholder="Código"
              aria-label="Código para emparejar"
              onChange={(e) => setCode(e.target.value)}
              spellCheck={false}
            />
            <button type="submit" className="btn btn-primary h-10" disabled={!url.trim() || !code.trim() || busy !== null}>
              {busy === "pair" ? <Loader2 size={15} className="animate-spin" /> : <Link2 size={15} />} Emparejar
            </button>
          </div>
          <p className="text-xs text-dim">
            El código aparece en el registro del contenedor <span className="font-mono">dupper</span> y en{" "}
            <span className="font-mono">/volume1/docker/dupper/pairing-code.txt</span>.
          </p>
        </form>
      </Section>
    );
  }

  const server = status.server;
  return (
    <Section
      title="Biblioteca en el NAS"
      text={<span className="font-mono">{status.urls.join(" · ")}</span>}
      aside={
        <span className={`chip ${status.connected ? "bg-accent-soft text-accent" : "bg-warn-bg text-warn"}`}>
          {status.connected ? "Conectado" : "Sin conexión"}
        </span>
      }
    >
      <Row
        title="Usar la biblioteca del NAS"
        text={
          status.active
            ? "Personas, Buscar e Historial leen y escriben en el NAS; lo que analices aquí se sube allí."
            : "Por ahora la biblioteca está en este PC."
        }
      >
        <Switch
          checked={status.active}
          disabled={busy !== null || (!status.active && !status.connected)}
          label="Usar la biblioteca del NAS"
          onChange={(v) =>
            void run("active", async () => {
              setStatus(await api.nasSetActive(v));
              libraryChanged();
            })
          }
        />
      </Row>
      <Row
        title="Servidor"
        text={
          server
            ? `Dupper server ${server.version} · ${formatCount(server.faces.faces + server.faces.anime_faces)} caras, ${formatCount(server.faces.people + server.faces.characters)} con nombre · ${formatCount(server.search.photos)} fotos y ${formatCount(server.search.videos)} videos para buscar · búsqueda por texto ${server.text_search === "ready" ? "lista" : server.text_search === "loading" ? "preparándose" : "no disponible"}${server.task ? ` · ${server.task}…` : ""}`
            : (status.error ?? "Sin respuesta")
        }
      >
        <button className="btn h-8 text-xs" onClick={reload} disabled={busy !== null}>
          Actualizar
        </button>
      </Row>
      <Row
        title="Subir la biblioteca de este PC"
        text="Copia al NAS las caras con sus nombres y el índice de búsqueda de este PC, reemplazando lo que haya allí. Así no hay que volver a analizar nada."
      >
        <button className="btn h-8 text-xs" disabled={busy !== null || !status.connected} onClick={() => setConfirmUpload(true)}>
          {busy === "upload" ? <Loader2 size={14} className="animate-spin" /> : <CloudUpload size={14} />} Subir
        </button>
      </Row>
      <Row
        title="Emparejar un teléfono"
        text={
          phoneCode ? (
            <>
              Escribe este código en Dupper del teléfono (vale 10 minutos):{" "}
              <span className="font-mono text-[15px] font-semibold tracking-[0.2em] text-fg selectable">{phoneCode.code}</span>
            </>
          ) : (
            "Instala Dupper en el teléfono y escribe el código que aparece aquí."
          )
        }
      >
        <button
          className="btn h-8 text-xs"
          disabled={busy !== null || !status.connected}
          onClick={() =>
            void run("phone", async () => {
              setPhoneCode(await api.nasPairingCode());
              reload();
            })
          }
        >
          {phoneCode ? "Otro código" : "Pedir código"}
        </button>
      </Row>
      {devices.length > 0 && (
        <div className="flex flex-col gap-1.5 px-4 py-3">
          <span className="font-medium">Equipos emparejados</span>
          {devices.map((d) => (
            <div key={d.id} className="flex items-center gap-2 text-xs">
              <Server size={13} className="text-dim" />
              <span className="grow">{d.name}</span>
              <span className="text-dim">{d.last_seen ? `visto ${formatAgo(d.last_seen)}` : ""}</span>
              <button
                aria-label={`Quitar ${d.name}`}
                title="Quitar acceso"
                className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded text-muted hover:bg-control-hover hover:text-danger"
                onClick={() =>
                  void run("revoke", async () => {
                    await api.nasRevoke(d.id);
                    reload();
                  })
                }
              >
                <X size={12} />
              </button>
            </div>
          ))}
        </div>
      )}
      <Row title="Olvidar este NAS" text={`Huella del certificado: ${status.fingerprint?.slice(0, 16) ?? ""}…`}>
        <button
          className="btn btn-ghost h-8 text-xs text-danger"
          disabled={busy !== null}
          onClick={() =>
            void run("unpair", async () => {
              await api.nasUnpair();
              reload();
              libraryChanged();
            })
          }
        >
          <Unlink size={14} /> Olvidar
        </button>
      </Row>

      {confirmUpload && (
        <Modal
          title="Subir la biblioteca al NAS"
          description="Las caras, nombres e índice de búsqueda del NAS se reemplazan por los de este PC. Tus fotos no se tocan."
          onClose={() => busy === null && setConfirmUpload(false)}
          footer={
            <>
              <button className="btn ml-auto" disabled={busy !== null} onClick={() => setConfirmUpload(false)}>
                Cancelar
              </button>
              <button
                className="btn btn-primary"
                disabled={busy !== null}
                onClick={() =>
                  void run("upload", async () => {
                    const out = await api.nasUploadLibrary();
                    setConfirmUpload(false);
                    showToast({
                      kind: "ok",
                      text: `Biblioteca subida al NAS (${formatBytes(out.faces_bytes + out.search_bytes)}).`,
                    });
                    reload();
                    libraryChanged();
                  })
                }
              >
                {busy === "upload" ? "Subiendo…" : "Subir"}
              </button>
            </>
          }
        />
      )}
    </Section>
  );
}
