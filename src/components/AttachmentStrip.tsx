import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { ImagePlus, X, Loader2 } from "lucide-react";
import type { Attachment } from "../types";
import { api } from "../lib/api";

export interface PendingAttachment {
  meta: Attachment;
  previewUrl: string;
}

export const MAX_ATTACHMENTS = 5;

const dataUrlCache = new Map<string, string>();

export async function loadAttachmentDataUrl(attId: string): Promise<string> {
  const cached = dataUrlCache.get(attId);
  if (cached) return cached;
  const url = await api.readAttachmentDataUrl(attId);
  dataUrlCache.set(attId, url);
  return url;
}

export async function uploadImageFiles(
  files: FileList | File[],
  currentCount: number
): Promise<{ added: PendingAttachment[]; error?: string }> {
  const arr = Array.from(files).filter((f) => f.type.startsWith("image/"));
  if (arr.length === 0) {
    return { added: [], error: "仅支持上传 PNG / JPEG / WebP / GIF 图片" };
  }
  const remain = Math.max(0, MAX_ATTACHMENTS - currentCount);
  if (remain === 0) {
    return { added: [], error: `单条消息最多附带 ${MAX_ATTACHMENTS} 张图片` };
  }
  const slice = arr.slice(0, remain);
  const added: PendingAttachment[] = [];
  let lastError: string | undefined;

  for (const file of slice) {
    try {
      const buf = await file.arrayBuffer();
      const bytes = Array.from(new Uint8Array(buf));
      const meta = await api.saveAttachmentBytes(bytes, file.name || "pasted.png");
      const previewUrl = await loadAttachmentDataUrl(meta.id);
      added.push({ meta, previewUrl });
    } catch (e) {
      lastError = String(e);
    }
  }
  return { added, error: lastError };
}

export async function uploadImagePaths(
  paths: string[],
  currentCount: number
): Promise<{ added: PendingAttachment[]; error?: string }> {
  const imagePaths = paths.filter((p) =>
    /\.(png|jpe?g|webp|gif)$/i.test(p.trim())
  );
  if (imagePaths.length === 0) {
    return { added: [], error: "仅支持拖入 PNG / JPEG / WebP / GIF 格式的图片" };
  }
  const remain = Math.max(0, MAX_ATTACHMENTS - currentCount);
  if (remain === 0) {
    return { added: [], error: `单条消息最多附带 ${MAX_ATTACHMENTS} 张图片` };
  }
  const added: PendingAttachment[] = [];
  let lastError: string | undefined;

  for (const p of imagePaths.slice(0, remain)) {
    try {
      const meta = await api.saveAttachmentPath(p);
      const previewUrl = await loadAttachmentDataUrl(meta.id);
      added.push({ meta, previewUrl });
    } catch (e) {
      lastError = String(e);
    }
  }
  return { added, error: lastError };
}

export async function pickAndUploadImages(
  currentCount: number
): Promise<{ added: PendingAttachment[]; error?: string }> {
  const remain = Math.max(0, MAX_ATTACHMENTS - currentCount);
  if (remain === 0) {
    return { added: [], error: `单条消息最多附带 ${MAX_ATTACHMENTS} 张图片` };
  }
  const paths = await api.pickImages();
  if (!paths || paths.length === 0) return { added: [] };
  return uploadImagePaths(paths, currentCount);
}

/** Subscribes to Tauri v2 OS-level file/folder drag-drop events when enabled. */
export function useNativeImageDrop(
  enabled: boolean,
  onDropPaths: (paths: string[]) => void,
  onHoverChange?: (hovering: boolean) => void,
  acceptAnyPath = false
) {
  const dropRef = useRef(onDropPaths);
  const hoverRef = useRef(onHoverChange);
  dropRef.current = onDropPaths;
  hoverRef.current = onHoverChange;

  useEffect(() => {
    if (!enabled) {
      hoverRef.current?.(false);
      return;
    }
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    try {
      getCurrentWebview()
        .onDragDropEvent((event) => {
          if (cancelled) return;
          const payload = event.payload;
          if (payload.type === "enter") {
            const ok =
              acceptAnyPath
                ? payload.paths.length > 0
                : payload.paths.some((p) =>
                    /\.(png|jpe?g|webp|gif)$/i.test(p.trim())
                  );
            if (ok) hoverRef.current?.(true);
          } else if (payload.type === "drop") {
            hoverRef.current?.(false);
            if (payload.paths.length > 0) {
              dropRef.current(payload.paths);
            }
          } else if (payload.type === "leave") {
            hoverRef.current?.(false);
          }
        })
        .then((u) => {
          if (cancelled) {
            u();
          } else {
            unlisten = u;
          }
        })
        .catch(() => {});
    } catch {
      // ignore outside Tauri runtime
    }
    return () => {
      cancelled = true;
      unlisten?.();
      hoverRef.current?.(false);
    };
  }, [enabled, acceptAnyPath]);
}

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

