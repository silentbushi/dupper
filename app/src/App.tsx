import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { Sidebar } from "./components/Sidebar";
import { Toast } from "./components/Toast";
import {
  api,
  type FacesProgress,
  type FacesSummary,
  type Progress,
  type RenameApplied,
  type RenameProgress,
  type RenameSummary,
  type ScanFailed,
  type SearchProgress,
  type SearchSummary,
  type Summary,
} from "./lib/api";
import { formatBytes, formatCount } from "./lib/format";
import { Duplicates } from "./pages/Duplicates";
import { History } from "./pages/History";
import { Home } from "./pages/Home";
import { People } from "./pages/People";
import { Rename } from "./pages/Rename";
import { Scan } from "./pages/Scan";
import { Search } from "./pages/Search";
import { Settings } from "./pages/Settings";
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
        const similar = sum.similar_searched ? ` y ${formatCount(sum.similar_groups)} similares` : "";
        s().showToast({
          kind: "ok",
          text: `Escaneo completo: ${formatCount(sum.exact_groups)} grupos exactos${similar}, ${formatBytes(sum.reclaimable_bytes)} recuperables.`,
        });
      }),
      listen<ScanFailed>("scan-failed", (e) => {
        s().updateScan({ status: e.payload.cancelled ? "cancelled" : "failed", message: e.payload.message });
        if (!e.payload.cancelled) s().showToast({ kind: "error", text: e.payload.message });
      }),
      listen<RenameProgress>("rename-progress", (e) => s().updateRenameJob({ progress: e.payload })),
      listen<RenameSummary>("rename-ready", (e) => {
        s().setRenameJob(null);
        s().setRenameSummary(e.payload);
      }),
      listen<ScanFailed>("rename-failed", (e) => {
        s().setRenameJob(null);
        s().showToast({ kind: e.payload.cancelled ? "warn" : "error", text: e.payload.message });
      }),
      listen<RenameApplied>("rename-applied", (e) => {
        s().setRenameJob(null);
        s().filesMoved();
        const { outcome, cancelled } = e.payload;
        const done = `${formatCount(outcome.done)} archivos renombrados`;
        if (outcome.failed.length > 0) {
          s().showToast({
            kind: "warn",
            text: `${done}; ${formatCount(outcome.failed.length)} con error. Primer error: ${outcome.failed[0].message}`,
          });
        } else {
          s().showToast({
            kind: cancelled ? "warn" : "ok",
            text: `${done}${cancelled ? " antes de cancelar" : ""}. Puedes deshacerlo desde Historial.`,
          });
        }
      }),
      listen<FacesProgress>("faces-progress", (e) => s().updateFacesJob({ progress: e.payload })),
      listen<FacesSummary>("faces-done", (e) => {
        s().setFacesJob(null);
        s().facesChanged();
        const sum = e.payload;
        const errors = sum.errors > 0 ? ` ${formatCount(sum.errors)} archivos no se pudieron leer.` : "";
        const videos = sum.videos_searched
          ? `, ${formatCount(sum.videos_analyzed)} videos (${formatCount(sum.video_faces)} caras)`
          : "";
        const noFfmpeg = !sum.videos_searched && sum.videos > 0 ? " Los videos se omitieron porque falta FFmpeg." : "";
        s().showToast({
          kind: sum.errors > 0 ? "warn" : "ok",
          text: `Listo: ${formatCount(sum.analyzed)} imágenes analizadas (${formatCount(sum.drawn)} dibujos), ${formatCount(sum.faces_found)} caras y ${formatCount(sum.characters_found)} personajes nuevos${videos}; ${sum.on_nas ? "el NAS los está agrupando (unos minutos)" : `${formatCount(sum.clusters)} grupos`}.${noFfmpeg}${errors}`,
        });
      }),
      listen<SearchProgress>("search-progress", (e) => s().updateSearchJob({ progress: e.payload })),
      listen<SearchSummary>("search-done", (e) => {
        s().setSearchJob(null);
        s().searchChanged();
        const sum = e.payload;
        const errors = sum.errors > 0 ? ` ${formatCount(sum.errors)} archivos no se pudieron leer.` : "";
        s().showToast({
          kind: sum.errors > 0 ? "warn" : "ok",
          text: `Listo para buscar: ${formatCount(sum.images)} fotos y ${formatCount(sum.videos)} videos (${formatCount(sum.analyzed)} preparados ahora).${errors}`,
        });
      }),
      listen<ScanFailed>("search-failed", (e) => {
        s().setSearchJob(null);
        s().searchChanged();
        s().showToast({ kind: e.payload.cancelled ? "warn" : "error", text: e.payload.message });
      }),
      listen<ScanFailed>("faces-failed", (e) => {
        s().setFacesJob(null);
        s().facesChanged();
        s().showToast({ kind: e.payload.cancelled ? "warn" : "error", text: e.payload.message });
      }),
    ];
    // Picks up results if the webview reloaded while the backend kept its session.
    void s().loadSession();
    void s().loadCaps();
    void api.renameStatus().then((r) => s().setRenameSummary(r.summary));
    void api.facesStatus().then((f) => {
      if (f.busy && !s().facesJob) s().setFacesJob({ root: "", progress: null, startedAt: Date.now() });
    });
    void api.searchStatus().then((st) => {
      if (st.busy && !s().searchJob) s().setSearchJob({ root: "", progress: null, startedAt: Date.now() });
    });
    // Automatic purge of old quarantines, when turned on in Ajustes.
    const days = s().prefs.quarantineDays;
    if (days !== null) {
      api.quarantineExpired(days, true).then(
        (out) => {
          if (out.files === 0 && out.failed.length === 0) return;
          s().showToast({
            kind: out.failed.length > 0 ? "warn" : "ok",
            text:
              `Cuarentena vaciada: ${formatCount(out.files)} archivos de más de ${days} días eliminados (${formatBytes(out.bytes)}).` +
              (out.failed.length > 0 ? ` ${formatCount(out.failed.length)} con error: ${out.failed[0].message}` : ""),
          });
        },
        (e) => s().showToast({ kind: "error", text: `No se pudo vaciar la cuarentena: ${String(e)}` }),
      );
    }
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
        {page === "rename" && <Rename />}
        {page === "people" && <People />}
        {page === "search" && <Search />}
        {page === "settings" && <Settings />}
      </main>
      <Toast />
    </div>
  );
}
