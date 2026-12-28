import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Code2,
  Eye,
  FileCode2,
  FileText,
  Loader2,
  Maximize2,
  Minimize2,
  RefreshCw,
  X,
} from "lucide-react";
import type { LocalFilePreview } from "../types";
import type { PreviewFileTarget } from "../store/appStore";
import { api } from "../lib/api";
import { appStoreActions } from "../store/appStore";
import { highlightCodeToLines } from "../lib/hljs";
import { useI18n } from "../i18n";
import { CopyButton } from "./CopyButton";
import { MarkdownBlock } from "./MarkdownBlock";
import { SlideDrawer } from "./SlideDrawer";

interface FilePreviewDrawerProps {
  target: PreviewFileTarget;
  onClose: () => void;
}

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function normalizeFallbackPath(raw: string, baseDir?: string): string {
  const withoutAnchor = raw.trim().split("#")[0] || raw.trim();
  let cleaned = withoutAnchor;
  if (/^file:\/\//i.test(cleaned)) {
    const rest = cleaned.slice(7);
    cleaned = /^localhost\//i.test(rest) ? `/${rest.slice(10)}` : rest;
  }
  try {
    cleaned = decodeURIComponent(cleaned);
  } catch {
    // preserve original string if percent encoding is malformed
  }
  if (
    baseDir &&
    !cleaned.startsWith("/") &&
    !cleaned.startsWith("~/") &&
    !/^[a-zA-Z]:[\\/]/.test(cleaned)
  ) {
    const base = baseDir.replace(/\/+$/, "");
    const rel = cleaned.replace(/^\.\//, "");
    return `${base}/${rel}`;
  }
  return cleaned;
}

function extractBaseName(path: string): string {
  const clean = path.split("#")[0] || path;
  const parts = clean.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || clean || "file";
}

function parentDirOf(filePath: string): string | undefined {
  const idx = Math.max(filePath.lastIndexOf("/"), filePath.lastIndexOf("\\"));
  if (idx <= 0) return undefined;
  return filePath.slice(0, idx);
}

const INITIAL_VISIBLE_LINES = 800;
const VISIBLE_LINES_STEP = 1000;
const MAX_HIGHLIGHT_LINES = 3000;

export const FilePreviewDrawer: React.FC<FilePreviewDrawerProps> = ({
  target,
  onClose,
}) => {
  const { t } = useI18n();
  const [preview, setPreview] = useState<LocalFilePreview | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState(false);
  const [viewMode, setViewMode] = useState<"rendered" | "source">("rendered");
  const [visibleLines, setVisibleLines] = useState(INITIAL_VISIBLE_LINES);
  const highlightedLineRef = useRef<HTMLTableRowElement | null>(null);
  const requestSeqRef = useRef(0);

  const loadPreview = useCallback(async () => {
    const reqSeq = ++requestSeqRef.current;
    setLoading(true);
    setError(null);
    try {
      const res = await api.readLocalFilePreview(
        target.path,
        target.baseDir ?? null
      );
      if (reqSeq !== requestSeqRef.current) return;
      setPreview(res);
      // If a markdown link explicitly targets a line range, jump straight to source view
      setViewMode(res.isMarkdown && res.lineStart === null ? "rendered" : "source");
      const targetLine = res.lineEnd ?? res.lineStart ?? 0;
      setVisibleLines(
        Math.max(INITIAL_VISIBLE_LINES, targetLine > 0 ? targetLine + 200 : INITIAL_VISIBLE_LINES)
      );
    } catch (e) {
      if (reqSeq !== requestSeqRef.current) return;
      setPreview(null);
      setError(String(e));
    } finally {
      if (reqSeq === requestSeqRef.current) {
        setLoading(false);
      }
    }
  }, [target.path, target.baseDir]);

  useEffect(() => {
    void loadPreview();
    return () => {
      requestSeqRef.current += 1;
    };
  }, [loadPreview]);

  const rawLines = useMemo(() => {
    if (!preview) return [];
    return preview.content.replace(/\r\n/g, "\n").split("\n");
  }, [preview]);

  const renderedLines = useMemo(
    () => rawLines.slice(0, visibleLines),
    [rawLines, visibleLines]
  );

  const showCodeView = Boolean(
    preview && (!preview.isMarkdown || viewMode === "source")
  );

  const highlightedLines = useMemo(() => {
    if (!preview || !showCodeView || rawLines.length > MAX_HIGHLIGHT_LINES) {
      return null;
    }
    return highlightCodeToLines(
      preview.content.replace(/\r\n/g, "\n"),
      preview.language
    );
  }, [preview, showCodeView, rawLines.length]);

  useEffect(() => {
    if (!showCodeView || !preview?.lineStart) return;
    const raf = requestAnimationFrame(() => {
      highlightedLineRef.current?.scrollIntoView({
        block: "center",
        behavior: "smooth",
      });
    });
    return () => cancelAnimationFrame(raf);
  }, [showCodeView, preview?.path, preview?.lineStart, preview?.lineEnd]);

  const fallbackPath = useMemo(
    () => normalizeFallbackPath(target.path, target.baseDir),
    [target.path, target.baseDir]
  );

  const displayPath = preview?.path ?? fallbackPath;
  const displayFileName = preview?.fileName ?? extractBaseName(fallbackPath);
  const lineRangeLabel = useMemo(() => {
    if (!preview?.lineStart) return null;
    if (preview.lineEnd && preview.lineEnd !== preview.lineStart) {
      return `L${preview.lineStart}-L${preview.lineEnd}`;
    }
    return `L${preview.lineStart}`;
  }, [preview?.lineStart, preview?.lineEnd]);

  const rangeStart = preview?.lineStart ?? null;
  const rangeEnd = preview?.lineEnd ?? preview?.lineStart ?? null;

  const handleOpenInIde = useCallback(async () => {
    if (!displayPath) return;
    try {
      await api.openInIde(displayPath);
    } catch (e) {
      appStoreActions.pushToast({ type: "error", text: String(e) });
    }
  }, [displayPath]);

  return (
    <SlideDrawer
      width={expanded ? "min(1260px, 92vw)" : "min(820px, 68vw)"}
      stacked
      zIndexClass="z-[60]"
      onClose={onClose}
    >
      {({ requestClose }) => (
        <>
          {/* Header */}
          <div className="px-4 py-3 border-b border-white/[0.08] bg-[#101421] flex items-center justify-between gap-3 shrink-0">
            <div className="flex items-center gap-2 min-w-0 flex-1">
              {preview?.isMarkdown ? (
                <FileText className="w-4 h-4 text-indigo-400 shrink-0" />
              ) : (
                <FileCode2 className="w-4 h-4 text-indigo-400 shrink-0" />
              )}
              <h3
                className="text-[13.5px] font-semibold text-white truncate"
                title={displayPath}
              >
                {displayFileName}
              </h3>
              {lineRangeLabel && (
                <span className="px-1.5 py-0.5 rounded-md bg-indigo-500/20 text-indigo-200 border border-indigo-400/30 text-[11px] font-mono shrink-0">
                  {lineRangeLabel}
                </span>
              )}
              {preview && (
                <span className="px-1.5 py-0.5 rounded bg-white/[0.06] text-slate-400 text-[10.5px] font-mono uppercase shrink-0">
                  {preview.language}
                </span>
              )}
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              {preview?.isMarkdown && (
                <div className="inline-flex items-center rounded-lg border border-white/[0.08] bg-white/[0.03] p-0.5 mr-0.5">
                  <button
                    type="button"
                    onClick={() => setViewMode("rendered")}
                    className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
                      viewMode === "rendered"
                        ? "bg-indigo-500/25 text-indigo-100"
                        : "text-slate-400 hover:text-slate-200"
                    }`}
                  >
                    <Eye className="w-3 h-3" />
                    {t("filePreview.viewRendered")}
                  </button>
                  <button
                    type="button"
                    onClick={() => setViewMode("source")}
                    className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
                      viewMode === "source"
                        ? "bg-indigo-500/25 text-indigo-100"
                        : "text-slate-400 hover:text-slate-200"
                    }`}
                  >
                    <FileCode2 className="w-3 h-3" />
                    {t("filePreview.viewSource")}
                  </button>
                </div>
              )}

              <CopyButton
                text={displayPath}
                label={t("filePreview.copyPath")}
                copiedLabel={t("common.actions.copied")}
                title={t("filePreview.copyPathTitle")}
                className="px-2 py-1 border border-white/[0.08] bg-white/[0.03]"
              />

              <button
                type="button"
                onClick={handleOpenInIde}
                title={t("common.actions.openInIde")}
                className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer shrink-0"
              >
                <Code2 className="w-3.5 h-3.5" />
                <span>{t("common.actions.openInIde")}</span>
              </button>

              <button
                type="button"
                onClick={() => setExpanded((e) => !e)}
                title={
                  expanded
                    ? t("filePreview.restoreWidth")
                    : t("filePreview.expandWidth")
                }
                className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
              >
                {expanded ? (
                  <Minimize2 className="w-3.5 h-3.5" />
                ) : (
                  <Maximize2 className="w-3.5 h-3.5" />
                )}
              </button>

              <button
                type="button"
                onClick={requestClose}
                title={t("common.actions.closeEsc")}
                className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
          </div>

          {/* Truncation Notice Banner */}
          {preview?.truncated && (
            <div className="px-4 py-2 bg-amber-500/12 border-b border-amber-400/25 flex items-center justify-between gap-3 text-[12px] text-amber-200 shrink-0">
              <div className="flex items-center gap-2 min-w-0">
                <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0" />
                <span className="truncate">
                  {t("filePreview.truncatedBanner", {
                    size: formatBytes(preview.sizeBytes),
                  })}
                </span>
              </div>
              <button
                type="button"
                onClick={handleOpenInIde}
                className="px-2 py-0.5 rounded bg-amber-500/20 hover:bg-amber-500/30 text-[11px] font-medium text-amber-100 cursor-pointer shrink-0"
              >
                {t("common.actions.openInIde")}
              </button>
            </div>
          )}

          {/* Main Body */}
          <div className="flex-1 min-h-0 overflow-auto bg-[#0b0e16]">
            {loading ? (
              <div className="h-full flex flex-col items-center justify-center gap-2.5 text-slate-400 text-[12.5px]">
                <Loader2 className="w-5 h-5 animate-spin text-indigo-400" />
                <span>{t("filePreview.loading")}</span>
              </div>
            ) : error ? (
              <div className="p-6 max-w-[560px] mx-auto mt-10">
                <div className="rounded-2xl border border-rose-500/25 bg-rose-500/[0.06] p-5 space-y-3">
                  <div className="flex items-center gap-2 text-rose-200 text-[14px] font-semibold">
                    <AlertTriangle className="w-4 h-4 text-rose-400 shrink-0" />
                    <span>{t("filePreview.errorTitle")}</span>
                  </div>
                  <p className="text-[12.5px] text-rose-100/90 leading-relaxed break-words">
                    {error}
                  </p>
                  <p
                    className="text-[11px] font-mono text-slate-400 bg-black/30 rounded-lg px-2.5 py-1.5 break-all"
                    title={displayPath}
                  >
                    {displayPath}
                  </p>
                  <div className="flex items-center gap-2 pt-1">
                    <button
                      type="button"
                      onClick={handleOpenInIde}
                      className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer"
                    >
                      <Code2 className="w-3.5 h-3.5" />
                      <span>{t("filePreview.openInIdeFallback")}</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => void loadPreview()}
                      className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-slate-300 hover:text-white bg-white/[0.06] hover:bg-white/[0.1] transition-colors cursor-pointer"
                    >
                      <RefreshCw className="w-3.5 h-3.5" />
                      <span>{t("common.actions.retry")}</span>
                    </button>
                  </div>
                </div>
              </div>
            ) : preview && preview.isMarkdown && viewMode === "rendered" ? (
              <div className="px-6 py-5 max-w-[880px] mx-auto">
                <MarkdownBlock
                  content={preview.content}
                  baseDir={parentDirOf(preview.path)}
                />
              </div>
            ) : preview ? (
              <div className="min-w-max py-2">
                <table className="w-full border-collapse font-mono text-[12px] leading-[1.65]">
                  <tbody>
                    {renderedLines.map((lineText, idx) => {
                      const lineNo = idx + 1;
                      const isHighlighted =
                        rangeStart !== null &&
                        rangeEnd !== null &&
                        lineNo >= rangeStart &&
                        lineNo <= rangeEnd;
                      const isAnchorStart =
                        rangeStart !== null && lineNo === rangeStart;
                      const htmlLine = highlightedLines?.[idx];

                      return (
                        <tr
                          key={lineNo}
                          ref={isAnchorStart ? highlightedLineRef : undefined}
                          className={`border-l-2 ${
                            isHighlighted
                              ? "bg-indigo-500/18 border-indigo-400"
                              : "border-transparent hover:bg-white/[0.025]"
                          }`}
                        >
                          <td
                            className={`select-none text-right align-top pr-3 pl-3 w-[1%] whitespace-nowrap tabular-nums text-[11px] ${
                              isHighlighted
                                ? "text-indigo-300 font-semibold"
                                : "text-slate-600"
                            }`}
                          >
                            {lineNo}
                          </td>
                          <td className="pr-4 pl-2 text-slate-200 whitespace-pre">
                            {htmlLine !== undefined ? (
                              <span
                                className="hljs"
                                dangerouslySetInnerHTML={{
                                  __html: htmlLine || " ",
                                }}
                              />
                            ) : (
                              <span>{lineText || " "}</span>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
                {rawLines.length > visibleLines && (
                  <div className="px-4 py-3 border-t border-white/[0.06] flex items-center gap-3 text-[11.5px] text-slate-400">
                    <span className="font-mono tabular-nums">
                      {visibleLines} / {rawLines.length}
                    </span>
                    <button
                      type="button"
                      onClick={() =>
                        setVisibleLines((n) =>
                          Math.min(rawLines.length, n + VISIBLE_LINES_STEP)
                        )
                      }
                      className="px-2.5 py-1 rounded-lg bg-white/[0.06] hover:bg-white/[0.12] text-slate-200 transition-colors cursor-pointer"
                    >
                      +{Math.min(VISIBLE_LINES_STEP, rawLines.length - visibleLines)}
                    </button>
                    <button
                      type="button"
                      onClick={() => setVisibleLines(rawLines.length)}
                      className="px-2.5 py-1 rounded-lg bg-indigo-500/20 hover:bg-indigo-500/30 text-indigo-200 transition-colors cursor-pointer"
                    >
                      All ({rawLines.length})
                    </button>
                  </div>
                )}
              </div>
            ) : null}
          </div>

          {/* Slim Footer */}
          <div className="px-4 h-10 border-t border-white/[0.07] bg-[#0a0d14] flex items-center justify-between gap-3 shrink-0">
            <div className="flex items-center gap-2 min-w-0">
              <span
                className="text-[11px] font-mono text-slate-500 truncate"
                title={displayPath}
              >
                {displayPath}
              </span>
            </div>

            {preview && (
              <div className="flex items-center gap-3 shrink-0 text-[11px] text-slate-500">
                <span className="font-mono tabular-nums">
                  {t("filePreview.linesCount", { count: rawLines.length })}
                </span>
                <span className="font-mono tabular-nums">
                  {formatBytes(preview.sizeBytes)}
                </span>
                <CopyButton
                  text={preview.content}
                  label={t("filePreview.copyContent")}
                  copiedLabel={t("common.actions.copied")}
                  title={t("filePreview.copyContent")}
                />
              </div>
            )}
          </div>
        </>
      )}
    </SlideDrawer>
  );
};
