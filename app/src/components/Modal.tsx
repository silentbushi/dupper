import { X } from "lucide-react";
import { type ReactNode, useEffect } from "react";

interface ModalProps {
  title: string;
  description?: ReactNode;
  onClose: () => void;
  children?: ReactNode;
  footer: ReactNode;
  width?: number;
}

export function Modal({ title, description, onClose, children, footer, width = 560 }: ModalProps) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div
      className="fixed inset-0 z-40 flex items-center justify-center bg-[rgba(4,6,7,0.72)] p-6"
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <section
        role="dialog"
        aria-modal="true"
        aria-label={title}
        className="flex max-h-full w-full flex-col rounded-xl border border-line-2 bg-panel shadow-[0_24px_64px_rgba(0,0,0,0.5)]"
        style={{ maxWidth: width }}
      >
        <header className="flex items-start gap-3 px-5 pt-5 pb-3.5">
          <div className="flex grow flex-col gap-1">
            <h2 className="text-[17px] font-semibold">{title}</h2>
            {description && <p className="text-muted">{description}</p>}
          </div>
          <button
            aria-label="Cerrar"
            onClick={onClose}
            className="inline-flex h-7 w-7 cursor-pointer items-center justify-center rounded-md text-muted hover:bg-control-hover hover:text-fg"
          >
            <X size={16} />
          </button>
        </header>
        {children && <div className="overflow-auto px-5">{children}</div>}
        <footer className="flex flex-wrap items-center gap-2 px-5 pt-4 pb-5">{footer}</footer>
      </section>
    </div>
  );
}
