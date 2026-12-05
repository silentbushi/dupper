import { Film, Loader2, Search as SearchIcon, Sparkles, X } from "lucide-react";
import { useEffect, useState } from "react";
import { api, fileName, media, type MediaFilter, type SearchHit } from "../api";
import { Empty, formatClock, Header, MediaChips, useToast } from "../ui";
import { useViewer, type Viewable } from "../viewer";

const PAGE = 60;
const EXAMPLES = ["perro en la playa", "atardecer", "concierto", "comida", "nieve", "selfie"];

type Query = { kind: "text"; text: string } | { kind: "similar"; item: number; path: string };

export function Search() {
  const toast = useToast();
  const view = useViewer();
  const [text, setText] = useState("");
  const [query, setQuery] = useState<Query | null>(null);
  const [filter, setFilter] = useState<MediaFilter>("all");
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [loading, setLoading] = useState(false);
  const [more, setMore] = useState(false);

  const fetchPage = (q: Query, skip: number) =>
    q.kind === "text" ? api.searchText(q.text, filter, skip, PAGE) : api.searchSimilar(q.item, filter, skip, PAGE);

  useEffect(() => {
    if (!query) return;
    let stale = false;
    setLoading(true);
    fetchPage(query, 0).then(
      (page) => {
        if (stale) return;
        setHits(page);
        setMore(page.length === PAGE);
        setLoading(false);
      },
      (e) => {
        if (stale) return;
        setLoading(false);
        toast({ kind: "error", text: String(e) });
      },
    );
    return () => {
      stale = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [query, filter]);

  const similar = (v: Viewable) => {
    if (v.item != null) setQuery({ kind: "similar", item: v.item, path: v.path });
  };

  return (
    <div className="flex flex-col pb-6">
      <Header title="Buscar" />
      <form
        className="flex flex-col gap-3 px-4 pb-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (text.trim()) setQuery({ kind: "text", text: text.trim() });
          (document.activeElement as HTMLElement | null)?.blur();
        }}
      >
        <div className="relative">
          <SearchIcon size={18} className="pointer-events-none absolute top-1/2 left-3.5 -translate-y-1/2 text-dim" />
          <input
            className="input h-12 rounded-xl pl-11 text-[16px]"
            value={text}
            placeholder="¿Qué buscas?"
            enterKeyHint="search"
            spellCheck={false}
            onChange={(e) => setText(e.target.value)}
          />
        </div>
        <MediaChips value={filter} onChange={setFilter} />
        {query?.kind === "similar" && (
          <span className="flex items-center gap-2 self-start rounded-full bg-accent-soft py-1 pr-1 pl-3 text-[13px]">
            <Sparkles size={13} /> Parecidas a {fileName(query.path)}
            <button aria-label="Quitar" className="flex h-7 w-7 items-center justify-center" onClick={() => setQuery(null)}>
              <X size={14} />
            </button>
          </span>
        )}
        {!query && (
          <div className="flex flex-wrap gap-1.5">
            {EXAMPLES.map((ex) => (
              <button
                key={ex}
                type="button"
                className="h-8 rounded-full border border-line-2 px-3 text-[13px] text-muted"
                onClick={() => {
                  setText(ex);
                  setQuery({ kind: "text", text: ex });
                }}
              >
                {ex}
              </button>
            ))}
          </div>
        )}
      </form>

      {loading && hits.length === 0 && (
        <Empty>
          <Loader2 className="mx-auto animate-spin" />
        </Empty>
      )}
      {query && !loading && hits.length === 0 && <Empty>Sin resultados.</Empty>}
      <div className="grid grid-cols-3 gap-1 px-1">
        {hits.map((h, i) => (
          <button
            key={h.item}
            className="relative aspect-square overflow-hidden rounded-md bg-panel-2"
            onClick={() =>
              view({
                items: hits.map((x) => ({ path: x.path, ms: x.video_ms, item: x.item })),
                index: i,
                onSimilar: similar,
              })
            }
          >
            <img src={media.thumb(h.path, h.video_ms)} alt="" loading="lazy" className="h-full w-full object-cover" />
            {h.video_ms !== null && (
              <span className="absolute bottom-1 left-1 flex items-center gap-0.5 rounded bg-black/60 px-1 text-[10px] font-semibold text-white">
                <Film size={9} /> {formatClock(h.video_ms)}
              </span>
            )}
          </button>
        ))}
      </div>
      {more && query && (
        <button
          className="btn mx-4 mt-3 h-11"
          onClick={() =>
            void fetchPage(query, hits.length).then((page) => {
              setHits([...hits, ...page]);
              setMore(page.length === PAGE);
            })
          }
        >
          Cargar más
        </button>
      )}
    </div>
  );
}
