import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { FileCode2, FileSpreadsheet, FileText, Loader2, Paperclip, X } from "lucide-react";
import type { Attachment } from "../types";
import { api } from "../lib/api";
import { appStore } from "../store/appStore";
import {
  BoundedDataUrlLruCache,
  MAX_DATA_URL_CACHE_BYTES,
  MAX_DATA_URL_CACHE_ENTRIES,
} from "../lib/dataUrlCache";
import { useI18n } from "../i18n";

export {
  BoundedDataUrlLruCache,
  MAX_DATA_URL_CACHE_BYTES,
  MAX_DATA_URL_CACHE_ENTRIES,
};

export interface PendingAttachment {
  meta: Attachment;
  /** Data URL thumbnail for image attachments; `null` for document/code files. */
  previewUrl: string | null;
}

export const MAX_ATTACHMENTS = 5;

export interface AttachmentUploadMessages {
  unsupportedImage?: string;
  maxLimit?: string;
}

const dataUrlCache = new BoundedDataUrlLruCache();
const activeScopedDropTargets = new Set<React.RefObject<HTMLElement | null>>();

export function isImageAttachment(
  att: Pick<Attachment, "mimeType" | "fileName">
): boolean {
  if (att.mimeType && att.mimeType.toLowerCase().startsWith("image/")) {
    return true;
  }
  return /\.(png|jpe?g|webp|gif)$/i.test(att.fileName || "");
}

export function isTextPreviewableAttachment(
  att: Pick<Attachment, "mimeType" | "fileName">
): boolean {
  const mime = (att.mimeType || "").toLowerCase();
  if (
    mime.startsWith("text/") ||
    mime === "application/json" ||
    mime === "application/toml" ||
    mime === "application/xml" ||
    mime === "application/sql"
  ) {
    return true;
  }
  return false;
}

function getFileExtBadge(fileName: string): string {
  const idx = fileName.lastIndexOf(".");
  if (idx <= 0 || idx === fileName.length - 1) return "FILE";
  return fileName.slice(idx + 1).toUpperCase().slice(0, 5);
}

function renderFileBadgeIcon(att: Pick<Attachment, "mimeType" | "fileName">) {
  const lower = (att.fileName || "").toLowerCase();
  if (/\.(csv|tsv|xlsx|ods)$/.test(lower)) {
    return <FileSpreadsheet className="w-4 h-4 text-emerald-300 shrink-0" />;
  }
  if (
    /\.(ts|tsx|js|jsx|rs|py|go|java|kt|swift|c|cpp|h|json|yaml|yml|toml|sql|sh|html|css|xml)$/.test(
      lower
    )
  ) {
    return <FileCode2 className="w-4 h-4 text-sky-300 shrink-0" />;
  }
  return <FileText className="w-4 h-4 text-indigo-300 shrink-0" />;
}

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

/** Uploads pasted or DOM-dropped images and supported document/code files. */
export async function uploadImageFiles(
  files: FileList | File[],
  currentCount: number,
  messages?: AttachmentUploadMessages
): Promise<{ added: PendingAttachment[]; error?: string }> {
  const arr = Array.from(files).filter((f) => f && f.size >= 0);
  if (arr.length === 0) {
    return {
      added: [],
      error:
        messages?.unsupportedImage ??
        "不支持该文件格式，支持图片、PDF、Office 文档及常见文本/日志/代码文件",
    };
  }
  const remain = Math.max(0, MAX_ATTACHMENTS - currentCount);
  if (remain === 0) {
    return {
      added: [],
      error:
        messages?.maxLimit ?? `单条消息最多附带 ${MAX_ATTACHMENTS} 个附件`,
    };
  }
  const slice = arr.slice(0, remain);
  const added: PendingAttachment[] = [];
  let lastError: string | undefined;

  for (const file of slice) {
    try {
      const buf = await file.arrayBuffer();
      const bytes = Array.from(new Uint8Array(buf));
      const fallbackName = file.type.startsWith("image/")
        ? "pasted.png"
        : "attachment.txt";
      const meta = await api.saveAttachmentBytes(
        bytes,
        file.name || fallbackName
      );
      const previewUrl = isImageAttachment(meta)
        ? await loadAttachmentDataUrl(meta.id)
        : null;
      added.push({ meta, previewUrl });
    } catch (e) {
      lastError = String(e);
    }
  }
  return { added, error: lastError };
}

