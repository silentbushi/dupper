import type { Progress, Stage } from "./api";

export const STAGE_LABEL: Record<Stage, string> = {
  listing: "Listando archivos",
  partial_hash: "Hash parcial",
  full_hash: "Hash completo",
  video_fingerprint: "Huella de video",
  image_fingerprint: "Huella de foto",
};

/** Stages a scan goes through, in the order the backend runs them. */
export function stageOrder(opts: { similar: boolean; images: boolean; videos: boolean; ffmpeg: boolean }): Stage[] {
  const stages: Stage[] = ["listing", "partial_hash", "full_hash"];
  if (opts.similar && opts.videos && opts.ffmpeg) stages.push("video_fingerprint");
  if (opts.similar && opts.images) stages.push("image_fingerprint");
  return stages;
}

/** Fraction of the current stage done, or null when unknown (listing). */
export function stageFraction(p: Progress | null): number | null {
  if (!p || p.stage === "listing") return null;
  return p.total > 0 ? Math.min(1, p.done / p.total) : 1;
}
