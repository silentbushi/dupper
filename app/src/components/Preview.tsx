import { convertFileSrc } from "@tauri-apps/api/core";
import { FileImage, FileVideo } from "lucide-react";
import { useState } from "react";
import type { FileEntry } from "../lib/api";
import { extension } from "../lib/format";

// Formats WebView2 renders natively. HEIC/RAW/HEVC need decoding in Rust (phase 2).
const NATIVE_IMAGES = new Set(["jpg", "jpeg", "jpe", "png", "webp", "gif", "bmp", "avif"]);
const NATIVE_VIDEOS = new Set(["mp4", "m4v", "webm", "mov"]);
const RAW = new Set(["dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "rw2", "rwl", "raf", "orf", "pef", "srw", "x3f", "3fr", "iiq"]);

export function formatBadge(path: string): string {
  const ext = extension(path);
  if (RAW.has(ext)) return "RAW";
  if (ext === "heic" || ext === "heif") return "HEIC";
  return ext.toUpperCase();
}

/** Renders the file itself when the webview can; a labelled placeholder otherwise. */
export function Preview({ file }: { file: FileEntry }) {
  const [failed, setFailed] = useState(false);
  const ext = extension(file.path);
  const src = convertFileSrc(file.path);

  if (!failed && NATIVE_IMAGES.has(ext)) {
    return (
      <img
        src={src}
        alt=""
        loading="lazy"
        draggable={false}
        onError={() => setFailed(true)}
        className="h-full w-full object-contain"
      />
    );
  }
  if (!failed && NATIVE_VIDEOS.has(ext)) {
    return (
      <video
        src={src}
        controls
        muted
        preload="metadata"
        onError={() => setFailed(true)}
        className="h-full w-full bg-black object-contain"
      />
    );
  }
  const Icon = file.kind === "video" ? FileVideo : FileImage;
  return (
    <div className="flex h-full w-full flex-col items-center justify-center gap-2 text-dim">
      <Icon size={32} strokeWidth={1.5} />
      <span className="chip">{formatBadge(file.path)}</span>
      <span className="px-4 text-center text-xs">
        {failed ? "No se pudo mostrar (códec no soportado)" : "Vista previa disponible en la fase 2"}
      </span>
    </div>
  );
}
