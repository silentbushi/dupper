import { Loader2 } from "lucide-react";
import { useEffect, useState } from "react";
import { api, type ScanSession } from "../api";
import { Empty, formatBytes, formatCount, Header, useToast } from "../ui";

/** The desktop's last scan, as kept on the NAS (review and quarantine come in 7d). */
export function Duplicates() {
  const toast = useToast();
  const [session, setSession] = useState<ScanSession | null | undefined>(undefined);

  useEffect(() => {
    api.session().then(setSession, (e) => {
      setSession(null);
      toast({ kind: "error", text: String(e) });
    });
  }, [toast]);

  if (session === undefined) {
    return (
      <Empty>
        <Loader2 className="mx-auto animate-spin" />
      </Empty>
    );
  }
  const groups = session?.groups ?? [];
  const reclaimable = groups.reduce((n, g) => n + g.reclaimable_bytes, 0);
  return (
    <div className="flex flex-col pb-6">
      <Header title="Duplicados" />
      {groups.length === 0 ? (
        <Empty>No hay duplicados pendientes. Escanea una carpeta desde Dupper en el PC.</Empty>
      ) : (
        <p className="px-4 text-muted">
          {formatCount(groups.length)} grupos · {formatBytes(reclaimable)} recuperables
        </p>
      )}
    </div>
  );
}
