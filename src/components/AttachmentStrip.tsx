import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { ImagePlus, X, Loader2 } from "lucide-react";
import type { Attachment } from "../types";
import { api } from "../lib/api";
import { useI18n } from "../i18n";

export interface PendingAttachment {
  meta: Attachment;
  previewUrl: string;
}

export const MAX_ATTACHMENTS = 5;
export const MAX_DATA_URL_CACHE_ENTRIES = 64;
export const MAX_DATA_URL_CACHE_BYTES = 32 * 1024 * 1024; // 32 MB

export interface AttachmentUploadMessages {
  unsupportedImage?: string;
  maxLimit?: string;
}

/** Bounded LRU cache enforcing both entry count and UTF-16 byte budget limits. */
export class BoundedDataUrlLruCache {
  private map = new Map<string, { value: string; bytes: number }>();
  private totalBytes = 0;
  private readonly maxEntries: number;
  private readonly maxBytes: number;

  constructor(
    maxEntries = MAX_DATA_URL_CACHE_ENTRIES,
    maxBytes = MAX_DATA_URL_CACHE_BYTES
  ) {
    this.maxEntries = Math.max(1, maxEntries);
    this.maxBytes = Math.max(1, maxBytes);
  }

  get(key: string): string | undefined {
    const entry = this.map.get(key);
    if (!entry) return undefined;
    // Refresh recency
    this.map.delete(key);
    this.map.set(key, entry);
    return entry.value;
  }

  has(key: string): boolean {
    return this.map.has(key);
  }

  set(key: string, value: string): void {
    const bytes = value.length * 2;
    const existing = this.map.get(key);
    if (existing) {
      this.totalBytes -= existing.bytes;
      this.map.delete(key);
    }
    if (bytes > this.maxBytes) {
      return;
    }
    this.map.set(key, { value, bytes });
    this.totalBytes += bytes;
    while (
      this.map.size > this.maxEntries ||
      this.totalBytes > this.maxBytes
    ) {
      const oldestKey = this.map.keys().next().value;
      if (oldestKey === undefined) break;
      const oldest = this.map.get(oldestKey);
      this.map.delete(oldestKey);
      if (oldest) {
        this.totalBytes -= oldest.bytes;
      }
    }
  }

  get size(): number {
    return this.map.size;
  }

  get byteSize(): number {
    return this.totalBytes;
  }

  clear(): void {
    this.map.clear();
    this.totalBytes = 0;
  }
}

const dataUrlCache = new BoundedDataUrlLruCache();
const activeScopedDropTargets = new Set<React.RefObject<HTMLElement | null>>();

function isPointInsideElement(
  el: HTMLElement | null,
  pos?: { x: number; y: number } | null
): boolean {
  if (!el || !pos || typeof window === "undefined") return false;
  const dpr = window.devicePixelRatio || 1;
  const x = pos.x / dpr;
  const y = pos.y / dpr;
  const rect = el.getBoundingClientRect();
  return x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
}

function isClaimedByScopedDropTarget(
  pos?: { x: number; y: number } | null
): boolean {
  if (!pos || activeScopedDropTargets.size === 0) return false;
  for (const ref of activeScopedDropTargets) {
    if (isPointInsideElement(ref.current, pos)) {
      return true;
    }
  }
  return false;
}

export async function loadAttachmentDataUrl(attId: string): Promise<string> {
  const cached = dataUrlCache.get(attId);
  if (cached) return cached;
  const url = await api.readAttachmentDataUrl(attId);
  dataUrlCache.set(attId, url);
  return url;
}

