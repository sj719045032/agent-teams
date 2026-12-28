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
import { appStoreActions } from "../store/appStore";
import { ErrorBoundary } from "./ErrorBoundary";
import { CopyButton } from "./CopyButton";
import { MarkdownImage } from "./MarkdownImage";

const LazyMermaid = lazy(() => import("./LazyMermaid"));

interface MarkdownBlockProps {
  content: string;
  className?: string;
  isStreaming?: boolean;
  /** Visual density: `"quote"` renders compact inline-friendly Markdown for quote previews & bubble headers. */
  density?: "default" | "quote";
  /** Optional base directory used to resolve relative local file links inside Markdown. */
  baseDir?: string;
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
}> = React.memo(({ lang, code, isStreaming }) => {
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
    <div className="my-2.5 rounded-xl overflow-hidden border border-line bg-field">
      <div className="flex items-center justify-between px-3 py-1.5 bg-tint-subtle border-b border-line-subtle text-[11px] text-slate-400">
        <span className="font-mono uppercase tracking-wider text-[10px] text-slate-400">
          {lang || "text"}
        </span>
        {!isStreaming && <CopyButton text={code} label="复制代码" />}
      </div>
      <pre className="p-3 overflow-x-auto text-[12px] leading-[1.6] font-mono text-slate-200 m-0">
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

const REMARK_PLUGINS = [remarkGfm, remarkCjkFriendly];

function buildMarkdownComponents(
  isStreaming: boolean,
  baseDir?: string
): Components {
  return {
    h1: ({ children }) => (
      <h1 className="text-[17px] font-semibold text-slate-100 mt-4 mb-2 pb-1.5 border-b border-line">
        {children}
      </h1>
    ),
    h2: ({ children }) => (
      <h2 className="text-[15.5px] font-semibold text-slate-100 mt-4 mb-2">
        {children}
      </h2>
    ),
    h3: ({ children }) => (
      <h3 className="text-[14px] font-semibold text-indigo-100 mt-3 mb-1.5">
        {children}
      </h3>
    ),
    h4: ({ children }) => (
      <h4 className="text-[13.5px] font-semibold text-slate-100 mt-2.5 mb-1">
        {children}
      </h4>
    ),
    p: ({ children }) => (
      <p className="my-2 first:mt-0 last:mb-0 text-slate-200">{children}</p>
    ),
    ul: ({ children }) => (
      <ul className="my-2 pl-5 space-y-1 list-disc marker:text-indigo-400/80">
        {children}
      </ul>
    ),
    ol: ({ children }) => (
      <ol className="my-2 pl-5 space-y-1 list-decimal marker:text-indigo-400/80">
        {children}
      </ol>
    ),
    li: ({ children }) => (
      <li className="text-slate-200 leading-[1.65]">{children}</li>
    ),
    strong: ({ children }) => (
      <strong className="font-semibold text-slate-100">{children}</strong>
    ),
    blockquote: ({ children }) => (
      <blockquote className="my-2.5 pl-3.5 py-1 border-l-2 border-indigo-400/60 bg-indigo-500/[0.05] rounded-r-lg text-slate-300">
        {children}
      </blockquote>
    ),
    hr: () => <hr className="my-4 border-line" />,
    img: ({ src, alt, title }) => (
      <MarkdownImage src={src} alt={alt} title={title} baseDir={baseDir} />
    ),
    a: ({ href, children }) => {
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
            className="text-indigo-300 hover:text-indigo-200 underline decoration-indigo-400/50 underline-offset-2 cursor-pointer"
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
          className="text-sky-400 hover:text-sky-300 underline underline-offset-2 cursor-pointer"
        >
          {children}
        </a>
      );
    },
    table: ({ children }) => (
      <div className="my-3 overflow-x-auto rounded-xl border border-line">
        <table className="w-full text-left border-collapse text-[12.5px]">
          {children}
        </table>
      </div>
    ),
    thead: ({ children }) => (
      <thead className="bg-tint text-slate-200 border-b border-line">
        {children}
      </thead>
    ),
    th: ({ children }) => (
      <th className="px-3 py-2 font-semibold text-slate-100 whitespace-nowrap">
        {children}
      </th>
    ),
    td: ({ children }) => (
      <td className="px-3 py-2 border-t border-line-subtle text-slate-300 align-top">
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
          <FastCodeBlock lang={lang} code={raw} isStreaming={isStreaming} />
        );
      }

      return (
        <code
          className="rounded-md bg-tint-strong px-1.5 py-0.5 text-[12px] font-mono text-indigo-200 border border-line-subtle"
          {...props}
        >
          {children}
        </code>
      );
    },
  };
}

const MD_COMPONENTS_STATIC = buildMarkdownComponents(false);
const MD_COMPONENTS_STREAMING = buildMarkdownComponents(true);

function buildQuoteMarkdownComponents(baseDir?: string): Components {
  return {
    h1: ({ children }) => <span className="font-semibold text-inherit">{children} </span>,
    h2: ({ children }) => <span className="font-semibold text-inherit">{children} </span>,
    h3: ({ children }) => <span className="font-semibold text-inherit">{children} </span>,
    h4: ({ children }) => <span className="font-semibold text-inherit">{children} </span>,
    p: ({ children }) => (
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
      <code
        className="rounded px-1 py-0.5 text-[0.92em] font-mono bg-tint-strong border border-line-subtle text-inherit"
        {...props}
      >
        {children}
      </code>
    ),
  };
}

const MD_COMPONENTS_QUOTE = buildQuoteMarkdownComponents();

export const MarkdownBlock: React.FC<MarkdownBlockProps> = React.memo(
  ({
    content,
    className = "",
    isStreaming = false,
    density = "default",
    baseDir,
  }) => {
    const components = useMemo(() => {
      if (density === "quote") {
        return baseDir
          ? buildQuoteMarkdownComponents(baseDir)
          : MD_COMPONENTS_QUOTE;
      }
      if (!baseDir) {
        return isStreaming ? MD_COMPONENTS_STREAMING : MD_COMPONENTS_STATIC;
      }
      return buildMarkdownComponents(isStreaming, baseDir);
    }, [density, isStreaming, baseDir]);

    const rootClass =
      density === "quote"
        ? `break-words ${className}`
        : `text-[13.5px] leading-[1.7] text-slate-200 break-words ${className}`;

    return (
      <div className={rootClass}>
        <ReactMarkdown
          remarkPlugins={REMARK_PLUGINS}
          urlTransform={safeMarkdownUrlTransform}
          components={components}
        >
          {content}
        </ReactMarkdown>
      </div>
    );
  }
);
