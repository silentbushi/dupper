import { ChevronLeft, ChevronRight, Download, Loader2, Share2, Sparkles, X } from "lucide-react";
import { createContext, type ReactNode, useContext, useRef, useState } from "react";
import { api, fileName, isNativeImage, isVideo, media } from "./api";
import { formatClock, useToast } from "./ui";

/** Something to show full screen: a photo or a video (from a moment). */
export interface Viewable {
  path: string;
  ms: number | null;
  /** Search item, for "more like this". */
  item?: number;
}

interface Open {
  items: Viewable[];
  index: number;
  /** Shows "more like this" for items with a search item. */
  onSimilar?: (v: Viewable) => void;
}

const Ctx = createContext<{ open: Open | null; setOpen: (o: Open | null) => void }>({ open: null, setOpen: () => {} });

export function ViewerProvider({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState<Open | null>(null);
  return <Ctx.Provider value={{ open, setOpen }}>{children}</Ctx.Provider>;
}

export function useViewer() {
  return useContext(Ctx).setOpen;
}

export function Viewer() {
  const { open, setOpen } = useContext(Ctx);
  const touch = useRef<{ x: number; y: number } | null>(null);
  const toast = useToast();
  const [busy, setBusy] = useState<"save" | "share" | null>(null);
  if (!open) return null;
  const v = open.items[open.index];
  const go = (d: number) => {
    const index = open.index + d;
    if (index >= 0 && index < open.items.length) setOpen({ ...open, index });
  };
  const video = isVideo(v.path);

  return (
    <div
      className="fixed inset-0 z-40 flex flex-col bg-black"
      onTouchStart={(e) => (touch.current = { x: e.touches[0].clientX, y: e.touches[0].clientY })}
      onTouchEnd={(e) => {
        const t = touch.current;
        touch.current = null;
        if (!t || video) return;
        const dx = e.changedTouches[0].clientX - t.x;
        const dy = e.changedTouches[0].clientY - t.y;
        if (Math.abs(dx) > 60 && Math.abs(dx) > Math.abs(dy)) go(dx < 0 ? 1 : -1);
        else if (dy > 120 && Math.abs(dy) > Math.abs(dx)) setOpen(null);
      }}
    >
      <div className="flex items-center gap-2 px-2 py-2 text-white" style={{ paddingTop: "max(8px, env(safe-area-inset-top))" }}>
        <button aria-label="Cerrar" className="flex h-11 w-11 items-center justify-center" onClick={() => setOpen(null)}>
          <X size={24} />
        </button>
        <div className="flex min-w-0 grow flex-col">
          <span className="truncate text-[14px] font-medium">{fileName(v.path)}</span>
          <span className="text-xs text-white/60">
            {open.index + 1} de {open.items.length}
            {v.ms != null && ` · ${formatClock(v.ms)}`}
          </span>
        </div>
      </div>

      <div className="relative flex min-h-0 grow items-center justify-center">
        {video ? (
          <video key={v.path} src={media.video(v.path, v.ms)} controls autoPlay playsInline className="max-h-full max-w-full" />
        ) : (
          <img
            key={v.path}
            src={isNativeImage(v.path) ? media.file(v.path) : media.thumb(v.path)}
            alt=""
            className="max-h-full max-w-full object-contain"
            // While the whole photo arrives, its preview shows.
            style={{ backgroundImage: `url("${media.thumb(v.path)}")`, backgroundSize: "contain", backgroundRepeat: "no-repeat", backgroundPosition: "center" }}
          />
        )}
        {open.index > 0 && (
          <button aria-label="Anterior" onClick={() => go(-1)} className="absolute left-1 flex h-12 w-10 items-center justify-center text-white/70">
            <ChevronLeft size={28} />
          </button>
        )}
        {open.index < open.items.length - 1 && (
          <button aria-label="Siguiente" onClick={() => go(1)} className="absolute right-1 flex h-12 w-10 items-center justify-center text-white/70">
            <ChevronRight size={28} />
          </button>
        )}
      </div>

      <div className="flex gap-2 px-3 py-3" style={{ paddingBottom: "max(12px, env(safe-area-inset-bottom))" }}>
        {(["save", "share"] as const).map((action) => (
          <button
            key={action}
            aria-label={action === "save" ? "Guardar en el teléfono" : "Compartir"}
            disabled={busy !== null}
            className="btn h-11 w-14 border-white/20 bg-white/10 px-0 text-white"
            onClick={async () => {
              setBusy(action);
              try {
                await api.exportFile(v.path, action === "share");
                if (action === "save") toast({ kind: "ok", text: "Guardado en la galería (álbum Dupper)" });
              } catch (e) {
                toast({ kind: "error", text: String(e) });
              }
              setBusy(null);
            }}
          >
            {busy === action ? <Loader2 size={18} className="animate-spin" /> : action === "save" ? <Download size={18} /> : <Share2 size={18} />}
          </button>
        ))}
        {v.item != null && open.onSimilar && (
          <button
            className="btn h-11 grow border-white/20 bg-white/10 text-white"
            onClick={() => {
              const similar = open.onSimilar;
              setOpen(null);
              similar?.(v);
            }}
          >
            <Sparkles size={17} /> Más como esta
          </button>
        )}
      </div>
    </div>
  );
}
