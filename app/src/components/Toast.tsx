import { AlertTriangle, CheckCircle2, X, XCircle } from "lucide-react";
import { useEffect } from "react";
import { useStore } from "../store";

const STYLE = {
  ok: { icon: CheckCircle2, cls: "border-accent-line bg-accent-bg", iconCls: "text-accent" },
  warn: { icon: AlertTriangle, cls: "border-warn-line bg-warn-bg", iconCls: "text-warn" },
  error: { icon: XCircle, cls: "border-danger-line bg-danger-bg", iconCls: "text-danger" },
};

export function Toast() {
  const toast = useStore((s) => s.toast);
  const showToast = useStore((s) => s.showToast);

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => showToast(null), toast.kind === "ok" ? 5000 : 10000);
    return () => clearTimeout(t);
  }, [toast, showToast]);

  if (!toast) return null;
  const { icon: Icon, cls, iconCls } = STYLE[toast.kind];
  return (
    <div
      role="status"
      className={`fixed right-6 bottom-6 z-50 flex max-w-md items-start gap-3 rounded-lg border p-3.5 shadow-[0_12px_32px_rgba(0,0,0,0.4)] ${cls}`}
    >
      <Icon size={18} className={`mt-px shrink-0 ${iconCls}`} />
      <span className="selectable grow">{toast.text}</span>
      <button
        aria-label="Cerrar aviso"
        onClick={() => showToast(null)}
        className="cursor-pointer text-muted hover:text-fg"
      >
        <X size={14} />
      </button>
    </div>
  );
}
