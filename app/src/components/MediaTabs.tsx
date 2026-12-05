import type { MediaFilter } from "../lib/api";
import { formatCount } from "../lib/format";

const LABEL: Record<MediaFilter, string> = { all: "Todo", photos: "Imágenes", videos: "Videos" };

/** Todo / Imágenes / Videos, optionally with how many items each option shows. */
export function MediaTabs({
  value,
  counts,
  onChange,
}: {
  value: MediaFilter;
  counts?: Record<MediaFilter, number>;
  onChange: (media: MediaFilter) => void;
}) {
  return (
    <div role="tablist" aria-label="Filtrar por tipo de archivo" className="flex rounded-lg border border-line-2 bg-control p-0.5">
      {(["all", "photos", "videos"] as const).map((m) => (
        <button
          key={m}
          role="tab"
          aria-selected={value === m}
          onClick={() => onChange(m)}
          className={`h-7 cursor-pointer rounded-md px-2.5 text-xs font-medium ${
            value === m ? "bg-accent-soft text-fg" : "text-muted hover:text-fg"
          }`}
        >
          {LABEL[m]}
          {counts && <span className="ml-1.5 text-dim">{formatCount(counts[m])}</span>}
        </button>
      ))}
    </div>
  );
}
