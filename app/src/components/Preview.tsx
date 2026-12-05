import { convertFileSrc } from "@tauri-apps/api/core";
import { FileImage, FileVideo, Loader2 } from "lucide-react";
import { useEffect, useState } from "react";
import { api, type FileEntry } from "../lib/api";
import { extension } from "../lib/format";

// Formats WebView2 renders natively; anything else gets a JPEG preview from Rust.
const NATIVE_IMAGES = new Set(["jpg", "jpeg", "jpe", "png", "webp", "gif", "bmp", "avif"]);
const NATIVE_VIDEOS = new Set(["mp4", "m4v", "webm", "mov"]);
const RAW = new Set(["dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "rw2", "rwl", "raf", "orf", "pef", "srw", "x3f", "3fr", "iiq"]);

export function formatBadge(path: string): string {
  const ext = extension(path);
  if (RAW.has(ext)) return "RAW";
  if (ext === "heic" || ext === "heif") return "HEIC";
  return ext.toUpperCase();
}

type Mode = "native" | "thumbnail" | "failed";

/** Shows the file itself when the webview can, otherwise a generated preview
 * (HEIC, RAW, or a video whose codec the webview can't play, like HEVC). */
export function Preview({ file, startMs }: { file: FileEntry; startMs?: number }) {
  const ext = extension(file.path);
  const native = file.kind === "video" ? NATIVE_VIDEOS.has(ext) : NATIVE_IMAGES.has(ext);
  const [mode, setMode] = useState<Mode>(native ? "native" : "thumbnail");
  const [thumb, setThumb] = useState<string | null>(null);

  useEffect(() => {
    if (mode !== "thumbnail" || thumb) return;
    let stale = false;
    api.thumbnail(file.path).then(
      (p) => !stale && setThumb(convertFileSrc(p)),
      () => !stale && setMode("failed"),
    );
    return () => {
      stale = true;
    };
  }, [mode, thumb, file.path]);

  const src = convertFileSrc(file.path);
  if (mode === "native" && file.kind === "image") {
    return (
      <img
        src={src}
        alt=""
        loading="lazy"
        draggable={false}
        onError={() => setMode("thumbnail")}
        className="h-full w-full object-contain"
      />
    );
  }
  if (mode === "native") {
    return (
      <video
        src={startMs ? `${src}#t=${(startMs / 1000).toFixed(1)}` : src}
        controls
        muted
        preload="metadata"
        onError={() => setMode("thumbnail")}
        className="h-full w-full bg-black object-contain"
      />
    );
  }
  if (mode === "thumbnail" && thumb) {
    return <img src={thumb} alt="" draggable={false} className="h-full w-full object-contain" />;
  }

  const Icon = file.kind === "video" ? FileVideo : FileImage;
  return (
    <div className="flex h-full w-full flex-col items-center justify-center gap-2 text-dim">
      {mode === "thumbnail" ? <Loader2 size={24} className="animate-spin" /> : <Icon size={32} strokeWidth={1.5} />}
      <span className="chip">{formatBadge(file.path)}</span>
      {mode === "failed" && <span className="px-4 text-center text-xs">No se pudo generar la vista previa</span>}
    </div>
  );
}
