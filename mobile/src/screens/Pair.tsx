import { Link2, Loader2 } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import { useToast } from "../ui";

/** First run: pairing with the library server on the NAS. */
export function Pair({ onPaired }: { onPaired: () => void }) {
  const toast = useToast();
  const [home, setHome] = useState("https://192.168.0.48:8790");
  const [tailscale, setTailscale] = useState("https://100.65.75.24:8790");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);

  const pair = async () => {
    setBusy(true);
    try {
      await api.pair([home, tailscale], code);
      toast({ kind: "ok", text: "Teléfono emparejado con el NAS" });
      onPaired();
    } catch (e) {
      toast({ kind: "error", text: String(e) });
    }
    setBusy(false);
  };

  return (
    <div className="flex h-full flex-col gap-5 overflow-y-auto px-5 py-8" style={{ paddingTop: "max(32px, env(safe-area-inset-top))" }}>
      <div className="flex flex-col gap-1.5">
        <h1 className="text-[26px] font-semibold tracking-tight">Dupper</h1>
        <p className="text-muted">
          Tus fotos y videos del NAS, con personas y búsqueda por contenido. Funciona en casa y por Tailscale, aunque el
          PC esté apagado.
        </p>
      </div>
      <form
        className="card flex flex-col gap-3 p-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy) void pair();
        }}
      >
        <label className="flex flex-col gap-1">
          <span className="label">Dirección en casa</span>
          <input className="input h-12 text-[15px]" value={home} onChange={(e) => setHome(e.target.value)} inputMode="url" spellCheck={false} />
        </label>
        <label className="flex flex-col gap-1">
          <span className="label">Dirección por Tailscale</span>
          <input className="input h-12 text-[15px]" value={tailscale} onChange={(e) => setTailscale(e.target.value)} inputMode="url" spellCheck={false} />
        </label>
        <label className="flex flex-col gap-1">
          <span className="label">Código</span>
          <input
            className="input h-12 text-center text-[20px] tracking-[0.3em] uppercase"
            value={code}
            placeholder="ABCD2345"
            maxLength={8}
            onChange={(e) => setCode(e.target.value.toUpperCase())}
            autoCapitalize="characters"
            spellCheck={false}
          />
        </label>
        <button type="submit" className="btn btn-primary h-12 text-[15px]" disabled={busy || code.trim().length < 8}>
          {busy ? <Loader2 size={18} className="animate-spin" /> : <Link2 size={18} />} Emparejar
        </button>
        <p className="text-[13px] text-dim">
          Pide el código en Dupper del PC: Ajustes › Biblioteca en el NAS › Emparejar un teléfono. Dura 10 minutos.
        </p>
      </form>
    </div>
  );
}