/** Uploads OS-picked or Finder-dropped file paths (backend validates allowed types & magic bytes). */
export async function uploadImagePaths(
  paths: string[],
  currentCount: number,
  messages?: AttachmentUploadMessages
): Promise<{ added: PendingAttachment[]; error?: string }> {
  const cleanPaths = paths.map((p) => p.trim()).filter(Boolean);
  if (cleanPaths.length === 0) {
    return {
      added: [],
      error:
        messages?.unsupportedImage ??
        "不支持该文件格式，支持图片、PDF、Office 文档及常见文本/日志/代码文件",
    };
  }
  const remain = Math.max(0, MAX_ATTACHMENTS - currentCount);
  if (remain === 0) {
    return {
      added: [],
      error:
        messages?.maxLimit ?? `单条消息最多附带 ${MAX_ATTACHMENTS} 个附件`,
    };
  }
  const added: PendingAttachment[] = [];
  let lastError: string | undefined;

  for (const p of cleanPaths.slice(0, remain)) {
    try {
      const meta = await api.saveAttachmentPath(p);
      const previewUrl = isImageAttachment(meta)
        ? await loadAttachmentDataUrl(meta.id)
        : null;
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
        messages?.maxLimit ?? `单条消息最多附带 ${MAX_ATTACHMENTS} 个附件`,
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
      acceptAnyPath ? paths.length > 0 : paths.some((p) => p.trim().length > 0);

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
    <div className="flex items-center gap-2 flex-wrap px-2.5 py-2 border-b border-line-subtle bg-card/90">
      {items.map((item) => {
        const isImg = isImageAttachment(item.meta) && Boolean(item.previewUrl);
        return (
          <div
            key={item.meta.id}
            className="relative group flex items-center gap-2 pl-1.5 pr-6 py-1 rounded-lg bg-tint border border-line max-w-[210px]"
          >
            {isImg ? (
              <img
                src={item.previewUrl!}
                alt={item.meta.fileName}
                className="w-8 h-8 rounded object-cover shrink-0 bg-black/40"
              />
            ) : (
              <div className="w-8 h-8 rounded bg-indigo-500/15 border border-indigo-400/20 flex flex-col items-center justify-center shrink-0">
                {renderFileBadgeIcon(item.meta)}
              </div>
            )}
            <div className="min-w-0">
              <p className="text-[11px] text-slate-200 truncate">
                {item.meta.fileName}
              </p>
              <p className="text-[10px] text-slate-500 font-mono tabular-nums">
                {isImg
                  ? formatBytes(item.meta.byteSize)
                  : `${getFileExtBadge(item.meta.fileName)} · ${formatBytes(item.meta.byteSize)}`}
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
        );
      })}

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
          className="inline-flex items-center gap-1 px-2 py-1.5 rounded-lg text-[11px] text-slate-400 hover:text-slate-100 hover:bg-tint border border-dashed border-line-strong cursor-pointer"
        >
          <Paperclip className="w-3.5 h-3.5" />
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
      if (!isImageAttachment(att)) continue;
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
      if (e.key === "Escape") {
        e.preventDefault();
        setLightbox(null);
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [lightbox]);

  if (!attachments || attachments.length === 0) return null;

  return (
    <>
      <div className="mt-2 flex flex-wrap gap-2">
        {attachments.map((att) => {
          if (isImageAttachment(att)) {
            const src = urls[att.id];
            return (
              <button
                key={att.id}
                type="button"
                onClick={() => src && setLightbox({ src, name: att.fileName })}
                className="rounded-lg overflow-hidden border border-line-strong hover:border-indigo-400/50 bg-black/30 w-[84px] h-[64px] flex items-center justify-center cursor-pointer transition-colors"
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
          }

          const canPreview = isTextPreviewableAttachment(att);
          return (
            <button
              key={att.id}
              type="button"
              onClick={() => {
                if (canPreview && att.storagePath) {
                  appStore.setPreviewFile({ path: att.storagePath });
                }
              }}
              className={`inline-flex items-center gap-2 px-2.5 py-1.5 rounded-lg border border-line-strong bg-tint max-w-[230px] text-left transition-colors ${
                canPreview
                  ? "hover:border-indigo-400/50 hover:bg-tint-strong cursor-pointer"
                  : "cursor-default"
              }`}
              title={`${att.fileName} (${formatBytes(att.byteSize)})`}
            >
              {renderFileBadgeIcon(att)}
              <div className="min-w-0">
                <p className="text-[11.5px] text-slate-200 truncate">
                  {att.fileName}
                </p>
                <p className="text-[10px] text-slate-400 font-mono tabular-nums">
                  {getFileExtBadge(att.fileName)} · {formatBytes(att.byteSize)}
                </p>
              </div>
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
              className="max-w-[90vw] max-h-[84vh] rounded-xl border border-line-strong shadow-2xl object-contain cursor-default"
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