export async function uploadImageFiles(
  files: FileList | File[],
  currentCount: number,
  messages?: AttachmentUploadMessages
): Promise<{ added: PendingAttachment[]; error?: string }> {
  const arr = Array.from(files).filter((f) => f.type.startsWith("image/"));
  if (arr.length === 0) {
    return {
      added: [],
      error:
        messages?.unsupportedImage ??
        "仅支持上传 PNG / JPEG / WebP / GIF 图片",
    };
  }
  const remain = Math.max(0, MAX_ATTACHMENTS - currentCount);
  if (remain === 0) {
    return {
      added: [],
      error:
        messages?.maxLimit ?? `单条消息最多附带 ${MAX_ATTACHMENTS} 张图片`,
    };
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
  currentCount: number,
  messages?: AttachmentUploadMessages
): Promise<{ added: PendingAttachment[]; error?: string }> {
  const imagePaths = paths.filter((p) =>
    /\.(png|jpe?g|webp|gif)$/i.test(p.trim())
  );
  if (imagePaths.length === 0) {
    return {
      added: [],
      error:
        messages?.unsupportedImage ??
        "仅支持拖入 PNG / JPEG / WebP / GIF 格式的图片",
    };
  }
  const remain = Math.max(0, MAX_ATTACHMENTS - currentCount);
  if (remain === 0) {
    return {
      added: [],
      error:
        messages?.maxLimit ?? `单条消息最多附带 ${MAX_ATTACHMENTS} 张图片`,
    };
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
  currentCount: number,
  messages?: AttachmentUploadMessages
): Promise<{ added: PendingAttachment[]; error?: string }> {
  const remain = Math.max(0, MAX_ATTACHMENTS - currentCount);
  if (remain === 0) {
    return {
      added: [],
      error:
        messages?.maxLimit ?? `单条消息最多附带 ${MAX_ATTACHMENTS} 张图片`,
    };
  }
  const paths = await api.pickImages();
  if (!paths || paths.length === 0) return { added: [] };
  return uploadImagePaths(paths, currentCount, messages);
}

/** Subscribes to Tauri v2 OS-level file/folder drag-drop events when enabled. */
export function useNativeImageDrop(
  enabled: boolean,
  onDropPaths: (paths: string[]) => void,
  onHoverChange?: (hovering: boolean) => void,
  acceptAnyPath = false,
  targetRef?: React.RefObject<HTMLElement | null>
) {
  const dropRef = useRef(onDropPaths);
  const hoverRef = useRef(onHoverChange);
  const targetRefRef = useRef(targetRef);
  dropRef.current = onDropPaths;
  hoverRef.current = onHoverChange;
  targetRefRef.current = targetRef;

  useEffect(() => {
    const activeTarget = targetRefRef.current;
    if (!enabled) {
      hoverRef.current?.(false);
      return;
    }
    if (activeTarget) {
      activeScopedDropTargets.add(activeTarget);
    }
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    let lastPathsMatch = false;

    const pathsMatch = (paths: string[]) =>
      acceptAnyPath
        ? paths.length > 0
        : paths.some((p) => /\.(png|jpe?g|webp|gif)$/i.test(p.trim()));

    const shouldHandleAt = (pos?: { x: number; y: number } | null) => {
      if (activeTarget) {
        return isPointInsideElement(activeTarget.current, pos);
      }
      return !isClaimedByScopedDropTarget(pos);
    };

    try {
      getCurrentWebview()
        .onDragDropEvent((event) => {
          if (cancelled) return;
          const payload = event.payload;
          if (payload.type === "enter") {
            lastPathsMatch = pathsMatch(payload.paths);
            hoverRef.current?.(
              lastPathsMatch && shouldHandleAt(payload.position)
            );
          } else if (payload.type === "over") {
            hoverRef.current?.(
              lastPathsMatch && shouldHandleAt(payload.position)
            );
          } else if (payload.type === "drop") {
            const canHandle = shouldHandleAt(payload.position);
            lastPathsMatch = false;
            hoverRef.current?.(false);
            if (canHandle && payload.paths.length > 0) {
              dropRef.current(payload.paths);
            }
          } else if (payload.type === "leave") {
            lastPathsMatch = false;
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
      if (activeTarget) {
        activeScopedDropTargets.delete(activeTarget);
      }
      unlisten?.();
      hoverRef.current?.(false);
    };
  }, [enabled, acceptAnyPath, targetRef]);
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
  const { t } = useI18n();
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
            title={t("composer.attachments.removeImage")}
            className="absolute top-1 right-1 p-0.5 rounded-full bg-black/60 text-slate-300 hover:text-white hover:bg-rose-500/80 transition-colors cursor-pointer"
          >
            <X className="w-3 h-3" />
          </button>
        </div>
      ))}

      {uploading && (
        <span className="inline-flex items-center gap-1.5 px-2 py-1 text-[11px] text-indigo-300">
          <Loader2 className="w-3 h-3 animate-spin" />
          {t("composer.attachments.processing")}
        </span>
      )}

      {onAddClick && items.length < MAX_ATTACHMENTS && !uploading && (
        <button
          type="button"
          onClick={onAddClick}
          className="inline-flex items-center gap-1 px-2 py-1.5 rounded-lg text-[11px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.07] border border-dashed border-white/[0.12] cursor-pointer"
        >
          <ImagePlus className="w-3.5 h-3.5" />
          {t("composer.attachments.addMore", {
            current: items.length,
            max: MAX_ATTACHMENTS,
          })}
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
  const { t } = useI18n();
  const [urls, setUrls] = useState<Record<string, string>>({});
  const [lightbox, setLightbox] = useState<{ src: string; name: string } | null>(
    null
  );

  useEffect(() => {
    if (!attachments || attachments.length === 0) return;
    let cancelled = false;
    for (const att of attachments) {
      const cached = dataUrlCache.get(att.id);
      if (cached) {
        setUrls((prev) =>
          prev[att.id] ? prev : { ...prev, [att.id]: cached }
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
              {t("composer.attachments.lightboxHint", { name: lightbox.name })}
            </span>
          </div>,
          document.body
        )}
    </>
  );
};
