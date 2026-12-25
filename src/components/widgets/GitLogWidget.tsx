import React from "react";
import { FileDiff, GitBranch, GitCommitHorizontal, History } from "lucide-react";
import type { GitCommitInfo } from "../../types";
import { useI18n } from "../../i18n";
import { useAppStore } from "../../store/appStore";
import type { WidgetRenderer } from "./widgetTypes";

export const GitLogWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t, locale } = useI18n();
  const projectId =
    typeof card.projectId === "string" ? card.projectId : "";
  const projectName =
    typeof card.projectName === "string"
      ? card.projectName
      : t("widgets.gitLog.title");
  const branch = typeof card.branch === "string" ? card.branch : "";
  const dirtyFilesCount =
    typeof card.dirtyFilesCount === "number" ? card.dirtyFilesCount : 0;
  const commits = Array.isArray(card.commits)
    ? (card.commits as GitCommitInfo[])
    : [];

  const resolvedProjectId = useAppStore(
    (s) =>
      projectId ||
      s.projects.find(
        (p) => p.name.toLowerCase() === projectName.toLowerCase()
      )?.id ||
      ""
  );

  return (
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 min-w-0">
          <History className="w-3.5 h-3.5 text-violet-400 shrink-0" />
          <span className="text-[12px] font-medium text-slate-200 truncate">
            {t("widgets.gitLog.subtitle", {
              project: projectName,
              count: commits.length,
            })}
          </span>
          {branch && (
            <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-violet-500/18 text-violet-300 text-[10.5px] font-mono">
              <GitBranch className="w-2.5 h-2.5" />
              {branch}
            </span>
          )}
        </div>

        <div className="flex items-center gap-1.5 shrink-0">
          {dirtyFilesCount > 0 ? (
            <button
              type="button"
              onClick={() => {
                if (resolvedProjectId) {
                  ctx.onOpenProjectDiff(resolvedProjectId, "working");
                }
              }}
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-amber-200 bg-amber-500/18 hover:bg-amber-500/28 border border-amber-400/30 cursor-pointer"
            >
              <FileDiff className="w-3 h-3" />
              {locale === "en-US"
                ? `${dirtyFilesCount} uncommitted`
                : `${dirtyFilesCount} 处未提交改动`}
            </button>
          ) : (
            <span className="text-[11px] text-emerald-400/80">
              {locale === "en-US" ? "Clean workspace" : "工作区干净"}
            </span>
          )}
        </div>
      </div>

      <div className="p-2 space-y-1">
        {commits.length === 0 ? (
          <p className="py-4 text-center text-[12px] text-slate-500">
            {t("widgets.gitLog.empty")}
          </p>
        ) : (
          commits.map((c) => (
            <button
              key={c.hash}
              type="button"
              onClick={() => {
                if (resolvedProjectId) {
                  ctx.onOpenProjectDiff(resolvedProjectId, "commit", c.hash);
                }
              }}
              className="w-full text-left flex items-center justify-between gap-2.5 px-2.5 py-1.5 rounded-lg bg-white/[0.02] hover:bg-indigo-500/15 border border-transparent hover:border-indigo-400/30 transition-colors cursor-pointer group"
            >
              <div className="flex items-center gap-2 min-w-0 flex-1">
                <GitCommitHorizontal className="w-3.5 h-3.5 text-slate-500 group-hover:text-indigo-300 shrink-0" />
                <span className="font-mono text-[11px] text-indigo-300 shrink-0">
                  {c.shortHash}
                </span>
                <span className="text-[12px] text-slate-200 truncate">
                  {c.subject}
                </span>
              </div>
              <div className="flex items-center gap-2 text-[10.5px] text-slate-500 shrink-0">
                <span className="hidden sm:inline max-w-[90px] truncate">
                  {c.author}
                </span>
                <span className="tabular-nums">{c.relativeTime}</span>
                <span className="text-indigo-300 opacity-0 group-hover:opacity-100 transition-opacity font-medium">
                  {t("widgets.gitLog.viewCommitDiff")} →
                </span>
              </div>
            </button>
          ))
        )}
      </div>
    </div>
  );
};

