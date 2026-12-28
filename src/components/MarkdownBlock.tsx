import React, { Suspense, lazy, useMemo } from "react";
import ReactMarkdown, {
  defaultUrlTransform,
  type Components,
} from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkCjkFriendly from "remark-cjk-friendly";
import { api } from "../lib/api";
import { hljs } from "../lib/hljs";
import { isSafeInlineRasterDataUrl } from "../lib/markdownImage";
import {
  STREAMING_BLOCK_SPLIT_MIN_CHARS,
  createInlineMentionsRemarkPlugin,
  isTrivialPlainText,
  remarkSoftBreaks,
  splitStreamingMarkdownBlocks,
} from "../lib/markdownBlocks";
import { appStoreActions } from "../store/appStore";
import { ErrorBoundary } from "./ErrorBoundary";
import { CopyButton } from "./CopyButton";
import { MarkdownImage } from "./MarkdownImage";
import type {
  ComposerMention,
  MentionLookupContext,
} from "./composer/mentionHelpers";

const LazyMermaid = lazy(() => import("./LazyMermaid"));

export type MarkdownDensity = "default" | "compact" | "quote";
export type MarkdownTone = "default" | "inherit" | "user-bubble";

export interface MarkdownInlineMentionConfig {
  context: MentionLookupContext;
  relatedTaskIds?: string[];
  headerMentions?: ComposerMention[];
  renderMention: (mention: ComposerMention, key: string) => React.ReactNode;
}

