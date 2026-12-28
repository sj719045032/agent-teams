import { api } from "./api";
import { BoundedDataUrlLruCache } from "./dataUrlCache";

export type MarkdownImageSourceKind = "local" | "remote" | "inline" | "invalid";

const SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;
const WINDOWS_DRIVE_RE = /^[a-zA-Z]:[\\/]/;
const SAFE_INLINE_DATA_IMAGE_RE =
  /^data:image\/(?:png|jpe?g|gif|webp|bmp|avif);base64,[a-zA-Z0-9+/=\s]+$/i;

export const localImageDataUrlCache = new BoundedDataUrlLruCache(
  48,
  32 * 1024 * 1024
);

const inFlightLoads = new Map<string, Promise<string>>();

/** Returns true if `src` is a safe inline raster `data:image/...;base64,...` URL. */
export function isSafeInlineRasterDataUrl(src: string): boolean {
  return SAFE_INLINE_DATA_IMAGE_RE.test(src.trim());
}

/**
 * Returns true if `src` is a relative filesystem path (i.e. not `file://`,
 * not POSIX `/...`, not `~/...`, and not a Windows drive path like `C:\...`).
 */
export function isRelativeLocalImagePath(src: string): boolean {
  const trimmed = src.trim();
  if (!trimmed) return false;
  if (/^file:\/\//i.test(trimmed)) return false;
  if (trimmed.startsWith("/") || trimmed.startsWith("~/")) return false;
  if (WINDOWS_DRIVE_RE.test(trimmed)) return false;
  return !SCHEME_RE.test(trimmed);
}

/**
 * Classifies a Markdown `<img src>` target so local filesystem paths
 * (absolute, `file://`, `~/`, or relative) are routed through the authorized
 * backend image loader instead of hitting WebView same-origin/CSP limits.
 */
export function classifyMarkdownImageSrc(
  src: string | undefined,
  baseDir?: string
): MarkdownImageSourceKind {
  const trimmed = src?.trim() ?? "";
  if (!trimmed || trimmed.startsWith("#")) {
    return "invalid";
  }
  if (
    isSafeInlineRasterDataUrl(trimmed) ||
    /^blob:/i.test(trimmed)
  ) {
    return "inline";
  }
  if (/^https?:\/\//i.test(trimmed) || trimmed.startsWith("//")) {
    return "remote";
  }
  if (/^file:\/\//i.test(trimmed)) {
    return "local";
  }
  if (
    trimmed.startsWith("/") ||
    trimmed.startsWith("~/") ||
    WINDOWS_DRIVE_RE.test(trimmed)
  ) {
    return "local";
  }
  if (SCHEME_RE.test(trimmed)) {
    return "invalid";
  }

  // Relative path (e.g. `./diagram.png`, `assets/board.svg`, `../fig.png`)
  const withoutAnchor = trimmed.split("#")[0]?.split("?")[0]?.trim() ?? "";
  if (!withoutAnchor) {
    return "invalid";
  }
  if (baseDir && baseDir.trim().length > 0) {
    return "local";
  }
  return "local";
}

export function buildLocalImageCacheKey(src: string, baseDir?: string): string {
  const normalizedBase = baseDir?.trim() ?? "";
  return `${normalizedBase}\0${src.trim()}`;
}

export function extractImageDisplayName(src: string, alt?: string): string {
  const cleanAlt = alt?.trim();
  if (cleanAlt) return cleanAlt;
  const withoutAnchor = src.trim().split("#")[0]?.split("?")[0] ?? src.trim();
  let decoded = withoutAnchor;
  try {
    decoded = decodeURIComponent(withoutAnchor);
  } catch {
    // keep raw path if percent encoding is malformed
  }
  const parts = decoded.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || decoded || "image";
}

/**
 * Loads a local image as a `data:<mime>;base64,...` URL through the authorized
 * backend command, with bounded LRU caching and concurrent request deduplication.
 */
export async function loadLocalImageDataUrl(
  src: string,
  baseDir?: string
): Promise<string> {
  const trimmed = src.trim();
  const key = buildLocalImageCacheKey(trimmed, baseDir);
  const cached = localImageDataUrlCache.get(key);
  if (cached) return cached;

  const existing = inFlightLoads.get(key);
  if (existing) return existing;

  const normalizedBase = baseDir?.trim() || null;
  const promise = api
    .readLocalImageDataUrl(trimmed, normalizedBase)
    .then((dataUrl) => {
      localImageDataUrlCache.set(key, dataUrl);
      return dataUrl;
    })
    .finally(() => {
      inFlightLoads.delete(key);
    });

  inFlightLoads.set(key, promise);
  return promise;
}

export function clearLocalImageCache(): void {
  localImageDataUrlCache.clear();
  inFlightLoads.clear();
}
