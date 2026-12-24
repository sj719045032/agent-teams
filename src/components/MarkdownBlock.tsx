import React, { Suspense, lazy, useMemo } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import hljs from "highlight.js/lib/core";
import typescript from "highlight.js/lib/languages/typescript";
import javascript from "highlight.js/lib/languages/javascript";
import rust from "highlight.js/lib/languages/rust";
import python from "highlight.js/lib/languages/python";
import bash from "highlight.js/lib/languages/bash";
import json from "highlight.js/lib/languages/json";
import css from "highlight.js/lib/languages/css";
import xml from "highlight.js/lib/languages/xml";
import sql from "highlight.js/lib/languages/sql";
import yaml from "highlight.js/lib/languages/yaml";
import diff from "highlight.js/lib/languages/diff";
import go from "highlight.js/lib/languages/go";
import markdown from "highlight.js/lib/languages/markdown";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ErrorBoundary } from "./ErrorBoundary";
import { CopyButton } from "./CopyButton";

hljs.registerLanguage("typescript", typescript);
hljs.registerLanguage("ts", typescript);
hljs.registerLanguage("tsx", typescript);
hljs.registerLanguage("javascript", javascript);
hljs.registerLanguage("js", javascript);
hljs.registerLanguage("jsx", javascript);
hljs.registerLanguage("rust", rust);
hljs.registerLanguage("rs", rust);
hljs.registerLanguage("python", python);
hljs.registerLanguage("py", python);
hljs.registerLanguage("bash", bash);
hljs.registerLanguage("sh", bash);
hljs.registerLanguage("zsh", bash);
hljs.registerLanguage("shell", bash);
hljs.registerLanguage("json", json);
hljs.registerLanguage("css", css);
hljs.registerLanguage("html", xml);
hljs.registerLanguage("xml", xml);
hljs.registerLanguage("sql", sql);
hljs.registerLanguage("yaml", yaml);
hljs.registerLanguage("yml", yaml);
hljs.registerLanguage("diff", diff);
hljs.registerLanguage("go", go);
hljs.registerLanguage("markdown", markdown);
hljs.registerLanguage("md", markdown);

const LazyMermaid = lazy(() => import("./LazyMermaid"));

interface MarkdownBlockProps {
  content: string;
  className?: string;
  isStreaming?: boolean;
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
    <div className="my-2.5 rounded-xl overflow-hidden border border-white/[0.08] bg-[#0a0d14]">
      <div className="flex items-center justify-between px-3 py-1.5 bg-white/[0.03] border-b border-white/[0.06] text-[11px] text-slate-400">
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

const REMARK_PLUGINS = [remarkGfm];

function buildMarkdownComponents(isStreaming: boolean): Components {
  return {
    h1: ({ children }) => (
      <h1 className="text-[17px] font-semibold text-white mt-4 mb-2 pb-1.5 border-b border-white/[0.08]">
        {children}
      </h1>
    ),
    h2: ({ children }) => (
      <h2 className="text-[15.5px] font-semibold text-white mt-4 mb-2">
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
      <strong className="font-semibold text-white">{children}</strong>
    ),
    blockquote: ({ children }) => (
      <blockquote className="my-2.5 pl-3.5 py-1 border-l-2 border-indigo-400/60 bg-indigo-500/[0.05] rounded-r-lg text-slate-300">
        {children}
      </blockquote>
    ),
    hr: () => <hr className="my-4 border-white/[0.08]" />,
    a: ({ href, children }) => {
      const safeHref =
        href && /^https?:\/\//i.test(href) ? href : undefined;
      return (
        <a
          href={safeHref}
          onClick={(e) => {
            e.preventDefault();
            if (safeHref) {
              openUrl(safeHref).catch(() => {});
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
      <div className="my-3 overflow-x-auto rounded-xl border border-white/[0.08]">
        <table className="w-full text-left border-collapse text-[12.5px]">
          {children}
        </table>
      </div>
    ),
    thead: ({ children }) => (
      <thead className="bg-white/[0.04] text-slate-200 border-b border-white/[0.08]">
        {children}
      </thead>
    ),
    th: ({ children }) => (
      <th className="px-3 py-2 font-semibold text-slate-100 whitespace-nowrap">
        {children}
      </th>
    ),
    td: ({ children }) => (
      <td className="px-3 py-2 border-t border-white/[0.05] text-slate-300 align-top">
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
            <pre className="my-2.5 rounded-xl border border-white/[0.08] bg-[#0b0e15] p-3 text-[12px] font-mono text-slate-400 overflow-x-auto">
              {raw}
            </pre>
          );
        }
        return (
          <ErrorBoundary fallbackTitle="Mermaid 图表渲染失败">
            <Suspense
              fallback={
                <div className="my-3 rounded-xl border border-white/[0.08] bg-[#0b0e15] p-3 text-[12px] text-slate-400">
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
          className="rounded-md bg-white/[0.08] px-1.5 py-0.5 text-[12px] font-mono text-indigo-200 border border-white/[0.06]"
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

export const MarkdownBlock: React.FC<MarkdownBlockProps> = React.memo(
  ({ content, className = "", isStreaming = false }) => {
    return (
      <div
        className={`text-[13.5px] leading-[1.7] text-slate-200 break-words ${className}`}
      >
        <ReactMarkdown
          remarkPlugins={REMARK_PLUGINS}
          components={
            isStreaming ? MD_COMPONENTS_STREAMING : MD_COMPONENTS_STATIC
          }
        >
          {content}
        </ReactMarkdown>
      </div>
    );
  }
);
