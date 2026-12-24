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
  RefreshCw,
  Terminal,
  X,
} from "lucide-react";
import type { GitCommitInfo, ProjectDiffResponse } from "../types";
import { api } from "../lib/api";
import { DiffViewer } from "./DiffViewer";
import { CopyButton } from "./CopyButton";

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
  onClose: () => void;
  onQuoteToMaster: (text: string) => void;
}

export const DirectDiffDrawer: React.FC<DirectDiffDrawerProps> = ({
  target,
  onClose,
  onQuoteToMaster,
}) => {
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

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        if (commitPickerOpen) {
          setCommitPickerOpen(false);
        } else {
          onClose();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, commitPickerOpen]);

  const projectName = data?.projectName || target.projectName || "项目 Diff";
  const projectPath = data?.projectPath || target.projectPath || "";
  const branch = data?.diff.branch || "";

  const handleSelectCommit = (hash: string) => {
    setCommitPickerOpen(false);
    setCustomRefInput(hash);
    void fetchDiff("commit", hash);
  };

  const handleQuote = () => {
    const scopeDesc =
      scope === "working"
        ? "当前工作区未提交改动"
        : scope === "last_commit"
        ? `最新提交 ${commitRef || "HEAD"}${data?.commitSubject ? `（${data.commitSubject}）` : ""}`
        : `提交 ${commitRef}${data?.commitSubject ? `（${data.commitSubject}）` : ""}`;
    onQuoteToMaster(`针对 @${projectName} 的${scopeDesc}：`);
    onClose();
  };

  return (
    <div
      className="fixed inset-0 z-40 flex justify-end bg-black/50"
      onClick={onClose}
    >
      <aside
        onClick={(e) => e.stopPropagation()}
        style={{ width: "min(1280px, 94vw)" }}
        className="h-full max-w-full bg-[#0d111b] border-l border-white/[0.1] shadow-[-20px_0_60px_rgba(0,0,0,0.75)] flex flex-col"
      >
        {/* Top Header */}
        <div className="px-4 py-3 border-b border-white/[0.07] bg-[#101421] flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-2 min-w-0 flex-1">
            <FileDiff className="w-4 h-4 text-indigo-400 shrink-0" />
            <span className="px-1.5 py-0.5 rounded bg-indigo-500/18 text-indigo-300 text-[11px] font-medium shrink-0">
              直出 Diff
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
                {data.diff.files.length} 文件{" "}
                <span className="text-emerald-400">
                  +{data.diff.totalAdditions}
                </span>{" "}
                <span className="text-rose-400">
                  -{data.diff.totalDeletions}
                </span>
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
              title="刷新 Diff"
              className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] text-slate-300 hover:text-white hover:bg-white/[0.08] cursor-pointer disabled:opacity-40"
            >
              <RefreshCw
                className={`w-3.5 h-3.5 ${loading ? "animate-spin" : ""}`}
              />
              刷新
            </button>
            {projectPath && (
              <>
                <button
                  type="button"
                  onClick={() => void api.openInIde(projectPath)}
                  title="在 IDE 中打开"
                  className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                >
                  <Code2 className="w-3.5 h-3.5" />
                </button>
                <button
                  type="button"
                  onClick={() => void api.openInTerminal(projectPath)}
                  title="在终端中打开"
                  className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                >
                  <Terminal className="w-3.5 h-3.5" />
                </button>
              </>
            )}
            <button
              type="button"
              onClick={onClose}
              title="关闭 (Esc)"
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
              工作区改动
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
              最新提交 HEAD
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
                    ? `Commit ${commitRef}`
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
                      placeholder="输入 commit hash 或 ref（如 HEAD~1）按回车..."
                      className="flex-1 bg-[#090c14] text-slate-100 text-[12px] font-mono px-2.5 py-1.5 rounded-lg border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
                    />
                    <button
                      type="button"
                      disabled={!customRefInput.trim()}
                      onClick={() => handleSelectCommit(customRefInput.trim())}
                      className="px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 cursor-pointer shrink-0"
                    >
                      查看
                    </button>
                  </div>

                  <div className="max-h-[280px] overflow-y-auto p-1.5 space-y-0.5">
                    {commitsLoading ? (
                      <div className="py-6 flex justify-center">
                        <Loader2 className="w-4 h-4 animate-spin text-indigo-400" />
                      </div>
                    ) : commits.length === 0 ? (
                      <p className="py-5 text-center text-[11.5px] text-slate-500">
                        暂无提交记录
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
            加载 Diff 失败：{error}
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
                <CopyButton text={projectPath} title="复制项目路径" />
              </>
            )}
          </div>

          <button
            type="button"
            onClick={handleQuote}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer shrink-0"
          >
            <CornerDownLeft className="w-3.5 h-3.5" />
            引用给总控
          </button>
        </div>
      </aside>
    </div>
  );
};
