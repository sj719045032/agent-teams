import React from "react";
import { defaultUrlTransform } from "react-markdown";
import { isSafeInlineRasterDataUrl } from "../../lib/markdownImage";
import type {
  ComposerMention,
  MentionLookupContext,
} from "../composer/mentionHelpers";

export type MarkdownDensity = "default" | "compact" | "quote";
export type MarkdownTone = "default" | "inherit" | "user-bubble";

export interface MarkdownInlineMentionConfig {
  context: MentionLookupContext;
  relatedTaskIds?: string[];
  headerMentions?: ComposerMention[];
  renderMention: (mention: ComposerMention, key: string) => React.ReactNode;
}

const LOCAL_FILE_EXT_RE =
  /\.(?:md|markdown|mdx|txt|rs|ts|tsx|mts|cts|js|jsx|mjs|cjs|json|jsonl|jsonc|toml|yaml|yml|py|go|sh|zsh|bash|sql|css|scss|less|html|htm|xml|svg|diff|patch|c|h|cc|cpp|hpp|java|kt|swift|rb|php|vue|svelte|graphql|proto|ini|cfg|conf|log|csv)$/i;

const SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;
const WINDOWS_DRIVE_RE = /^[a-zA-Z]:[\\/]/;

/**
 * Preserves `file://` URLs, Windows drive paths, and safe inline raster `data:image/...;base64`
 * URLs (for `<img src>` only) while delegating all other schemes to `react-markdown`'s built-in
 * sanitizer (which strips `javascript:`, `data:text/html`, `data:image/svg+xml`, etc.).
 */
export function safeMarkdownUrlTransform(url: string, key?: string): string {
  const trimmed = url.trim();
  if (/^file:\/\//i.test(trimmed) || WINDOWS_DRIVE_RE.test(trimmed)) {
    return trimmed;
  }
  if (key === "src" && isSafeInlineRasterDataUrl(trimmed)) {
    return trimmed;
  }
  return defaultUrlTransform(url);
}

/**
 * Classifies whether a Markdown link href targets a local file that should open
 * in the in-app FilePreviewDrawer.
 */
export function isLocalFileHref(href: string, baseDir?: string): boolean {
  const trimmed = href.trim();
  if (!trimmed || trimmed.startsWith("#") || trimmed.startsWith("//")) {
    return false;
  }
  if (/^file:\/\//i.test(trimmed)) {
    return true;
  }
  if (SCHEME_RE.test(trimmed)) {
    return false;
  }
  if (trimmed.startsWith("/") || trimmed.startsWith("~/")) {
    return true;
  }

  const withoutAnchor = trimmed.split("#")[0]?.split("?")[0]?.trim() ?? "";
  if (!withoutAnchor) {
    return false;
  }
  if (baseDir && baseDir.trim().length > 0) {
    return true;
  }
  return LOCAL_FILE_EXT_RE.test(withoutAnchor);
}

export function extractMarkdownNodeText(node: React.ReactNode): string {
  if (typeof node === "string") return node;
  if (typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(extractMarkdownNodeText).join("");
  if (React.isValidElement<{ children?: React.ReactNode }>(node)) {
    return extractMarkdownNodeText(node.props.children);
  }
  return "";
}
