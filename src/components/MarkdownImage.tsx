import React, { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { ImageOff, Loader2 } from "lucide-react";
import { useI18n } from "../i18n";
import {
  buildLocalImageCacheKey,
  classifyMarkdownImageSrc,
  extractImageDisplayName,
  isRelativeLocalImagePath,
  loadLocalImageDataUrl,
  localImageDataUrlCache,
} from "../lib/markdownImage";

interface MarkdownImageProps {
  src?: string;
  alt?: string;
  title?: string;
  baseDir?: string;
}

/**
 * Renders Markdown `<img>` elements with authorized local-image loading
 * (absolute, `file://`, `~/`, and relative paths resolved against `baseDir`),
 * bounded LRU caching, graceful fallback UI, and click-to-zoom lightbox.
 *
 * Uses strictly phrasing elements (`<span>`, `<img>`) inline so it remains
 * valid inside `<p>` tags produced by CommonMark without DOM nesting warnings.
 */
export const MarkdownImage: React.FC<MarkdownImageProps> = React.memo(
  ({ src, alt, title, baseDir }) => {
    const { t } = useI18n();
    const trimmedSrc = src?.trim() ?? "";
    const kind = classifyMarkdownImageSrc(trimmedSrc, baseDir);
    const cacheKey =
      kind === "local" ? buildLocalImageCacheKey(trimmedSrc, baseDir) : "";
    const missingBaseDir =
      kind === "local" &&
      isRelativeLocalImagePath(trimmedSrc) &&
      !baseDir?.trim();

    const cachedUrl =
      kind === "local" && !missingBaseDir
        ? localImageDataUrlCache.get(cacheKey)
        : undefined;

    const [loaded, setLoaded] = useState<{ key: string; url: string } | null>(
      null
    );
    const [failed, setFailed] = useState<{
      key: string;
      message: string;
    } | null>(null);
    const [remoteFailedSrc, setRemoteFailedSrc] = useState<string | null>(null);
    const [lightboxOpen, setLightboxOpen] = useState(false);

    useEffect(() => {
      if (kind !== "local" || missingBaseDir || cachedUrl) {
        return;
      }
      let cancelled = false;
      loadLocalImageDataUrl(trimmedSrc, baseDir)
        .then((url) => {
          if (!cancelled) {
            setLoaded({ key: cacheKey, url });
            setFailed((prev) => (prev?.key === cacheKey ? null : prev));
          }
        })
        .catch((err) => {
          if (!cancelled) {
            setFailed({ key: cacheKey, message: String(err) });
          }
        });
      return () => {
        cancelled = true;
      };
    }, [kind, missingBaseDir, cachedUrl, cacheKey, trimmedSrc, baseDir]);

    useEffect(() => {
      if (!lightboxOpen) return;
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          setLightboxOpen(false);
        }
      };
      // Capture phase so Esc closes the lightbox without closing an underlying SlideDrawer
      window.addEventListener("keydown", onKey, true);
      return () => window.removeEventListener("keydown", onKey, true);
    }, [lightboxOpen]);

    const displayName = extractImageDisplayName(trimmedSrc, alt);

    const renderFallback = (reason?: string) => (
      <span
        role="img"
        aria-label={displayName}
        className="my-2.5 flex items-start gap-2.5 rounded-xl border border-white/[0.09] bg-white/[0.03] px-3.5 py-2.5 text-[12px] text-slate-400"
      >
        <ImageOff className="w-4 h-4 text-slate-500 shrink-0 mt-0.5" />
        <span className="min-w-0 flex-1 space-y-0.5">
          <span className="block font-medium text-slate-300 break-words">
            {alt?.trim() || t("filePreview.imageLoadFailed")}
          </span>
          {trimmedSrc && (
            <span className="block font-mono text-[11px] text-slate-500 break-all">
              {trimmedSrc}
            </span>
          )}
          {reason && (
            <span className="block text-[11px] text-rose-300/80 break-words">
              {reason}
            </span>
          )}
        </span>
      </span>
    );

    if (kind === "invalid") {
      if (!alt?.trim() && !trimmedSrc) return null;
      return renderFallback();
    }

    let resolvedSrc: string | null = null;
    if (kind === "inline" || kind === "remote") {
      if (remoteFailedSrc === trimmedSrc) {
        return renderFallback(t("filePreview.imageLoadFailed"));
      }
      resolvedSrc = trimmedSrc;
    } else if (kind === "local") {
      if (missingBaseDir) {
        return renderFallback(t("filePreview.imageMissingBaseDir"));
      }
      if (failed?.key === cacheKey) {
        return renderFallback(failed.message);
      }
      resolvedSrc =
        cachedUrl ?? (loaded?.key === cacheKey ? loaded.url : null);
      if (!resolvedSrc) {
        return (
          <span
            role="status"
            aria-label={t("filePreview.imageLoading")}
            className="my-2.5 inline-flex items-center gap-2 rounded-xl border border-white/[0.08] bg-white/[0.03] px-3.5 py-2.5 text-[12px] text-slate-400"
          >
            <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-400 shrink-0" />
            <span className="truncate max-w-[360px]">
              {alt?.trim() || t("filePreview.imageLoading")}
            </span>
          </span>
        );
      }
    }

    if (!resolvedSrc) return null;

    return (
      <>
        <span className="my-2.5 block">
          <img
            src={resolvedSrc}
            alt={alt || ""}
            title={title || alt || undefined}
            loading="lazy"
            onClick={() => setLightboxOpen(true)}
            onError={() => {
              if (kind === "local") {
                setFailed({
                  key: cacheKey,
                  message: t("filePreview.imageLoadFailed"),
                });
              } else {
                setRemoteFailedSrc(trimmedSrc);
              }
            }}
            className="block max-w-full max-h-[640px] w-auto rounded-xl border border-white/[0.1] bg-black/25 object-contain cursor-zoom-in transition-colors hover:border-indigo-400/45"
          />
        </span>

        {lightboxOpen &&
          typeof document !== "undefined" &&
          createPortal(
            <div
              onClick={() => setLightboxOpen(false)}
              className="fixed inset-0 z-[10000] bg-black/85 flex flex-col items-center justify-center p-6 cursor-zoom-out"
            >
              <img
                src={resolvedSrc}
                alt={alt || ""}
                onClick={(e) => e.stopPropagation()}
                className="max-w-[92vw] max-h-[85vh] rounded-xl border border-white/[0.12] shadow-2xl object-contain cursor-default"
              />
              <span className="mt-3 text-[12px] text-slate-400">
                {t("filePreview.imageLightboxHint", { name: displayName })}
              </span>
            </div>,
            document.body
          )}
      </>
    );
  }
);
