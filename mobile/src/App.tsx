import { Copy, Loader2, ScanSearch, Settings, Smartphone, Users } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { api, type Connection } from "./api";
import { Duplicates } from "./screens/Duplicates";
import { Pair } from "./screens/Pair";
import { People } from "./screens/People";
import { Phone } from "./screens/Phone";
import { Search } from "./screens/Search";
import { SettingsScreen } from "./screens/Settings";
import { Toast, ToastProvider } from "./ui";
import { Viewer, ViewerProvider } from "./viewer";

type Tab = "people" | "search" | "dupes" | "phone" | "settings";

const TABS: { id: Tab; label: string; icon: typeof Users }[] = [
  { id: "people", label: "Personas", icon: Users },
  { id: "search", label: "Buscar", icon: ScanSearch },
  { id: "dupes", label: "Duplicados", icon: Copy },
  { id: "phone", label: "Teléfono", icon: Smartphone },
  { id: "settings", label: "Ajustes", icon: Settings },
];

export default function App() {
  const [conn, setConn] = useState<Connection | null>(null);
  const [tab, setTab] = useState<Tab>("people");

  const refresh = useCallback(() => {
    void api.connection().then(setConn, (e) =>
      setConn({ paired: false, urls: [], connected: false, via: null, error: String(e), server: null }),
    );
  }, []);
  useEffect(refresh, [refresh]);

  if (!conn) {
    return (
      <div className="flex h-full items-center justify-center text-dim">
        <Loader2 className="animate-spin" />
      </div>
    );
  }

  return (
    <ToastProvider>
      <ViewerProvider>
        {!conn.paired ? (
          <Pair onPaired={refresh} />
        ) : (
          <div className="flex h-full flex-col">
            {!conn.connected && (
              <button
                onClick={refresh}
                className="bg-warn-bg px-4 py-2 text-left text-[13px] text-warn-fg"
                style={{ paddingTop: "max(8px, env(safe-area-inset-top))" }}
              >
                Sin conexión con el NAS. Toca para reintentar.
                {conn.error && <span className="block text-xs opacity-80">{conn.error}</span>}
              </button>
            )}
            <main className="min-h-0 grow overflow-y-auto" style={{ paddingTop: conn.connected ? "env(safe-area-inset-top)" : 0 }}>
              {tab === "people" && <People />}
              {tab === "search" && <Search />}
              {tab === "dupes" && <Duplicates />}
              {tab === "phone" && <Phone />}
              {tab === "settings" && <SettingsScreen conn={conn} onChanged={refresh} />}
            </main>
            <nav
              className="flex shrink-0 border-t border-line bg-sidebar"
              style={{ paddingBottom: "env(safe-area-inset-bottom)" }}
            >
              {TABS.map(({ id, label, icon: Icon }) => (
                <button
                  key={id}
                  onClick={() => setTab(id)}
                  className={`flex h-14 grow flex-col items-center justify-center gap-0.5 text-[11px] font-medium ${
                    tab === id ? "text-accent" : "text-dim"
                  }`}
                >
                  <Icon size={21} strokeWidth={tab === id ? 2.2 : 1.8} />
                  {label}
                </button>
              ))}
            </nav>
          </div>
        )}
        <Viewer />
        <Toast />
      </ViewerProvider>
    </ToastProvider>
  );
}