interface PendingAttachmentBarProps {
  items: PendingAttachment[];
  onRemove: (id: string) => void;
  onAddClick?: () => void;
  uploading?: boolean;
}

export const PendingAttachmentBar: React.FC<PendingAttachmentBarProps> = ({
  items,
  onRemove,
  onAddClick,
  uploading = false,
}) => {
  if (items.length === 0 && !uploading) return null;

  return (
    <div className="flex items-center gap-2 flex-wrap px-2.5 py-2 border-b border-white/[0.06] bg-[#101420]/90">
      {items.map((item) => (
        <div
          key={item.meta.id}
          className="relative group flex items-center gap-2 pl-1.5 pr-6 py-1 rounded-lg bg-white/[0.05] border border-white/[0.09] max-w-[190px]"
        >
          <img
            src={item.previewUrl}
            alt={item.meta.fileName}
            className="w-8 h-8 rounded object-cover shrink-0 bg-black/40"
          />
          <div className="min-w-0">
            <p className="text-[11px] text-slate-200 truncate">
              {item.meta.fileName}
            </p>
            <p className="text-[10px] text-slate-500 font-mono tabular-nums">
              {formatBytes(item.meta.byteSize)}
            </p>
          </div>
          <button
            type="button"
            onClick={() => onRemove(item.meta.id)}
            title="移除图片"
            className="absolute top-1 right-1 p-0.5 rounded-full bg-black/60 text-slate-300 hover:text-white hover:bg-rose-500/80 transition-colors cursor-pointer"
          >
            <X className="w-3 h-3" />
          </button>
        </div>
      ))}

      {uploading && (
        <span className="inline-flex items-center gap-1.5 px-2 py-1 text-[11px] text-indigo-300">
          <Loader2 className="w-3 h-3 animate-spin" />
          处理图片中...
        </span>
      )}

      {onAddClick && items.length < MAX_ATTACHMENTS && !uploading && (
        <button
          type="button"
          onClick={onAddClick}
          className="inline-flex items-center gap-1 px-2 py-1.5 rounded-lg text-[11px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.07] border border-dashed border-white/[0.12] cursor-pointer"
        >
          <ImagePlus className="w-3.5 h-3.5" />
          继续加图 ({items.length}/{MAX_ATTACHMENTS})
        </button>
      )}
    </div>
  );
};

interface AttachmentGalleryProps {
  attachments?: Attachment[];
}

export const AttachmentGallery: React.FC<AttachmentGalleryProps> = ({
  attachments,
}) => {
  const [urls, setUrls] = useState<Record<string, string>>({});
  const [lightbox, setLightbox] = useState<{ src: string; name: string } | null>(
    null
  );

  useEffect(() => {
    if (!attachments || attachments.length === 0) return;
    let cancelled = false;
    for (const att of attachments) {
      if (dataUrlCache.has(att.id)) {
        setUrls((prev) =>
          prev[att.id] ? prev : { ...prev, [att.id]: dataUrlCache.get(att.id)! }
        );
        continue;
      }
      loadAttachmentDataUrl(att.id)
        .then((u) => {
          if (!cancelled) {
            setUrls((prev) => ({ ...prev, [att.id]: u }));
          }
        })
        .catch(() => {});
    }
    return () => {
      cancelled = true;
    };
  }, [attachments]);

  useEffect(() => {
    if (!lightbox) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setLightbox(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [lightbox]);

  if (!attachments || attachments.length === 0) return null;

  return (
    <>
      <div className="mt-2 flex flex-wrap gap-2">
        {attachments.map((att) => {
          const src = urls[att.id];
          return (
            <button
              key={att.id}
              type="button"
              onClick={() => src && setLightbox({ src, name: att.fileName })}
              className="rounded-lg overflow-hidden border border-white/[0.12] hover:border-indigo-400/50 bg-black/30 w-[84px] h-[64px] flex items-center justify-center cursor-pointer transition-colors"
              title={`${att.fileName} (${formatBytes(att.byteSize)})`}
            >
              {src ? (
                <img
                  src={src}
                  alt={att.fileName}
                  className="w-full h-full object-cover"
                />
              ) : (
                <Loader2 className="w-3.5 h-3.5 animate-spin text-slate-400" />
              )}
            </button>
          );
        })}
      </div>

      {lightbox &&
        createPortal(
          <div
            onClick={() => setLightbox(null)}
            className="fixed inset-0 z-[10000] bg-black/85 flex flex-col items-center justify-center p-6 cursor-zoom-out"
          >
            <img
              src={lightbox.src}
              alt={lightbox.name}
              onClick={(e) => e.stopPropagation()}
              className="max-w-[90vw] max-h-[84vh] rounded-xl border border-white/[0.12] shadow-2xl object-contain cursor-default"
            />
            <span className="mt-3 text-[12px] text-slate-400">
              {lightbox.name} · 点击空白处或按 Esc 关闭
            </span>
          </div>,
          document.body
        )}
    </>
  );
};
