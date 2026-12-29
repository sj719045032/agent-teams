import React, { Suspense, lazy } from "react";
import type { Components } from "react-markdown";
import { api } from "../../lib/api";
import { appStoreActions } from "../../store/appStore";
import { ErrorBoundary } from "../ErrorBoundary";
import { MarkdownImage } from "../MarkdownImage";
import { FastCodeBlock } from "./FastCodeBlock";
import {
  extractMarkdownNodeText,
  isLocalFileHref,
  type MarkdownDensity,
  type MarkdownTone,
} from "./markdownUrlHelpers";

const LazyMermaid = lazy(() => import("../LazyMermaid"));

export interface BuildMarkdownComponentOptions {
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
}: BuildMarkdownComponentOptions): Components {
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
              appStoreActions.setPreviewFile({ path: trimmedHref, baseDir });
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
            if (safeHref) api.openExternalUrl(safeHref).catch(() => {});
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
        } overflow-x-auto border ${
          isUserBubble ? "border-current/20" : "border-line"
        }`}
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
      const raw = extractMarkdownNodeText(children).replace(/\n$/, "");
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
  BuildMarkdownComponentOptions,
  "baseDir" | "disableLinks" | "inline" | "tone"
>): Components {
  const inlineCodeClass =
    tone === "user-bubble"
      ? "rounded px-1 py-0.5 text-[0.92em] font-mono border user-bubble-code"
      : "rounded px-1 py-0.5 text-[0.92em] font-mono bg-tint-strong border border-line-subtle text-inherit";

  return {
    h1: ({ children }) => (
      <span className="font-semibold text-inherit">{children} </span>
    ),
    h2: ({ children }) => (
      <span className="font-semibold text-inherit">{children} </span>
    ),
    h3: ({ children }) => (
      <span className="font-semibold text-inherit">{children} </span>
    ),
    h4: ({ children }) => (
      <span className="font-semibold text-inherit">{children} </span>
    ),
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
            if (safeHref) api.openExternalUrl(safeHref).catch(() => {});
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

export function getCachedMarkdownComponents(
  opts: BuildMarkdownComponentOptions
): Components {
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
