import { AlertTriangle } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { Modal } from "../components/Modal";
import { PreferredFolders, RulesList } from "../components/RulesEditor";
import { api } from "../lib/api";
import { formatBytes, formatCount } from "../lib/format";
import { DEFAULT_RULES, type RuleSetting, toBackendRules } from "../lib/rules";
import { useStore } from "../store";

export function RulesModal({ onClose }: { onClose: () => void }) {
  const prefs = useStore((s) => s.prefs);
  const session = useStore((s) => s.session);
  const updatePrefs = useStore((s) => s.updatePrefs);
  const setSelection = useStore((s) => s.setSelection);
  const [rules, setRules] = useState<RuleSetting[]>(prefs.rules);
  const [folders, setFolders] = useState<string[]>(prefs.preferredFolders);
  const [preview, setPreview] = useState<string[]>([]);
  const similarCount = session?.summary.similar_groups ?? 0;

  useEffect(() => {
    let stale = false;
    void api.autoSelect(toBackendRules(rules, folders)).then((paths) => !stale && setPreview(paths));
    return () => {
      stale = true;
    };
  }, [rules, folders]);

  const previewBytes = useMemo(() => {
    const sizes = new Map<string, number>();
    session?.groups.forEach((g) => g.files.forEach((f) => sizes.set(f.path, f.size)));
    return preview.reduce((sum, p) => sum + (sizes.get(p) ?? 0), 0);
  }, [preview, session]);


  const apply = () => {
    updatePrefs({ rules, preferredFolders: folders });
    setSelection(preview);
    onClose();
  };

  return (
    <Modal
      title="Reglas de auto-selección"
      description="En cada grupo se conserva el archivo que gane según este orden; el resto se marca para borrar."
      onClose={onClose}
      width={640}
      footer={
        <>
          <button className="btn btn-ghost mr-auto" onClick={() => setRules(DEFAULT_RULES)}>
            Restablecer orden
          </button>
          <button className="btn" onClick={onClose}>
            Cancelar
          </button>
          <button className="btn btn-primary" onClick={apply} disabled={preview.length === 0}>
            Marcar {formatCount(preview.length)} archivos
          </button>
        </>
      }
    >
      <RulesList rules={rules} folders={folders} onChange={setRules} />

      <div className="mt-4 flex flex-col gap-2">
        <span className="label">Carpetas preferidas</span>
        <PreferredFolders folders={folders} onChange={setFolders} />
      </div>
      <div className="mt-4 flex flex-col gap-2.5 rounded-lg border border-line bg-input p-3.5">
        <span className="label">Vista previa (simulación, no se borra nada)</span>
        <div className="grid grid-cols-2 gap-3">
          <div className="flex flex-col">
            <span className="text-[11px] text-dim">Archivos a marcar</span>
            <span className="text-lg font-semibold">{formatCount(preview.length)}</span>
          </div>
          <div className="flex flex-col">
            <span className="text-[11px] text-dim">Espacio a liberar</span>
            <span className="text-lg font-semibold text-accent">{formatBytes(previewBytes)}</span>
          </div>
        </div>
      </div>

      <div className="mt-3 flex gap-2.5 rounded-lg border border-warn-line bg-warn-bg p-3 text-warn-fg">
        <AlertTriangle size={16} className="mt-px shrink-0 text-warn" />
        <div className="flex flex-col gap-1 text-xs">
          <span className="font-semibold">Solo duplicados exactos</span>
          <span>
            Las copias son idénticas byte a byte, así que conservar cualquiera no pierde información.
            {similarCount > 0 &&
              ` Los ${formatCount(similarCount)} grupos similares no se tocan: revísalos uno por uno (el orden de estas reglas decide cuál se recomienda conservar).`}
          </span>
        </div>
      </div>
    </Modal>
  );
}
