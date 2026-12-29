import React, { useEffect, useMemo, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Code2,
  Eye,
  FileCode2,
  FileDiff,
  GitBranch,
  Loader2,
} from "lucide-react";
import type { DiffResult, VerificationReceipt } from "../types";
import { api } from "../lib/api";
import { appStoreActions } from "../store/appStore";
import { useI18n } from "../i18n";
import { CopyButton } from "./CopyButton";
import { VerificationReceiptBadge } from "./VerificationReceiptBadge";

export const ChangedFileStatus = {
  Added: "added",
  Deleted: "deleted",
  Modified: "modified",
  Renamed: "renamed",
} as const;
export type ChangedFileStatus =
  (typeof ChangedFileStatus)[keyof typeof ChangedFileStatus];

export interface ChangedFileSummary {
  path: string;
  additions: number;
  deletions: number;
  status: ChangedFileStatus;
  patch: string;
}

function unquoteGitPath(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2) {
    return trimmed
      .slice(1, -1)
      .replace(/\\"/g, '"')
      .replace(/\\\\/g, "\\");
  }
  return trimmed;
}

function extractPathFromDiffGitHeader(headerLine: string): {
  oldPath: string;
  newPath: string;
} {
  // Handle quoted form: diff --git "a/foo bar" "b/foo bar"
  const quoted = headerLine.match(/^diff --git "a\/(.+?)" "b\/(.+)"$/);
  if (quoted) {
    return {
      oldPath: unquoteGitPath(`"${quoted[1]}"`),
      newPath: unquoteGitPath(`"${quoted[2]}"`),
    };
  }
  // Standard form: diff --git a/<old> b/<new>
  const rest = headerLine.slice("diff --git ".length);
  const sepIdx = rest.lastIndexOf(" b/");
  if (sepIdx > 2 && rest.startsWith("a/")) {
    return {
      oldPath: rest.slice(2, sepIdx),
      newPath: rest.slice(sepIdx + 3),
    };
  }
  const fallback = rest.replace(/^a\//, "").trim();
  return { oldPath: fallback, newPath: fallback };
}

/**
 * Pure unified-diff parser extracting per-file path, status, line stats, and patch slice.
 */
export function parseChangedFiles(diffText: string): ChangedFileSummary[] {
  if (!diffText || !diffText.trim()) return [];

  const lines = diffText.replace(/\r\n/g, "\n").split("\n");
  const sections: string[][] = [];
  let current: string[] | null = null;

  for (const line of lines) {
    if (line.startsWith("diff --git ")) {
      if (current) sections.push(current);
      current = [line];
    } else if (current) {
      current.push(line);
    }
  }
  if (current) sections.push(current);

  const results: ChangedFileSummary[] = [];

  for (const section of sections) {
    const header = section[0];
    const { oldPath: headerOld, newPath: headerNew } =
      extractPathFromDiffGitHeader(header);

    let isNewFile = false;
    let isDeletedFile = false;
    let isRenamed = false;
    let renameTo: string | null = null;
    let minusPath: string | null = null;
    let plusPath: string | null = null;
    let additions = 0;
    let deletions = 0;
    let inHunk = false;

    for (let i = 1; i < section.length; i++) {
      const line = section[i];

      if (!inHunk) {
        if (line.startsWith("new file mode ")) {
          isNewFile = true;
          continue;
        }
        if (line.startsWith("deleted file mode ")) {
          isDeletedFile = true;
          continue;
        }
        if (line.startsWith("rename from ")) {
          isRenamed = true;
          continue;
        }
        if (line.startsWith("rename to ")) {
          isRenamed = true;
          renameTo = unquoteGitPath(line.slice("rename to ".length));
          continue;
        }
        if (line.startsWith("--- ")) {
          const p = unquoteGitPath(line.slice(4).trim());
          if (p === "/dev/null") {
            isNewFile = true;
          } else {
            minusPath = p.replace(/^a\//, "");
          }
          continue;
        }
        if (line.startsWith("+++ ")) {
          const p = unquoteGitPath(line.slice(4).trim());
          if (p === "/dev/null") {
            isDeletedFile = true;
          } else {
            plusPath = p.replace(/^b\//, "");
          }
          continue;
        }
        if (line.startsWith("@@ ")) {
          inHunk = true;
          continue;
        }
      } else {
        if (line.startsWith("@@ ")) {
          continue;
        }
        if (line.startsWith("+") && !line.startsWith("+++ ")) {
          additions++;
        } else if (line.startsWith("-") && !line.startsWith("--- ")) {
          deletions++;
        }
      }
    }

    const status: ChangedFileStatus = isNewFile
      ? ChangedFileStatus.Added
      : isDeletedFile
      ? ChangedFileStatus.Deleted
      : isRenamed || (headerOld !== headerNew && !isNewFile && !isDeletedFile)
      ? ChangedFileStatus.Renamed
      : ChangedFileStatus.Modified;

    const path =
      renameTo ||
      (status === ChangedFileStatus.Deleted
        ? minusPath || headerOld
        : plusPath || headerNew || minusPath || headerOld);

    // Trim trailing blank lines from patch slice for clean display
    let end = section.length;
    while (end > 1 && section[end - 1] === "") end--;

    results.push({
      path,
      additions,
      deletions,
      status,
      patch: section.slice(0, end).join("\n"),
    });
  }

  return results;
}

export function normalizeChangedStatus(raw: string): ChangedFileStatus {
  const s = raw.trim().toLowerCase();
  if (s === "added" || s === "a" || s === "??" || s === "untracked" || s === "new") {
    return "added";
  }
  if (s === "deleted" || s === "d" || s === "removed") {
    return "deleted";
  }
  if (s === "renamed" || s.startsWith("r")) {
    return "renamed";
  }
  return "modified";
}

function buildDisplayFiles(diff: DiffResult): ChangedFileSummary[] {
  const parsed = parseChangedFiles(diff.rawDiff || "");
  if (diff.files.length === 0) return parsed;

  const parsedByPath = new Map<string, ChangedFileSummary>();
  for (const item of parsed) {
    parsedByPath.set(item.path, item);
  }

  const seen = new Set<string>();
  const merged: ChangedFileSummary[] = [];

  for (const f of diff.files) {
    const p = parsedByPath.get(f.path);
    seen.add(f.path);
    merged.push({
      path: f.path,
      additions: f.additions > 0 || !p ? f.additions : p.additions,
      deletions: f.deletions > 0 || !p ? f.deletions : p.deletions,
      status: f.status
        ? normalizeChangedStatus(f.status)
        : p?.status ?? "modified",
      patch: p?.patch ?? "",
    });
  }

  for (const p of parsed) {
    if (!seen.has(p.path)) {
      merged.push(p);
    }
  }

  return merged;
}

export function isRawDiffTruncated(rawDiff: string): boolean {
  return rawDiff.includes("[Diff 过大，已截断") || rawDiff.length >= 295_000;
}

function splitPathParts(filePath: string): { dir: string; name: string } {
  const idx = filePath.lastIndexOf("/");
  if (idx === -1) return { dir: "", name: filePath };
  return {
    dir: filePath.slice(0, idx + 1),
    name: filePath.slice(idx + 1),
  };
}

const STATUS_BADGE_STYLE: Record<
  ChangedFileStatus,
  { letter: string; cls: string }
> = {
  added: {
    letter: "A",
    cls: "bg-emerald-500/18 text-emerald-300 border-emerald-400/30",
  },
  modified: {
    letter: "M",
    cls: "bg-sky-500/18 text-sky-300 border-sky-400/30",
  },
  deleted: {
    letter: "D",
    cls: "bg-rose-500/18 text-rose-300 border-rose-400/30",
  },
  renamed: {
    letter: "R",
    cls: "bg-violet-500/18 text-violet-300 border-violet-400/30",
  },
};

export function resolveDiffBaseline(
  isolationType?: string,
  baseBranch?: string | null
): string {
  if (isolationType === "direct") return "HEAD";
  const trimmed = baseBranch?.trim();
  return trimmed || "HEAD";
}

interface TaskChangesPanelProps {
  taskId?: string;
  receiptOverride?: VerificationReceipt | null;
  diff: DiffResult | null;
  loading: boolean;
  workdir: string;
  baseBranch?: string | null;
  isolationType?: string;
}

const RAW_DIFF_INITIAL_LINES = 1000;
const RAW_DIFF_LINES_STEP = 1000;

export const TaskChangesPanel: React.FC<TaskChangesPanelProps> = ({
  taskId,
  receiptOverride,
  diff,
  loading,
  workdir,
  baseBranch,
  isolationType,
}) => {
  const { t } = useI18n();
  const [rawOpen, setRawOpen] = useState(false);
  const [visibleRawLines, setVisibleRawLines] = useState(RAW_DIFF_INITIAL_LINES);
  const diffBaseline = resolveDiffBaseline(isolationType, baseBranch);

  const rawDiff = diff?.rawDiff ?? "";
  const rawDiffLines = useMemo(
    () => (rawOpen && rawDiff ? rawDiff.split("\n") : []),
    [rawOpen, rawDiff]
  );
  const renderedRawDiffLines = useMemo(
    () => rawDiffLines.slice(0, visibleRawLines),
    [rawDiffLines, visibleRawLines]
  );

  useEffect(() => {
    setVisibleRawLines(RAW_DIFF_INITIAL_LINES);
  }, [rawDiff, rawOpen]);

  const files = useMemo(
    () => (diff ? buildDisplayFiles(diff) : []),
    [diff]
  );

  const totalAdditions = useMemo(
    () =>
      diff?.totalAdditions ??
      files.reduce((acc, f) => acc + f.additions, 0),
    [diff, files]
  );
  const totalDeletions = useMemo(
    () =>
      diff?.totalDeletions ??
      files.reduce((acc, f) => acc + f.deletions, 0),
    [diff, files]
  );

  const statusLabel = (s: ChangedFileStatus) => {
    switch (s) {
      case ChangedFileStatus.Added:
        return t("artifactDrawer.changes.statusAdded");
      case ChangedFileStatus.Deleted:
        return t("artifactDrawer.changes.statusDeleted");
      case ChangedFileStatus.Renamed:
        return t("artifactDrawer.changes.statusRenamed");
      default:
        return t("artifactDrawer.changes.statusModified");
    }
  };

  if (loading && !diff) {
    return (
      <div className="flex-1 flex items-center justify-center gap-2 text-slate-400 text-[13px] min-h-0">
        <Loader2 className="w-4 h-4 animate-spin text-indigo-400" />
        <span>{t("common.empty.loading")}</span>
      </div>
    );
  }

  if (!diff || !diff.isGitRepo) {
    return (
      <div className="flex-1 flex flex-col items-center justify-center gap-3 text-slate-500 text-[13px] px-6 text-center min-h-0">
        <FileDiff className="w-7 h-7 text-slate-600" />
        <p>{t("artifactDrawer.changes.notGitRepo")}</p>
        {workdir && (
          <button
            type="button"
            onClick={() => void api.openInIde(workdir)}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer"
          >
            <Code2 className="w-3.5 h-3.5 text-indigo-300" />
            {t("artifactDrawer.changes.openInIde")}
          </button>
        )}
      </div>
    );
  }

  if (files.length === 0) {
    return (
      <div className="flex-1 flex flex-col min-h-0 overflow-hidden bg-chrome">
        {taskId && (
          <div className="px-4 pt-3 shrink-0">
            <VerificationReceiptBadge
              taskId={taskId}
              receiptOverride={receiptOverride}
            />
          </div>
        )}
        <div className="flex-1 flex flex-col items-center justify-center gap-3 text-slate-500 text-[13px] px-6 text-center min-h-0">
          <FileCode2 className="w-7 h-7 text-slate-600" />
          <p>{t("artifactDrawer.changes.noChanges")}</p>
          {workdir && (
            <button
              type="button"
              onClick={() => void api.openInIde(workdir)}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer"
            >
              <Code2 className="w-3.5 h-3.5 text-indigo-300" />
              {t("artifactDrawer.changes.openInIde")}
            </button>
          )}
        </div>
      </div>
    );
  }

  const isTruncated = isRawDiffTruncated(rawDiff);

  return (
    <div className="flex-1 flex flex-col min-h-0 overflow-hidden bg-chrome">
      {/* Summary Header Strip */}
      <div className="px-4 py-2.5 border-b border-line-subtle bg-panel flex items-center justify-between gap-3 flex-wrap shrink-0">
        <div className="flex items-center gap-2.5 min-w-0 flex-wrap">
          <span className="text-[12.5px] font-medium text-slate-200 tabular-nums">
            {t("artifactDrawer.changes.filesCount", { count: files.length })}
          </span>
          <span className="inline-flex items-center gap-1.5 text-[11.5px] font-mono tabular-nums">
            <span className="text-emerald-400">+{totalAdditions}</span>
            <span className="text-rose-400">-{totalDeletions}</span>
          </span>
          {diff.branch ? (
            <span
              title={`${diff.branch} · ${t("artifactDrawer.changes.vsBase", {
                base: diffBaseline,
              })}`}
              className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded bg-violet-500/15 text-violet-300 text-[10.5px] font-mono max-w-[300px] truncate"
            >
              <GitBranch className="w-3 h-3 shrink-0" />
              <span className="truncate">{diff.branch}</span>
              <span className="text-slate-500 shrink-0">·</span>
              <span className="text-slate-300 shrink-0 font-sans">
                {t("artifactDrawer.changes.vsBase", { base: diffBaseline })}
              </span>
            </span>
          ) : (
            <span className="inline-flex items-center px-1.5 py-0.5 rounded bg-tint text-slate-400 text-[10.5px] shrink-0">
              {t("artifactDrawer.changes.vsBase", { base: diffBaseline })}
            </span>
          )}
        </div>

        {workdir && (
          <button
            type="button"
            onClick={() => void api.openInIde(workdir)}
            className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer shrink-0"
          >
            <Code2 className="w-3.5 h-3.5 text-indigo-300" />
            {t("artifactDrawer.changes.openInIde")}
          </button>
        )}
      </div>

      {/* Scrollable Changed-Files List + Optional Collapsed Raw Patch */}
      <div className="flex-1 overflow-y-auto px-4 py-3 space-y-3 min-h-0">
        {taskId && (
          <VerificationReceiptBadge
            taskId={taskId}
            receiptOverride={receiptOverride}
          />
        )}
        <div className="rounded-xl border border-line-subtle bg-card divide-y divide-white/[0.05] overflow-hidden">
          {files.map((file) => {
            const badge = STATUS_BADGE_STYLE[file.status];
            const { dir, name } = splitPathParts(file.path);
            return (
              <button
                key={file.path}
                type="button"
                title={`${file.path} · ${t("artifactDrawer.changes.clickToPreview")}`}
                onClick={() =>
                  appStoreActions.setPreviewFile({
                    path: file.path,
                    baseDir: workdir,
                  })
                }
                className="group w-full flex items-center justify-between gap-3 px-3 py-2 text-left hover:bg-tint transition-colors cursor-pointer"
              >
                <div className="flex items-center gap-2.5 min-w-0 flex-1">
                  <span
                    title={statusLabel(file.status)}
                    className={`w-5 h-5 rounded-md border text-[10.5px] font-mono font-semibold inline-flex items-center justify-center shrink-0 ${badge.cls}`}
                  >
                    {badge.letter}
                  </span>
                  <span className="font-mono text-[12px] truncate min-w-0">
                    {dir && <span className="text-slate-500">{dir}</span>}
                    <span className="text-slate-100 group-hover:text-indigo-200 transition-colors">
                      {name}
                    </span>
                  </span>
                </div>

                <div className="flex items-center gap-2.5 shrink-0">
                  <span className="inline-flex items-center gap-1.5 text-[11px] font-mono tabular-nums">
                    {file.additions > 0 && (
                      <span className="text-emerald-400">+{file.additions}</span>
                    )}
                    {file.deletions > 0 && (
                      <span className="text-rose-400">-{file.deletions}</span>
                    )}
                    {file.additions === 0 && file.deletions === 0 && (
                      <span className="text-slate-500">0</span>
                    )}
                  </span>
                  <Eye className="w-3.5 h-3.5 text-slate-600 group-hover:text-indigo-300 transition-colors" />
                </div>
              </button>
            );
          })}
        </div>

        {/* Optional Collapsed-by-Default Raw Patch Sanity Check */}
        {rawDiff.trim().length > 0 && (
          <div className="rounded-xl border border-line-subtle bg-panel overflow-hidden">
            <div className="px-3 py-2 flex items-center justify-between gap-2">
              <button
                type="button"
                onClick={() => setRawOpen((v) => !v)}
                className="inline-flex items-center gap-1.5 text-[11.5px] font-medium text-slate-400 hover:text-slate-100 transition-colors cursor-pointer"
              >
                {rawOpen ? (
                  <ChevronDown className="w-3.5 h-3.5 text-indigo-300" />
                ) : (
                  <ChevronRight className="w-3.5 h-3.5 text-slate-500" />
                )}
                <span>
                  {rawOpen
                    ? t("artifactDrawer.changes.hideRawPatch")
                    : t("artifactDrawer.changes.viewRawPatch")}
                </span>
              </button>

              {rawOpen && (
                <CopyButton
                  text={rawDiff}
                  label={t("artifactDrawer.changes.copyRawPatch")}
                />
              )}
            </div>

            {rawOpen && (
              <div className="border-t border-line-subtle">
                {isTruncated && (
                  <div className="px-3 py-1.5 bg-amber-500/10 border-b border-amber-400/20 text-[11px] text-amber-200">
                    {t("artifactDrawer.changes.truncatedNotice")}
                  </div>
                )}
                <pre className="p-3 text-[11.5px] leading-[1.55] font-mono bg-field overflow-x-auto max-h-[420px] overflow-y-auto whitespace-pre">
                  {renderedRawDiffLines.map((line, idx) => {
                    const cls = line.startsWith("@@")
                      ? "text-sky-300 bg-sky-500/10 block px-1 -mx-1"
                      : line.startsWith("+") && !line.startsWith("+++")
                      ? "text-emerald-300 bg-emerald-500/10 block px-1 -mx-1"
                      : line.startsWith("-") && !line.startsWith("---")
                      ? "text-rose-300 bg-rose-500/10 block px-1 -mx-1"
                      : line.startsWith("diff --git") ||
                        line.startsWith("index ") ||
                        line.startsWith("---") ||
                        line.startsWith("+++")
                      ? "text-slate-500 block"
                      : "text-slate-300 block";
                    return (
                      <span key={idx} className={cls}>
                        {line || " "}
                      </span>
                    );
                  })}
                </pre>
                {rawDiffLines.length > visibleRawLines && (
                  <div className="px-3 py-2 border-t border-line-subtle bg-chrome flex items-center gap-2.5 text-[11px] text-slate-400">
                    <span className="font-mono tabular-nums">
                      {visibleRawLines} / {rawDiffLines.length}
                    </span>
                    <button
                      type="button"
                      onClick={() =>
                        setVisibleRawLines((n) =>
                          Math.min(rawDiffLines.length, n + RAW_DIFF_LINES_STEP)
                        )
                      }
                      className="px-2 py-0.5 rounded bg-tint hover:bg-tint-strong text-slate-200 transition-colors cursor-pointer"
                    >
                      +{Math.min(RAW_DIFF_LINES_STEP, rawDiffLines.length - visibleRawLines)}
                    </button>
                    <button
                      type="button"
                      onClick={() => setVisibleRawLines(rawDiffLines.length)}
                      className="px-2 py-0.5 rounded bg-indigo-500/20 hover:bg-indigo-500/30 text-indigo-200 transition-colors cursor-pointer"
                    >
                      All ({rawDiffLines.length})
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
};
