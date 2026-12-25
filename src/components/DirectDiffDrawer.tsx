import React, { useCallback, useEffect, useState } from "react";
import {
  ChevronDown,
  Code2,
  CornerDownLeft,
  FileDiff,
  GitBranch,
  GitCommitHorizontal,
  History,
  Loader2,
  PanelRight,
  RefreshCw,
  Terminal,
  X,
} from "lucide-react";
import type { GitCommitInfo, ProjectDiffResponse } from "../types";
import { api } from "../lib/api";
import { useI18n } from "../i18n";
import { DiffViewer } from "./DiffViewer";
import { CopyButton } from "./CopyButton";
import { SlideDrawer } from "./SlideDrawer";

export interface DirectDiffTarget {
  projectId: string;
  projectName?: string;
  projectPath?: string;
  scope: string; // "auto" | "working" | "last_commit" | "commit"
  commitRef?: string | null;
  preloaded?: ProjectDiffResponse | null;
}

interface DirectDiffDrawerProps {
  target: DirectDiffTarget;
  pinned?: boolean;
  onTogglePin?: () => void;
  onClose: () => void;
  onQuoteToMaster: (text: string) => void;
}

export const DirectDiffDrawer: React.FC<DirectDiffDrawerProps> = ({
  target,
  pinned = false,
  onTogglePin,
  onClose,
  onQuoteToMaster,
}) => {
  const { t, locale } = useI18n();
  const [data, setData] = useState<ProjectDiffResponse | null>(
    target.preloaded ?? null
  );
  const [scope, setScope] = useState<string>(
    target.preloaded?.scope ?? target.scope ?? "auto"
  );
  const [commitRef, setCommitRef] = useState<string>(
    target.preloaded?.commitRef ?? target.commitRef ?? ""
  );
  const [customRefInput, setCustomRefInput] = useState<string>(
    target.preloaded?.commitRef ?? target.commitRef ?? ""
  );
  const [loading, setLoading] = useState<boolean>(!target.preloaded);
  const [error, setError] = useState<string | null>(null);
  const [commits, setCommits] = useState<GitCommitInfo[]>([]);
  const [commitsLoading, setCommitsLoading] = useState(false);
  const [commitPickerOpen, setCommitPickerOpen] = useState(false);

  const fetchDiff = useCallback(
    async (nextScope: string, nextRef?: string | null) => {
      setLoading(true);
      setError(null);
      try {
        const res = await api.getProjectDiff(
          target.projectId,
          nextScope,
          nextRef ?? null
        );
        setData(res);
        setScope(res.scope);
        setCommitRef(res.commitRef ?? "");
        if (res.commitRef) setCustomRefInput(res.commitRef);
      } catch (e) {
        setError(String(e));
      } finally {
        setLoading(false);
      }
    },
    [target.projectId]
  );

  // Sync when target changes
  useEffect(() => {
    if (target.preloaded) {
      setData(target.preloaded);
      setScope(target.preloaded.scope);
      setCommitRef(target.preloaded.commitRef ?? "");
      setCustomRefInput(target.preloaded.commitRef ?? "");
      setLoading(false);
      setError(null);
    } else {
      void fetchDiff(target.scope || "auto", target.commitRef ?? null);
    }
  }, [target, fetchDiff]);

  // Preload recent commits for 1-click commit switching
  useEffect(() => {
    let cancelled = false;
    setCommitsLoading(true);
    api
      .getProjectGitLog(target.projectId, 15)
      .then((res) => {
        if (!cancelled) setCommits(res.commits);
      })
      .catch(() => {
        // ignore if non-git repo
      })
      .finally(() => {
        if (!cancelled) setCommitsLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [target.projectId]);

  const projectName =
    data?.projectName || target.projectName || t("diffDrawer.title");
  const projectPath = data?.projectPath || target.projectPath || "";
  const branch = data?.diff.branch || "";

  const handleSelectCommit = (hash: string) => {
    setCommitPickerOpen(false);
    setCustomRefInput(hash);
    void fetchDiff("commit", hash);
  };

  const handleQuote = () => {
    if (locale === "en-US") {
      const scopeDesc =
        scope === "working"
          ? "uncommitted workspace changes"
          : scope === "last_commit"
          ? `latest commit ${commitRef || "HEAD"}${data?.commitSubject ? ` (${data.commitSubject})` : ""}`
          : `commit ${commitRef}${data?.commitSubject ? ` (${data.commitSubject})` : ""}`;
      onQuoteToMaster(`Regarding @${projectName} ${scopeDesc}: `);
    } else {
      const scopeDesc =
        scope === "working"
          ? "当前工作区未提交改动"
          : scope === "last_commit"
          ? `最新提交 ${commitRef || "HEAD"}${data?.commitSubject ? `（${data.commitSubject}）` : ""}`
          : `提交 ${commitRef}${data?.commitSubject ? `（${data.commitSubject}）` : ""}`;
      onQuoteToMaster(`针对 @${projectName} 的${scopeDesc}：`);
    }
    onClose();
  };

  return (
    <SlideDrawer
      width={pinned ? "52vw" : "min(1280px, 94vw)"}
      pinned={pinned}
      onClose={onClose}
      onEscape={(requestClose) => {
        if (commitPickerOpen) {
          setCommitPickerOpen(false);
        } else {
          requestClose();
        }
      }}
    >
      {({ requestClose }) => (
        <>
        {/* Top Header */}
        <div className="px-4 py-3 border-b border-white/[0.07] bg-[#101421] flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-2 min-w-0 flex-1">
            <FileDiff className="w-4 h-4 text-indigo-400 shrink-0" />
            <span className="px-1.5 py-0.5 rounded bg-indigo-500/18 text-indigo-300 text-[11px] font-medium shrink-0">
              {t("diffDrawer.title")}
            </span>
            <h3 className="text-[13.5px] font-semibold text-white truncate">
              {projectName}
            </h3>
            {branch && (
              <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-violet-500/15 text-violet-300 text-[10.5px] font-mono shrink-0">
                <GitBranch className="w-3 h-3" />
                {branch}
              </span>
            )}
            {data && (
              <span className="text-[11px] font-mono tabular-nums text-slate-400 shrink-0">
                {t("widgets.diff.subtitle", {
                  files: data.diff.files.length,
                  additions: data.diff.totalAdditions,
                  deletions: data.diff.totalDeletions,
                })}
              </span>
            )}
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            <button
              type="button"
              disabled={loading}
              onClick={() =>
                void fetchDiff(
                  scope,
                  scope === "commit" ? commitRef || customRefInput : null
                )
              }
              title={t("artifactDrawer.refreshDiff")}
              className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] text-slate-300 hover:text-white hover:bg-white/[0.08] cursor-pointer disabled:opacity-40"
            >
              <RefreshCw
                className={`w-3.5 h-3.5 ${loading ? "animate-spin" : ""}`}
              />
              {t("common.actions.refresh")}
            </button>
            {projectPath && (
              <>
                <button
                  type="button"
                  onClick={() => void api.openInIde(projectPath)}
                  title={t("common.actions.openInIde")}
                  className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                >
                  <Code2 className="w-3.5 h-3.5" />
                </button>
                <button
                  type="button"
                  onClick={() => void api.openInTerminal(projectPath)}
                  title={t("common.actions.openInTerminal")}
                  className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                >
                  <Terminal className="w-3.5 h-3.5" />
                </button>
              </>
            )}
            {onTogglePin && (
              <button
                type="button"
                onClick={onTogglePin}
                title={
                  pinned
                    ? t("artifactDrawer.unpinSplit")
                    : t("artifactDrawer.pinSplit")
                }
                className={`inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium border transition-colors cursor-pointer ${
                  pinned
                    ? "bg-indigo-500/22 text-indigo-100 border-indigo-400/40"
                    : "bg-white/[0.04] text-slate-300 hover:text-white hover:bg-white/[0.09] border-white/[0.08]"
                }`}
              >
                <PanelRight className="w-3.5 h-3.5" />
                <span>
                  {pinned
                    ? t("artifactDrawer.pinnedShort")
                    : t("artifactDrawer.pinShort")}
                </span>
              </button>
            )}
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

        {/* Scope Switcher Bar */}
        <div className="px-4 py-2 border-b border-white/[0.06] bg-[#0b0e16] flex items-center justify-between gap-3 flex-wrap shrink-0">
          <div className="flex items-center gap-1.5 flex-wrap">
            <button
              type="button"
              onClick={() => void fetchDiff("working", null)}
              className={`px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                scope === "working"
                  ? "bg-indigo-500/25 text-indigo-200 border border-indigo-400/35"
                  : "text-slate-400 hover:text-slate-200 hover:bg-white/[0.05] border border-transparent"
              }`}
            >
              {t("diffDrawer.workspaceChanges")}
            </button>

            <button
              type="button"
              onClick={() => void fetchDiff("last_commit", null)}
              className={`px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                scope === "last_commit"
                  ? "bg-indigo-500/25 text-indigo-200 border border-indigo-400/35"
                  : "text-slate-400 hover:text-slate-200 hover:bg-white/[0.05] border border-transparent"
              }`}
            >
              {t("diffDrawer.latestCommitHead")}
            </button>

            {/* Specific Commit Picker */}
            <div className="relative">
              <button
                type="button"
                onClick={() => setCommitPickerOpen((o) => !o)}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                  scope === "commit"
                    ? "bg-indigo-500/25 text-indigo-200 border border-indigo-400/35"
                    : "text-slate-400 hover:text-slate-200 hover:bg-white/[0.05] border border-white/[0.07]"
                }`}
              >
                <History className="w-3.5 h-3.5" />
                <span>
                  {scope === "commit" && commitRef
                    ? t("diffDrawer.commitLabel", { hash: commitRef })
                    : locale === "en-US"
                    ? "Select Commit"
                    : "指定 Commit"}
                </span>
                <ChevronDown className="w-3 h-3 opacity-70" />
              </button>

              {commitPickerOpen && (
                <div className="absolute left-0 top-full mt-1.5 w-[440px] max-w-[85vw] rounded-xl bg-[#131826] border border-white/[0.12] shadow-[0_18px_50px_rgba(0,0,0,0.75)] z-50 overflow-hidden">
                  <div className="p-2 border-b border-white/[0.07] bg-[#0f1320] flex items-center gap-1.5">
                    <input
                      type="text"
                      value={customRefInput}
                      onChange={(e) => setCustomRefInput(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && customRefInput.trim()) {
                          handleSelectCommit(customRefInput.trim());
                        }
                      }}
                      placeholder={
                        locale === "en-US"
                          ? "Enter commit hash or ref (e.g. HEAD~1) and press Enter..."
                          : "输入 commit hash 或 ref（如 HEAD~1）按回车..."
                      }
                      className="flex-1 bg-[#090c14] text-slate-100 text-[12px] font-mono px-2.5 py-1.5 rounded-lg border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
                    />
                    <button
                      type="button"
                      disabled={!customRefInput.trim()}
                      onClick={() => handleSelectCommit(customRefInput.trim())}
                      className="px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 cursor-pointer shrink-0"
                    >
                      {locale === "en-US" ? "View" : "查看"}
                    </button>
                  </div>

                  <div className="max-h-[280px] overflow-y-auto p-1.5 space-y-0.5">
                    {commitsLoading ? (
                      <div className="py-6 flex justify-center">
                        <Loader2 className="w-4 h-4 animate-spin text-indigo-400" />
                      </div>
                    ) : commits.length === 0 ? (
                      <p className="py-5 text-center text-[11.5px] text-slate-500">
                        {t("widgets.gitLog.empty")}
                      </p>
                    ) : (
                      commits.map((c) => (
                        <button
                          key={c.hash}
                          type="button"
                          onClick={() => handleSelectCommit(c.hash)}
                          className={`w-full text-left flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg text-[12px] transition-colors cursor-pointer ${
                            commitRef === c.shortHash || commitRef === c.hash
                              ? "bg-indigo-500/20 text-white"
                              : "text-slate-300 hover:bg-white/[0.06]"
                          }`}
                        >
                          <div className="flex items-center gap-2 min-w-0 flex-1">
                            <GitCommitHorizontal className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
                            <span className="font-mono text-[11px] text-indigo-300 shrink-0">
                              {c.shortHash}
                            </span>
                            <span className="truncate">{c.subject}</span>
                          </div>
                          <span className="text-[10.5px] text-slate-500 shrink-0">
                            {c.relativeTime}
                          </span>
                        </button>
                      ))
                    )}
                  </div>
                </div>
              )}
            </div>
          </div>

          {data?.commitSubject && (
            <div className="flex items-center gap-1.5 text-[11.5px] text-slate-300 min-w-0 max-w-[45%]">
              {data.commitRef && (
                <span className="font-mono text-indigo-300 shrink-0">
                  {data.commitRef}
                </span>
              )}
              <span className="truncate" title={data.commitSubject}>
                {data.commitSubject}
              </span>
            </div>
          )}
        </div>

        {/* Error Banner */}
        {error && (
          <div className="px-4 py-2 bg-rose-500/12 border-b border-rose-400/25 text-[12px] text-rose-200 shrink-0">
            {t("artifactDrawer.errorPrefix", { message: error })}
          </div>
        )}

        {/* Dual-Column DiffViewer */}
        <DiffViewer
          key={`${data?.projectId ?? target.projectId}:${data?.scope ?? scope}:${data?.commitRef ?? commitRef}`}
          diff={data?.diff ?? null}
          loading={loading}
        />

        {/* Slim Footer */}
        <div className="px-4 h-12 border-t border-white/[0.07] bg-[#0a0d14] flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-2 min-w-0">
            {projectPath && (
              <>
                <span
                  className="text-[11px] font-mono text-slate-500 truncate max-w-[340px]"
                  title={projectPath}
                >
                  {projectPath}
                </span>
                <CopyButton
                  text={projectPath}
                  title={t("diffDrawer.copyPathTitle")}
                />
              </>
            )}
          </div>

          <button
            type="button"
            onClick={handleQuote}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer shrink-0"
          >
            <CornerDownLeft className="w-3.5 h-3.5" />
            {t("diffDrawer.quoteProjectDiff")}
          </button>
        </div>
        </>
      )}
    </SlideDrawer>
  );
};
