import { RefreshCw, Unlink } from "lucide-react";
import { useState } from "react";
import { api, type Connection } from "../api";
import { formatCount, Header, useToast } from "../ui";

export function SettingsScreen({ conn, onChanged }: { conn: Connection; onChanged: () => void }) {
  const toast = useToast();
  const [confirm, setConfirm] = useState(false);
  const s = conn.server;

  return (
    <div className="flex flex-col gap-4 pb-6">
      <Header title="Ajustes" />
      <section className="card mx-4 flex flex-col divide-y divide-line">
        <div className="flex items-center gap-3 p-4">
          <div className="flex min-w-0 grow flex-col">
            <span className="font-medium">{conn.connected ? "Conectado al NAS" : "Sin conexión"}</span>
            <span className="truncate font-mono text-xs text-dim">{conn.via ?? conn.urls.join(" · ")}</span>
          </div>
          <button aria-label="Reintentar" className="btn h-10 w-10 px-0" onClick={onChanged}>
            <RefreshCw size={16} />
          </button>
        </div>
        {s && (
          <div className="flex flex-col gap-1 p-4 text-[13px] text-muted">
            <span>Dupper server {s.version}</span>
            <span>
              {formatCount(s.faces.faces)} caras de personas y {formatCount(s.faces.anime_faces)} de personajes ·{" "}
              {formatCount(s.faces.people + s.faces.characters)} con nombre
            </span>
            <span>
              {formatCount(s.search.photos)} fotos y {formatCount(s.search.videos)} videos para buscar
            </span>
            <span>
              Búsqueda por texto:{" "}
              {s.text_search === "ready" ? "lista" : s.text_search === "loading" ? "preparándose" : "no disponible en este NAS"}
            </span>
            {s.task && <span className="text-accent">{s.task}…</span>}
          </div>
        )}
        {conn.error && <div className="p-4 text-[13px] text-warn">{conn.error}</div>}
      </section>

      <section className="card mx-4 p-4">
        {confirm ? (
          <div className="flex flex-col gap-3">
            <span className="text-[14px]">¿Olvidar este NAS? Para volver a usarlo tendrás que emparejar de nuevo.</span>
            <div className="flex gap-2">
              <button className="btn h-11 grow" onClick={() => setConfirm(false)}>
                Cancelar
              </button>
              <button
                className="btn btn-danger h-11 grow"
                onClick={() =>
                  void api.unpair().then(() => {
                    toast({ kind: "ok", text: "NAS olvidado" });
                    onChanged();
                  })
                }
              >
                Olvidar
              </button>
            </div>
          </div>
        ) : (
          <button className="btn btn-ghost h-11 w-full text-danger" onClick={() => setConfirm(true)}>
            <Unlink size={16} /> Olvidar este NAS
          </button>
        )}
      </section>
      <p className="px-6 text-center text-xs text-dim">Dupper para Android 0.7 · todo pasa por tu NAS, sin servicios externos.</p>
    </div>
  );
}
