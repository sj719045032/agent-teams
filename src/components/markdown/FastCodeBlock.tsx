import React, { useMemo } from "react";
import { hljs } from "../../lib/hljs";
import { CopyButton } from "../CopyButton";

export const FastCodeBlock: React.FC<{
  lang: string;
  code: string;
  isStreaming: boolean;
  compact?: boolean;
}> = React.memo(({ lang, code, isStreaming, compact = false }) => {
  const highlightedHtml = useMemo(() => {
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
          compact
            ? "p-2.5 text-[11.5px] leading-[1.55]"
            : "p-3 text-[12px] leading-[1.6]"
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
