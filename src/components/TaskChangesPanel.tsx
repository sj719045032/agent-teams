import React, { useEffect, useMemo, useState } from "react";
import {
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Code2,
  Eye,
  FileCode2,
  FileDiff,
  GitBranch,
  GitCommit,
  Loader2,
} from "lucide-react";
import type { DiffResult, VerificationReceipt } from "../types";
import { api } from "../lib/api";
import { appStoreActions } from "../store/appStore";
import { useI18n } from "../i18n";
import { CopyButton } from "./CopyButton";
import { VerificationReceiptBadge } from "./VerificationReceiptBadge";
import {
  ChangedFileStatus,
  buildDisplayFiles,
  isRawDiffTruncated,
  normalizeChangedStatus,
  parseChangedFiles,
  resolveDiffBaseline,
  splitPathParts,
} from "./task-drawer/diffParser";
import type { ChangedFileSummary } from "./task-drawer/diffParser";

export {
  ChangedFileStatus,
  isRawDiffTruncated,
  normalizeChangedStatus,
  parseChangedFiles,
  resolveDiffBaseline,
};
export type { ChangedFileSummary };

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

interface TaskChangesPanelProps {
  taskId?: string;
  receiptOverride?: VerificationReceipt | null;
  diff: DiffResult | null;
  loading: boolean;
  workdir: string;
  branchName?: string | null;
  baseBranch?: string | null;
  isolationType?: string;
  hideVerificationBadge?: boolean;
  historicalStats?: {
    filesCount: number;
    additions: number;
    deletions: number;
  };
}

const RAW_DIFF_INITIAL_LINES = 1000;
const RAW_DIFF_LINES_STEP = 1000;