interface MarkdownBlockProps {
  content: string;
  className?: string;
  isStreaming?: boolean;
  /** Visual density: `"default"` for full prose, `"compact"` for popovers/banners/prompts, `"quote"` for inline previews. */
  density?: MarkdownDensity;
  /** Color tone: `"default"` for standard cards, `"inherit"` to follow container foreground, `"user-bubble"` for Master user bubbles. */
  tone?: MarkdownTone;
  /** Optional base directory used to resolve relative local file links inside Markdown. */
  baseDir?: string;
  /** Preserve single newlines as `<br />` (useful for user-typed chat messages & task prompts). */
  preserveLineBreaks?: boolean;
  /** Render links as non-interactive spans (required when nested inside `<button>`). */
  disableLinks?: boolean;
  /** Render root and paragraph wrappers as `<span>` (useful inside buttons or inline headers). */
  inline?: boolean;
  /** Optional inline `@mention` chip resolver operating on mdast text nodes (skips code & links). */
  inlineMentions?: MarkdownInlineMentionConfig;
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

function extractText(node: React.ReactNode): string {
  if (typeof node === "string") return node;
  if (typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(extractText).join("");
  if (React.isValidElement<{ children?: React.ReactNode }>(node)) {
    return extractText(node.props.children);
  }
  return "";
}

const FastCodeBlock: React.FC<{
  lang: string;
  code: string;
  isStreaming: boolean;
  compact?: boolean;
}> = React.memo(({ lang, code, isStreaming, compact = false }) => {
  const highlightedHtml = useMemo(() => {
    // Skip syntax highlighting during active streaming or on huge blocks for 60fps rendering
    if (isStreaming || code.length > 20000) return null;
    const normalized = lang.toLowerCase().trim();
    if (!normalized || !hljs.getLanguage(normalized)) return null;
    try {
      return hljs.highlight(code, { language: normalized, ignoreIllegals: true })
        .value;
    } catch {
      return null;
    }
  }, [lang, code, isStreaming]);

  return (
    <div
      className={`${
        compact ? "my-1.5 rounded-lg" : "my-2.5 rounded-xl"
      } overflow-hidden border border-line bg-field text-slate-200`}
    >
      <div
        className={`flex items-center justify-between ${
          compact ? "px-2.5 py-1" : "px-3 py-1.5"
        } bg-tint-subtle border-b border-line-subtle text-[11px] text-slate-400`}
      >
        <span className="font-mono uppercase tracking-wider text-[10px] text-slate-400">
          {lang || "text"}
        </span>
        {!isStreaming && <CopyButton text={code} label="复制代码" />}
      </div>
      <pre
        className={`${
          compact ? "p-2.5 text-[11.5px] leading-[1.55]" : "p-3 text-[12px] leading-[1.6]"
        } overflow-x-auto font-mono text-slate-200 m-0`}
      >
        {highlightedHtml ? (
          <code
            className="hljs"
            dangerouslySetInnerHTML={{ __html: highlightedHtml }}
          />
        ) : (
          <code>{code}</code>
        )}
      </pre>
    </div>
  );
});

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const REMARK_PLUGINS_DEFAULT: any[] = [remarkGfm, remarkCjkFriendly];
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const REMARK_PLUGINS_BREAKS: any[] = [remarkGfm, remarkCjkFriendly, remarkSoftBreaks];

interface BuildComponentOptions {
  density: MarkdownDensity;
  tone: MarkdownTone;
  isStreaming: boolean;
  baseDir?: string;
  disableLinks: boolean;
  inline: boolean;
}

function buildStandardMarkdownComponents({
  density,
  tone,
  isStreaming,
  baseDir,
  disableLinks,
}: BuildComponentOptions): Components {
  const compact = density === "compact";
  const isUserBubble = tone === "user-bubble";
  const isInherit = tone === "inherit" || isUserBubble;

  const headingPrimary = isInherit ? "text-inherit" : "text-slate-100";
  const headingH3 = isInherit ? "text-inherit" : "text-indigo-100";
  const bodyColor = isInherit ? "text-inherit" : "text-slate-200";
  const strongColor = isInherit ? "text-inherit" : "text-slate-100";
  const listMarker = isUserBubble
    ? "marker:text-current/70"
    : isInherit
    ? "marker:text-current/65"
    : "marker:text-indigo-400/80";
  const dividerBorder = isUserBubble ? "border-current/25" : "border-line";

  const blockquoteClass = isUserBubble
    ? `${compact ? "my-1.5 pl-3 py-0.5" : "my-2.5 pl-3.5 py-1"} border-l-2 rounded-r-lg user-bubble-blockquote text-inherit opacity-95`
    : isInherit
    ? `${compact ? "my-1.5 pl-3 py-0.5" : "my-2.5 pl-3.5 py-1"} border-l-2 border-current/35 bg-tint-subtle rounded-r-lg text-inherit opacity-90`
    : `${compact ? "my-1.5 pl-3 py-0.5" : "my-2.5 pl-3.5 py-1"} border-l-2 border-indigo-400/60 bg-indigo-500/[0.05] rounded-r-lg text-slate-300`;

  const inlineCodeClass = isUserBubble
    ? `rounded-md px-1.5 py-0.5 ${compact ? "text-[11px]" : "text-[12px]"} font-mono border user-bubble-code`
    : isInherit
    ? `rounded-md bg-tint-strong px-1.5 py-0.5 ${compact ? "text-[11px]" : "text-[12px]"} font-mono text-inherit border border-line-subtle`
    : `rounded-md bg-tint-strong px-1.5 py-0.5 ${compact ? "text-[11px]" : "text-[12px]"} font-mono text-indigo-200 border border-line-subtle`;

  const localLinkClass = isInherit
    ? "underline decoration-current/55 underline-offset-2 hover:opacity-85 cursor-pointer"
    : "text-indigo-300 hover:text-indigo-200 underline decoration-indigo-400/50 underline-offset-2 cursor-pointer";
  const externalLinkClass = isInherit
    ? "underline decoration-current/55 underline-offset-2 hover:opacity-85 cursor-pointer"
    : "text-sky-400 hover:text-sky-300 underline underline-offset-2 cursor-pointer";

  return {
    h1: ({ children }) => (
      <h1
        className={`${
          compact
            ? "text-[14px] mt-2.5 mb-1 pb-1"
            : "text-[17px] mt-4 mb-2 pb-1.5"
        } first:mt-0 font-semibold ${headingPrimary} border-b ${dividerBorder}`}
      >
        {children}
      </h1>
    ),
    h2: ({ children }) => (
      <h2
        className={`${
          compact ? "text-[13px] mt-2.5 mb-1" : "text-[15.5px] mt-4 mb-2"
        } first:mt-0 font-semibold ${headingPrimary}`}
      >
        {children}
      </h2>
    ),
    h3: ({ children }) => (
      <h3
        className={`${
          compact ? "text-[12.5px] mt-2 mb-1" : "text-[14px] mt-3 mb-1.5"
        } first:mt-0 font-semibold ${headingH3}`}
      >
        {children}
      </h3>
    ),
    h4: ({ children }) => (
      <h4
        className={`${
          compact ? "text-[12px] mt-1.5 mb-0.5" : "text-[13.5px] mt-2.5 mb-1"
        } first:mt-0 font-semibold ${headingPrimary}`}
      >
        {children}
      </h4>
    ),
    p: ({ children }) => (
      <p
        className={`${
          compact ? "my-1.5" : "my-2"
        } first:mt-0 last:mb-0 ${bodyColor}`}
      >
        {children}
      </p>
    ),
    ul: ({ children }) => (
      <ul
        className={`${
          compact ? "my-1.5 pl-4 space-y-0.5" : "my-2 pl-5 space-y-1"
        } list-disc ${listMarker}`}
      >
        {children}
      </ul>
    ),
    ol: ({ children }) => (
      <ol
        className={`${
          compact ? "my-1.5 pl-4 space-y-0.5" : "my-2 pl-5 space-y-1"
        } list-decimal ${listMarker}`}
      >
        {children}
      </ol>
    ),
    li: ({ children }) => (
      <li
        className={`${bodyColor} ${
          compact ? "leading-[1.55]" : "leading-[1.65]"
        }`}
      >
        {children}
      </li>
    ),
    strong: ({ children }) => (
      <strong className={`font-semibold ${strongColor}`}>{children}</strong>
    ),
    blockquote: ({ children }) => (
      <blockquote className={blockquoteClass}>{children}</blockquote>
    ),
    hr: () => (
      <hr className={`${compact ? "my-2.5" : "my-4"} ${dividerBorder}`} />
    ),
    img: ({ src, alt, title }) => (
      <MarkdownImage src={src} alt={alt} title={title} baseDir={baseDir} />
    ),
    a: ({ href, children }) => {
      if (disableLinks) {
        return (
          <span className="underline decoration-current/50 underline-offset-2">
            {children}
          </span>
        );
      }

      const trimmedHref = href?.trim() || "";
      const isHttp = /^https?:\/\//i.test(trimmedHref);
      const isLocalFile = !isHttp && isLocalFileHref(trimmedHref, baseDir);

      if (isLocalFile) {
        return (
          <a
            href={trimmedHref}
            title={trimmedHref}
            onClick={(e) => {
              e.preventDefault();
              appStoreActions.setPreviewFile({
                path: trimmedHref,
                baseDir,
              });
            }}
            className={localLinkClass}
          >
            {children}
          </a>
        );
      }

      const safeHref = isHttp ? trimmedHref : undefined;
      return (
        <a
          href={safeHref}
          onClick={(e) => {
            e.preventDefault();
            if (safeHref) {
              api.openExternalUrl(safeHref).catch(() => {});
            }
          }}
          rel="noreferrer"
          className={externalLinkClass}
        >
          {children}
        </a>
      );
    },
    table: ({ children }) => (
      <div
        className={`${
          compact ? "my-2 rounded-lg" : "my-3 rounded-xl"
        } overflow-x-auto border ${isUserBubble ? "border-current/20" : "border-line"}`}
      >
        <table
          className={`w-full text-left border-collapse ${
            compact ? "text-[11.5px]" : "text-[12.5px]"
          }`}
        >
          {children}
        </table>
      </div>
    ),
    thead: ({ children }) => (
      <thead
        className={
          isUserBubble
            ? "user-bubble-table-head text-inherit border-b border-current/20"
            : "bg-tint text-slate-200 border-b border-line"
        }
      >
        {children}
      </thead>
    ),
    th: ({ children }) => (
      <th
        className={`${
          compact ? "px-2.5 py-1.5" : "px-3 py-2"
        } font-semibold ${headingPrimary} whitespace-nowrap`}
      >
        {children}
      </th>
    ),
    td: ({ children }) => (
      <td
        className={`${compact ? "px-2.5 py-1.5" : "px-3 py-2"} border-t ${
          isUserBubble
            ? "border-current/15 text-inherit"
            : isInherit
            ? "border-line-subtle text-inherit"
            : "border-line-subtle text-slate-300"
        } align-top`}
      >
        {children}
      </td>
    ),
    pre: ({ children }) => <>{children}</>,
    code: ({ className: codeCls, children, ...props }) => {
      const match = /language-([\w-]+)/.exec(codeCls || "");
      const lang = match?.[1] || "";
      const raw = extractText(children).replace(/\n$/, "");
      const isBlock = Boolean(match) || raw.includes("\n");

      if (isBlock && lang.toLowerCase() === "mermaid") {
        if (isStreaming) {
          return (
            <pre className="my-2.5 rounded-xl border border-line bg-chrome p-3 text-[12px] font-mono text-slate-400 overflow-x-auto">
              {raw}
            </pre>
          );
        }
        return (
          <ErrorBoundary fallbackTitle="Mermaid 图表渲染失败">
            <Suspense
              fallback={
                <div className="my-3 rounded-xl border border-line bg-chrome p-3 text-[12px] text-slate-400">
                  正在渲染 Mermaid 图表...
                </div>
              }
            >
              <LazyMermaid chart={raw} />
            </Suspense>
          </ErrorBoundary>
        );
      }

      if (isBlock) {
        return (
          <FastCodeBlock
            lang={lang}
            code={raw}
            isStreaming={isStreaming}
            compact={compact}
          />
        );
      }

      return (
        <code className={inlineCodeClass} {...props}>
          {children}
        </code>
      );
    },
  };
}

function buildQuoteMarkdownComponents({
  baseDir,
  disableLinks,
  inline,
  tone,
}: Pick<
  BuildComponentOptions,
  "baseDir" | "disableLinks" | "inline" | "tone"
>): Components {
  const inlineCodeClass =
    tone === "user-bubble"
      ? "rounded px-1 py-0.5 text-[0.92em] font-mono border user-bubble-code"
      : "rounded px-1 py-0.5 text-[0.92em] font-mono bg-tint-strong border border-line-subtle text-inherit";

  return {
    h1: ({ children }) => <span className="font-semibold text-inherit">{children} </span>,
    h2: ({ children }) => <span className="font-semibold text-inherit">{children} </span>,
    h3: ({ children }) => <span className="font-semibold text-inherit">{children} </span>,
    h4: ({ children }) => <span className="font-semibold text-inherit">{children} </span>,
    p: ({ children }) =>
      inline ? (
        <span className="block my-0.5 first:mt-0 last:mb-0 text-inherit">
          {children}
        </span>
      ) : (
        <p className="my-0.5 first:mt-0 last:mb-0 text-inherit">{children}</p>
      ),
    ul: ({ children }) => (
      <ul className="my-0.5 pl-4 space-y-0.5 list-disc">{children}</ul>
    ),
    ol: ({ children }) => (
      <ol className="my-0.5 pl-4 space-y-0.5 list-decimal">{children}</ol>
    ),
    li: ({ children }) => <li className="text-inherit">{children}</li>,
    strong: ({ children }) => (
      <strong className="font-semibold text-inherit">{children}</strong>
    ),
    blockquote: ({ children }) => (
      <span className="italic opacity-90">{children}</span>
    ),
    hr: () => null,
    img: ({ alt }) => <span>{alt ? `[${alt}]` : "[image]"}</span>,
    a: ({ href, children }) => {
      if (disableLinks) {
        return (
          <span className="underline decoration-current/50 underline-offset-2">
            {children}
          </span>
        );
      }
      const trimmedHref = href?.trim() || "";
      const isHttp = /^https?:\/\//i.test(trimmedHref);
      const isLocalFile = !isHttp && isLocalFileHref(trimmedHref, baseDir);
      if (isLocalFile) {
        return (
          <a
            href={trimmedHref}
            title={trimmedHref}
            onClick={(e) => {
              e.preventDefault();
              e.stopPropagation();
              appStoreActions.setPreviewFile({ path: trimmedHref, baseDir });
            }}
            className="underline decoration-current/50 underline-offset-2 hover:opacity-85 cursor-pointer"
          >
            {children}
          </a>
        );
      }
      const safeHref = isHttp ? trimmedHref : undefined;
      return (
        <a
          href={safeHref}
          onClick={(e) => {
            e.preventDefault();
            e.stopPropagation();
            if (safeHref) {
              api.openExternalUrl(safeHref).catch(() => {});
            }
          }}
          rel="noreferrer"
          className="underline decoration-current/50 underline-offset-2 hover:opacity-85 cursor-pointer"
        >
          {children}
        </a>
      );
    },
    pre: ({ children }) => <>{children}</>,
    code: ({ children, ...props }) => (
      <code className={inlineCodeClass} {...props}>
        {children}
      </code>
    ),
  };
}

const STATIC_COMPONENTS_CACHE = new Map<string, Components>();

function getCachedComponents(opts: BuildComponentOptions): Components {
  if (opts.baseDir) {
    return opts.density === "quote"
      ? buildQuoteMarkdownComponents(opts)
      : buildStandardMarkdownComponents(opts);
  }
  const key = `${opts.density}:${opts.tone}:${opts.isStreaming ? 1 : 0}:${
    opts.disableLinks ? 1 : 0
  }:${opts.inline ? 1 : 0}`;
  let cached = STATIC_COMPONENTS_CACHE.get(key);
  if (!cached) {
    cached =
      opts.density === "quote"
        ? buildQuoteMarkdownComponents(opts)
        : buildStandardMarkdownComponents(opts);
    STATIC_COMPONENTS_CACHE.set(key, cached);
  }
  return cached;
}

const MarkdownSegment: React.FC<{
  content: string;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  remarkPlugins: any[];
  components: Components;
}> = React.memo(({ content, remarkPlugins, components }) => (
  <div>
    <ReactMarkdown
      remarkPlugins={remarkPlugins}
      urlTransform={safeMarkdownUrlTransform}
      components={components}
    >
      {content}
    </ReactMarkdown>
  </div>
));

export const MarkdownBlock: React.FC<MarkdownBlockProps> = React.memo(
  ({
    content,
    className = "",
    isStreaming = false,
    density = "default",
    tone = "default",
    baseDir,
    preserveLineBreaks = false,
    disableLinks = false,
    inline = false,
    inlineMentions,
  }) => {
    const mentionHandle = useMemo(() => {
      if (!inlineMentions) return null;
      return createInlineMentionsRemarkPlugin({
        context: inlineMentions.context,
        relatedTaskIds: inlineMentions.relatedTaskIds,
        headerMentions: inlineMentions.headerMentions,
      });
    }, [
      inlineMentions?.context,
      inlineMentions?.relatedTaskIds,
      inlineMentions?.headerMentions,
    ]);

    const remarkPlugins = useMemo(() => {
      const base = preserveLineBreaks
        ? REMARK_PLUGINS_BREAKS
        : REMARK_PLUGINS_DEFAULT;
      if (!mentionHandle) return base;
      return [...base, mentionHandle.plugin];
    }, [preserveLineBreaks, mentionHandle]);

    const baseComponents = useMemo(
      () =>
        getCachedComponents({
          density,
          tone,
          isStreaming,
          baseDir,
          disableLinks,
          inline,
        }),
      [density, tone, isStreaming, baseDir, disableLinks, inline]
    );

    const components = useMemo<Components>(() => {
      if (!mentionHandle || !inlineMentions) return baseComponents;
      const renderMention = inlineMentions.renderMention;
      return {
        ...baseComponents,
        span: (props) => {
          const rawIdx = (props as Record<string, unknown>)[
            "data-baton-mention-idx"
          ];
          if (typeof rawIdx === "string") {
            const idx = Number(rawIdx);
            const mention = Number.isFinite(idx)
              ? mentionHandle.getMention(idx)
              : undefined;
            if (mention) {
              return (
                <span className="inline-flex align-middle mx-0.5">
                  {renderMention(mention, `${mention.kind}:${mention.id}-${idx}`)}
                </span>
              );
            }
          }
          const { children, ...rest } = props;
          return <span {...rest}>{children}</span>;
        },
      };
    }, [baseComponents, mentionHandle, inlineMentions?.renderMention]);

    const rootClass = useMemo(() => {
      if (density === "quote") {
        return `break-words ${className}`.trim();
      }
      const sizeLeading =
        density === "compact"
          ? "text-[12px] leading-[1.6]"
          : "text-[13.5px] leading-[1.7]";
      const fg = tone === "default" ? "text-slate-200" : "text-inherit";
      return `${sizeLeading} ${fg} break-words ${className}`.trim();
    }, [density, tone, className]);

    // Zero-overhead fast path for single-line plain text with no Markdown syntax or mentions
    const usePlainFastPath =
      !inlineMentions && isTrivialPlainText(content);

    const streamingBlocks = useMemo(() => {
      if (
        usePlainFastPath ||
        !isStreaming ||
        density === "quote" ||
        inlineMentions ||
        content.length < STREAMING_BLOCK_SPLIT_MIN_CHARS
      ) {
        return null;
      }
      const blocks = splitStreamingMarkdownBlocks(content);
      return blocks.length > 1 ? blocks : null;
    }, [usePlainFastPath, isStreaming, density, inlineMentions, content]);

    if (usePlainFastPath) {
      if (inline) {
        return <span className={rootClass}>{content}</span>;
      }
      return <div className={rootClass}>{content}</div>;
    }

    if (streamingBlocks) {
      const segmentGap = density === "compact" ? "space-y-1.5" : "space-y-2";
      return (
        <div className={`${rootClass} ${segmentGap}`.trim()}>
          {streamingBlocks.map((block, idx) => (
            <MarkdownSegment
              key={idx}
              content={block}
              remarkPlugins={remarkPlugins}
              components={components}
            />
          ))}
        </div>
      );
    }

    if (inline) {
      return (
        <span className={rootClass}>
          <ReactMarkdown
            remarkPlugins={remarkPlugins}
            urlTransform={safeMarkdownUrlTransform}
            components={components}
          >
            {content}
          </ReactMarkdown>
        </span>
      );
    }

    return (
      <div className={rootClass}>
        <ReactMarkdown
          remarkPlugins={remarkPlugins}
          urlTransform={safeMarkdownUrlTransform}
          components={components}
        >
          {content}
        </ReactMarkdown>
      </div>
    );
  }
);
