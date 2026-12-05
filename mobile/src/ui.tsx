import { createContext, type ReactNode, useCallback, useContext, useEffect, useState } from "react";
import type { MediaFilter } from "./api";

export function formatCount(n: number): string {
  return n.toLocaleString("es-MX");
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 100 ? 0 : 1)} ${units[i]}`;
}

export function formatClock(ms: number): string {
  const total = Math.round(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

type ToastMsg = { kind: "ok" | "warn" | "error"; text: string };
const ToastCtx = createContext<{ toast: ToastMsg | null; show: (t: ToastMsg | null) => void }>({
  toast: null,
  show: () => {},
});

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toast, setToast] = useState<ToastMsg | null>(null);
  return <ToastCtx.Provider value={{ toast, show: setToast }}>{children}</ToastCtx.Provider>;
}

export function useToast() {
  const { show } = useContext(ToastCtx);
  return useCallback((t: ToastMsg | null) => show(t), [show]);
}

export function Toast() {
  const { toast, show } = useContext(ToastCtx);
  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => show(null), toast.kind === "error" ? 7000 : 4000);
    return () => clearTimeout(t);
  }, [toast, show]);
  if (!toast) return null;
  const color = toast.kind === "ok" ? "border-accent-line" : toast.kind === "warn" ? "border-warn-line" : "border-danger-line";
  return (
    <div className="pointer-events-none fixed inset-x-3 z-50" style={{ bottom: "calc(72px + env(safe-area-inset-bottom))" }}>
      <div
        role="status"
        onClick={() => show(null)}
        className={`pointer-events-auto rounded-xl border ${color} bg-panel-2 px-4 py-3 text-[14px] shadow-lg`}
      >
        {toast.text}
      </div>
    </div>
  );
}

const MEDIA_LABEL: Record<MediaFilter, string> = { all: "Todo", photos: "Imágenes", videos: "Videos" };

export function MediaChips({ value, onChange }: { value: MediaFilter; onChange: (m: MediaFilter) => void }) {
  return (
    <div className="flex gap-1.5">
      {(["all", "photos", "videos"] as const).map((m) => (
        <button
          key={m}
          onClick={() => onChange(m)}
          className={`h-8 rounded-full border px-3 text-[13px] font-medium ${
            value === m ? "border-accent bg-accent-soft text-fg" : "border-line-2 text-muted"
          }`}
        >
          {MEDIA_LABEL[m]}
        </button>
      ))}
    </div>
  );
}

export function Header({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <header className="sticky top-0 z-10 flex min-h-14 items-center gap-3 bg-bg/95 px-4 py-2 backdrop-blur">
      <h1 className="grow truncate text-[20px] font-semibold tracking-tight">{title}</h1>
      {children}
    </header>
  );
}

export function Empty({ children }: { children: ReactNode }) {
  return <div className="px-6 py-16 text-center text-muted">{children}</div>;
}

/** A panel from the bottom of the screen: menus, choices, confirmations. */
export function Sheet({ title, onClose, children }: { title?: string; onClose: () => void; children: ReactNode }) {
  return (
    <div className="fixed inset-0 z-30 flex flex-col justify-end bg-black/60" onClick={onClose}>
      <div
        className="max-h-[80%] overflow-y-auto rounded-t-2xl border-t border-line-2 bg-panel px-4 pt-3"
        style={{ paddingBottom: "max(16px, env(safe-area-inset-bottom))" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mx-auto mb-3 h-1 w-10 rounded-full bg-line-2" />
        {title && <h2 className="mb-3 text-[17px] font-semibold">{title}</h2>}
        {children}
      </div>
    </div>
  );
}

export function SheetButton({ children, onClick, danger }: { children: ReactNode; onClick: () => void; danger?: boolean }) {
  return (
    <button
      onClick={onClick}
      className={`flex h-12 w-full items-center gap-3 rounded-lg px-2 text-left text-[15px] active:bg-control ${danger ? "text-danger" : ""}`}
    >
      {children}
    </button>
  );
}
