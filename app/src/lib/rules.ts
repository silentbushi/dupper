import type { Rule } from "./api";

export type RuleId = "resolution" | "bitrate" | "exif" | "preferred" | "name" | "oldest" | "shortest";

export interface RuleSetting {
  id: RuleId;
  enabled: boolean;
}

export const RULE_INFO: Record<RuleId, { title: string; description: string; available: boolean }> = {
  resolution: { title: "Mayor resolución", description: "Conserva la foto o el video con más píxeles", available: true },
  bitrate: { title: "Mayor bitrate", description: "Videos: mejor calidad de codificación", available: true },
  exif: {
    title: "Tiene EXIF",
    description: "Fotos: prefiere la que conserva fecha y cámara (WhatsApp y editores los borran)",
    available: true,
  },
  preferred: { title: "Carpeta preferida", description: "Conserva lo que esté en tus carpetas preferidas", available: true },
  name: {
    title: "Nombre descriptivo",
    description: "Prefiere “shakira.mp4” sobre “VIDEO_1619501366747.mp4”, “-2” o “(1)”",
    available: true,
  },
  oldest: { title: "Fecha más antigua", description: "El primer archivo suele ser el original", available: true },
  shortest: { title: "Ruta más corta", description: "Prefiere archivos menos anidados", available: true },
};

export const DEFAULT_RULES: RuleSetting[] = [
  { id: "resolution", enabled: true },
  { id: "bitrate", enabled: true },
  { id: "exif", enabled: true },
  { id: "preferred", enabled: true },
  { id: "name", enabled: true },
  { id: "oldest", enabled: true },
  { id: "shortest", enabled: false },
];

/** Enabled rules the backend implements, in priority order. */
export function toBackendRules(settings: RuleSetting[], preferredFolders: string[]): Rule[] {
  const out: Rule[] = [];
  for (const s of settings) {
    if (!s.enabled || !RULE_INFO[s.id].available) continue;
    switch (s.id) {
      case "resolution":
        out.push({ rule: "highest_resolution" });
        break;
      case "bitrate":
        out.push({ rule: "highest_bitrate" });
        break;
      case "exif":
        out.push({ rule: "has_exif" });
        break;
      case "preferred":
        if (preferredFolders.length > 0) out.push({ rule: "preferred_folders", folders: preferredFolders });
        break;
      case "name":
        out.push({ rule: "descriptive_name" });
        break;
      case "oldest":
        out.push({ rule: "oldest" });
        break;
      case "shortest":
        out.push({ rule: "shortest_path" });
        break;
    }
  }
  return out;
}
