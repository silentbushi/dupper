import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { Sidebar } from "./components/Sidebar";
import { Toast } from "./components/Toast";
import type { Progress, ScanFailed, Summary } from "./lib/api";
import { formatBytes, formatCount } from "./lib/format";
import { Duplicates } from "./pages/Duplicates";
import { History } from "./pages/History";
import { Home } from "./pages/Home";
import { Placeholder } from "./pages/Placeholder";
import { Scan } from "./pages/Scan";
import { useStore } from "./store";

export default function App() {
  const page = useStore((s) => s.page);

  useEffect(() => {
    const s = useStore.getState;
    const unlisten = [
      listen<Progress>("scan-progress", (e) => {
        const prev = s().scan?.progress?.stage;
        s().updateScan({
          progress: e.payload,
          ...(prev !== e.payload.stage ? { stageStartedAt: Date.now() } : {}),
        });
      }),
      listen<Summary>("scan-finished", async (e) => {
        s().updateScan({ status: "done" });
        s().setSelection([]);
        await s().loadSession();
        const sum = e.payload;
        const similar = sum.similar_searched ? ` y ${formatCount(sum.similar_groups)} de videos similares` : "";
        s().showToast({
          kind: "ok",
          text: `Escaneo completo: ${formatCount(sum.exact_groups)} grupos exactos${similar}, ${formatBytes(sum.reclaimable_bytes)} recuperables.`,
        });
      }),
      listen<ScanFailed>("scan-failed", (e) => {
        s().updateScan({ status: e.payload.cancelled ? "cancelled" : "failed", message: e.payload.message });
        if (!e.payload.cancelled) s().showToast({ kind: "error", text: e.payload.message });
      }),
    ];
    // Picks up results if the webview reloaded while the backend kept its session.
    void s().loadSession();
    void s().loadCaps();
    return () => unlisten.forEach((p) => void p.then((off) => off()));
  }, []);

  return (
    <div className="flex h-full">
      <Sidebar />
      <main className="min-w-0 grow overflow-auto">
        {page === "home" && <Home />}
        {page === "scan" && <Scan />}
        {page === "duplicates" && <Duplicates />}
        {page === "history" && <History />}
        {page === "rename" && (
          <Placeholder
            title="Renombrar"
            phase={4}
            text="Plantillas con fecha, cámara y secuencia, vista previa antes/después y deshacer. Funcionará también con archivos sin EXIF (descargas)."
          />
        )}
        {page === "people" && (
          <Placeholder
            title="Personas"
            phase={5}
            text="Reconocimiento facial en fotos y videos usando la RTX 5090. Todo se procesa en tu PC."
          />
        )}
        {page === "settings" && (
          <Placeholder
            title="Ajustes"
            phase={6}
            text="Por ahora: las reglas de auto-selección se configuran desde Duplicados › Auto-seleccionar, y las carpetas recientes se guardan solas."
          />
        )}
      </main>
      <Toast />
    </div>
  );
}
