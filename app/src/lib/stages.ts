import type { Progress, Stage } from "./api";

export const STAGE_LABEL: Record<Stage, string> = {
  listing: "Listando archivos",
  partial_hash: "Hash parcial",
  full_hash: "Hash completo",
  video_fingerprint: "Huella de video",
};

export function stageOrder(similar: boolean): Stage[] {
  const base: Stage[] = ["listing", "partial_hash", "full_hash"];
  return similar ? [...base, "video_fingerprint"] : base;
}

/** Fraction of the current stage done, or null when unknown (listing). */
export function stageFraction(p: Progress | null): number | null {
  if (!p || p.stage === "listing") return null;
  return p.total > 0 ? Math.min(1, p.done / p.total) : 1;
}
