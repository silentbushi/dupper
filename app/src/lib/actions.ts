import { useStore } from "../store";
import { api } from "./api";

export async function startScan(root: string, images = true, videos = true) {
  const s = useStore.getState();
  try {
    await api.startScan(root, images, videos);
    const now = Date.now();
    s.setScan({ root, status: "running", progress: null, startedAt: now, stageStartedAt: now });
    s.addRecent(root);
    s.setPage("scan");
  } catch (e) {
    s.showToast({ kind: "error", text: String(e) });
  }
}
