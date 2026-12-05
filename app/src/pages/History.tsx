import { PenLine, Trash2, Undo2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Modal } from "../components/Modal";
import { api, type OpOutcome, type OpState, type Operation } from "../lib/api";
import { formatBytes, formatCount, formatUnix } from "../lib/format";
import { useStore } from "../store";

const STATE_CHIP: Record<OpState, { text: string; cls: string }> = {
  quarantined: { text: "En cuarentena", cls: "bg-warn-bg text-warn" },
  applied: { text: "Renombrado", cls: "bg-accent-soft text-accent" },
  restored: { text: "Deshecho", cls: "bg-[#1f262b] text-muted" },
  purged: { text: "Eliminado", cls: "bg-[#1f262b] text-dim" },
};

export function History() {
  const showToast = useStore((s) => s.showToast);
  const filesMoved = useStore((s) => s.filesMoved);
  const [ops, setOps] = useState<Operation[] | null>(null);
  const [purging, setPurging] = useState<Operation | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const reload = useCallback(() => {
    void api.listOperations().then(setOps, (e) => showToast({ kind: "error", text: String(e) }));
  }, [showToast]);
  useEffect(reload, [reload]);

  const report = (verb: string, out: OpOutcome, extra = "") => {
    if (out.failed.length === 0) {
      showToast({ kind: "ok", text: `${formatCount(out.done)} archivos ${verb} (${formatBytes(out.bytes)}).${extra}` });
    } else {
      showToast({
        kind: "warn",
        text: `${formatCount(out.done)} ${verb}; ${formatCount(out.failed.length)} con error. Primer error: ${out.failed[0].message}`,
      });
    }
  };

  const run = async (op: Operation, action: "undo" | "purge") => {
    setBusy(`${op.source}-${op.id}`);
    try {
      if (action === "undo" && op.kind === "rename") {
        const out = await api.undoOperation(op.id, op.source);
        report("recuperaron su nombre anterior", out);
        filesMoved();
      } else if (action === "undo") {
        report("restaurados", await api.undoOperation(op.id, op.source), " Vuelve a escanear para verlos en Duplicados.");
      } else {
        report("eliminados definitivamente", await api.purgeOperation(op.id, op.source));
      }
    } catch (e) {
      showToast({ kind: "error", text: String(e) });
    }
    setBusy(null);
    setPurging(null);
    reload();
  };

  return (
    <div className="flex max-w-[1000px] flex-col gap-6 px-9 pt-7 pb-10">
      <header className="flex flex-col gap-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Historial</h1>
        <p className="text-muted">
          Cada envío a la cuarentena y cada renombrado es una operación. Deshazla si te equivocaste, o vacía la
          cuarentena para liberar el espacio.
        </p>
      </header>

      {ops === null ? null : ops.length === 0 ? (
        <div className="card p-6 text-center text-muted">Todavía no hay operaciones.</div>
      ) : (
        <ol className="card flex flex-col">
          {ops.map((op, i) => {
            const chip = STATE_CHIP[op.state];
            const rename = op.kind === "rename";
            return (
              <li key={`${op.source}-${op.id}`} className={`flex flex-wrap items-center gap-4 p-4 ${i > 0 ? "border-t border-line" : ""}`}>
                <span
                  className={`flex h-8 w-8 items-center justify-center rounded-md ${
                    rename ? "bg-accent-soft text-accent" : "bg-danger-bg text-danger"
                  }`}
                >
                  {rename ? <PenLine size={15} /> : <Trash2 size={15} />}
                </span>
                <div className="flex min-w-0 grow flex-col">
                  <span>
                    {rename ? "Renombrado de " : "Cuarentena de "}
                    {formatCount(op.files)} archivos{rename ? "" : ` · ${formatBytes(op.bytes)}`}
                    <span className={`chip ml-2 ${chip.cls}`}>{chip.text}</span>
                    {op.source === "nas" && <span className="chip ml-1.5 bg-accent-soft text-accent">NAS</span>}
                  </span>
                  <span className="truncate text-xs text-dim">
                    {formatUnix(op.created_at)} · <span className="font-mono">{op.root}</span>
                  </span>
                </div>
                {(op.state === "quarantined" || op.state === "applied") && (
                  <div className="flex gap-2">
                    <button className="btn h-8 text-xs" disabled={busy !== null} onClick={() => void run(op, "undo")}>
                      <Undo2 size={14} /> {busy === `${op.source}-${op.id}` ? "Deshaciendo…" : "Deshacer"}
                    </button>
                    {op.state === "quarantined" && (
                      <button
                        className="btn btn-ghost h-8 text-xs text-danger"
                        disabled={busy !== null}
                        onClick={() => setPurging(op)}
                      >
                        Vaciar
                      </button>
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ol>
      )}

      {purging && (
        <Modal
          title="Eliminar definitivamente"
          description={
            <>
              Se borrarán {formatCount(purging.files)} archivos ({formatBytes(purging.bytes)}) de la cuarentena de{" "}
              <span className="font-mono text-fg">{purging.root}</span>. Esta acción no se puede deshacer.
            </>
          }
          onClose={() => busy === null && setPurging(null)}
          footer={
            <>
              <button className="btn ml-auto" disabled={busy !== null} onClick={() => setPurging(null)}>
                Cancelar
              </button>
              <button className="btn btn-danger" disabled={busy !== null} onClick={() => void run(purging, "purge")}>
                {busy !== null ? "Eliminando…" : "Eliminar definitivamente"}
              </button>
            </>
          }
        />
      )}
    </div>
  );
}