export const TaskChangesPanel: React.FC<TaskChangesPanelProps> = ({
  taskId,
  receiptOverride,
  diff,
  loading,
  workdir,
  branchName,
  baseBranch,
  isolationType,
  hideVerificationBadge = false,
  historicalStats,
}) => {
  const { t } = useI18n();
  const [rawOpen, setRawOpen] = useState(false);
  const [visibleRawLines, setVisibleRawLines] = useState(RAW_DIFF_INITIAL_LINES);
  const diffBaseline =
    diff?.baseRef?.trim() || resolveDiffBaseline(isolationType, baseBranch);
  const isMergedBranchScope = diff?.scope === "merged_branch";
  const isCommittedDirectScope = diff?.scope === "committed_direct";
  const hasHistoricalStats = Boolean(
    historicalStats &&
      (historicalStats.filesCount > 0 ||
        historicalStats.additions > 0 ||
        historicalStats.deletions > 0)
  );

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

  const effectiveBranch = (diff?.branch || branchName || "").trim();

  if (files.length === 0) {
    const emptyMessage =
      isolationType === "worktree_cleaned"
        ? t("artifactDrawer.changes.worktreeCleanedNotice")
        : hasHistoricalStats && historicalStats
        ? t("artifactDrawer.changes.noLiveChangesWithHistory", {
            files: historicalStats.filesCount,
            add: historicalStats.additions,
            del: historicalStats.deletions,
          })
        : t("artifactDrawer.changes.noChanges");
    return (
      <div className="flex-1 flex flex-col min-h-0 overflow-hidden bg-chrome">
        {/* Lightweight Summary Header Strip kept visible even when there are no uncommitted changes */}
        <div
          data-testid="changes-header-strip"
          className="px-4 py-2.5 border-b border-line-subtle bg-panel flex items-center justify-between gap-3 flex-wrap shrink-0"
        >
          <div className="flex items-center gap-2.5 min-w-0 flex-wrap">
            <span className="text-[12.5px] font-medium text-slate-400 tabular-nums">
              {t("artifactDrawer.changes.filesCount", { count: 0 })}
            </span>
            {isMergedBranchScope && (
              <span
                data-testid="diff-scope-merged-badge"
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-emerald-500/15 border border-emerald-400/30 text-emerald-200 text-[10.5px] font-medium shrink-0"
              >
                <CheckCircle2 className="w-3 h-3 text-emerald-400 shrink-0" />
                <span>
                  {t("artifactDrawer.changes.mergedBranchBadge", {
                    base: diffBaseline,
                  })}
                </span>
              </span>
            )}
            {effectiveBranch ? (
              <span
                data-testid="changes-branch-badge"
                title={`${effectiveBranch} · ${t("artifactDrawer.changes.vsBase", {
                  base: diffBaseline,
                })}`}
                className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded bg-violet-500/15 text-violet-300 text-[10.5px] font-mono max-w-[300px] truncate"
              >
                <GitBranch className="w-3 h-3 shrink-0" />
                <span className="truncate">{effectiveBranch}</span>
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
        </div>

        {taskId && !hideVerificationBadge && (
          <div className="px-4 pt-3 shrink-0">
            <VerificationReceiptBadge
              taskId={taskId}
              receiptOverride={receiptOverride}
            />
          </div>
        )}
        <div className="flex-1 flex flex-col items-center justify-center gap-3 text-slate-500 text-[13px] px-6 text-center min-h-0">
          <FileCode2 className="w-7 h-7 text-slate-600" />
          <p className="max-w-md leading-relaxed">{emptyMessage}</p>
        </div>
      </div>
    );
  }

  const isTruncated = isRawDiffTruncated(rawDiff);

  return (
    <div className="flex-1 flex flex-col min-h-0 overflow-hidden bg-chrome">
      {/* Summary Header Strip */}
      <div
        data-testid="changes-header-strip"
        className="px-4 py-2.5 border-b border-line-subtle bg-panel flex items-center justify-between gap-3 flex-wrap shrink-0"
      >
        <div className="flex items-center gap-2.5 min-w-0 flex-wrap">
          <span className="text-[12.5px] font-medium text-slate-200 tabular-nums">
            {t("artifactDrawer.changes.filesCount", { count: files.length })}
          </span>
          <span className="inline-flex items-center gap-1.5 text-[11.5px] font-mono tabular-nums">
            <span className="text-emerald-400">+{totalAdditions}</span>
            <span className="text-rose-400">-{totalDeletions}</span>
          </span>
          {isMergedBranchScope && (
            <span
              data-testid="diff-scope-merged-badge"
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-emerald-500/15 border border-emerald-400/30 text-emerald-200 text-[10.5px] font-medium shrink-0"
            >
              <CheckCircle2 className="w-3 h-3 text-emerald-400 shrink-0" />
              <span>
                {t("artifactDrawer.changes.mergedBranchBadge", {
                  base: diffBaseline,
                })}
              </span>
            </span>
          )}
          {isCommittedDirectScope && (
            <span
              data-testid="diff-scope-committed-badge"
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-sky-500/15 border border-sky-400/30 text-sky-200 text-[10.5px] font-medium shrink-0"
            >
              <GitCommit className="w-3 h-3 text-sky-300 shrink-0" />
              <span>
                {t("artifactDrawer.changes.committedDirectBadge", {
                  base: diffBaseline,
                })}
              </span>
            </span>
          )}
          {effectiveBranch ? (
            <span
              data-testid="changes-branch-badge"
              title={`${effectiveBranch} · ${t("artifactDrawer.changes.vsBase", {
                base: diffBaseline,
              })}`}
              className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded bg-violet-500/15 text-violet-300 text-[10.5px] font-mono max-w-[300px] truncate"
            >
              <GitBranch className="w-3 h-3 shrink-0" />
              <span className="truncate">{effectiveBranch}</span>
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
      </div>

      {/* Scrollable Changed-Files List + Optional Collapsed Raw Patch */}
      <div className="flex-1 overflow-y-auto px-4 py-3 space-y-3 min-h-0">
        {taskId && !hideVerificationBadge && (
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
