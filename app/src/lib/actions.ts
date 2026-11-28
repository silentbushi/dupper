import { useStore } from "../store";
import { api } from "./api";
import { stageOrder } from "./stages";

export async function startScan(root: string, images = true, videos = true) {
  const s = useStore.getState();
  const similar = s.prefs.scanSimilar;
  const stages = stageOrder({ similar, images, videos, ffmpeg: !!s.caps?.ffmpeg });
  try {
    await api.startScan(root, images, videos, similar);
    const now = Date.now();
    s.setScan({ root, stages, status: "running", progress: null, startedAt: now, stageStartedAt: now });
    s.addRecent(root);
    s.setPage("scan");
  } catch (e) {
    s.showToast({ kind: "error", text: String(e) });
  }
}
