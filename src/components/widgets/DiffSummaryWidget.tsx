import React from "react";
import { FileDiff, GitBranch } from "lucide-react";
import type { DiffFile } from "../../types";
import { useI18n } from "../../i18n";
import { useAppStore } from "../../store/appStore";
import type { WidgetRenderer } from "./widgetTypes";

export const DiffSummaryWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t } = useI18n();
  const projectId =
    typeof card.projectId === "string" ? card.projectId : undefined;
  const projectName =
    typeof card.projectName === "string"
      ? card.projectName
      : t("widgets.diff.title");
  const taskId = typeof card.taskId === "string" ? card.taskId : undefined;
  const taskTitle =
    typeof card.taskTitle === "string" ? card.taskTitle : undefined;
  const scope = typeof card.scope === "string" ? card.scope : "auto";
  const commitRef =
    typeof card.commitRef === "string" ? card.commitRef : null;
  const commitSubject =
    typeof card.commitSubject === "string" ? card.commitSubject : null;
  const branch = typeof card.branch === "string" ? card.branch : "";
  const filesCount =
    typeof card.filesCount === "number" ? card.filesCount : 0;
  const additions =
    typeof card.additions === "number" ? card.additions : 0;
  const deletions =
    typeof card.deletions === "number" ? card.deletions : 0;
  const files = Array.isArray(card.files) ? (card.files as DiffFile[]) : [];

  const resolvedProjectId = useAppStore(
    (s) =>
      projectId ||
      s.projects.find(
        (p) => p.name.toLowerCase() === projectName.toLowerCase()
      )?.id
  );

  const scopeLabel =
    scope === "working"
      ? t("diffDrawer.workspaceChanges")
      : scope === "last_commit"
      ? `${t("diffDrawer.latestCommitHead")}${commitRef ? ` ${commitRef}` : ""}`
      : commitRef
      ? t("diffDrawer.commitLabel", { hash: commitRef })
      : t("diffDrawer.title");

  const handleOpenDualDiff = () => {
    if (taskId && scope === "working" && !commitRef) {
      ctx.onInspectTask(taskId, "diff");
      return;
    }
    if (resolvedProjectId) {
      ctx.onOpenProjectDiff(resolvedProjectId, scope, commitRef);
      return;
    }
    if (taskId) {
      ctx.onInspectTask(taskId, "diff");
    }
  };

  return (
    <div className="rounded-xl border border-indigo-400/25 bg-[#0f1320] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-indigo-500/[0.07] flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 min-w-0 flex-wrap">
          <FileDiff className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
          <span className="text-[12px] font-semibold text-white truncate">
            {projectName}
            {taskTitle ? ` · ${taskTitle}` : ""}
          </span>
          {branch && (
            <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-violet-500/18 text-violet-300 text-[10.5px] font-mono">
              <GitBranch className="w-2.5 h-2.5" />
              {branch}
            </span>
          )}
          <span className="px-1.5 py-0.2 rounded bg-white/[0.07] text-slate-300 text-[10.5px]">
            {scopeLabel}
          </span>
        </div>

        <div className="flex items-center gap-2 shrink-0">
          <span className="text-[11px] font-mono tabular-nums text-slate-400">
            {t("widgets.diff.subtitle", {
              files: filesCount,
              additions,
              deletions,
            })}
          </span>
          {(resolvedProjectId || taskId) && (
            <button
              type="button"
              onClick={handleOpenDualDiff}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer"
            >
              <FileDiff className="w-3 h-3" />
              {t("widgets.diff.openFullDiff")}
            </button>
          )}
        </div>
      </div>

      <div className="p-2.5 space-y-1.5">
        {commitSubject && (
          <p className="text-[11.5px] text-slate-300 px-1 truncate" title={commitSubject}>
            {commitSubject}
          </p>
        )}

        {files.length === 0 ? (
          <p className="text-[11.5px] text-slate-500 px-1 py-1">
            {t("widgets.diff.noChanges")}
          </p>
        ) : (
          <div className="space-y-1">
            {files.slice(0, 6).map((f) => (
              <div
                key={f.path}
                onClick={handleOpenDualDiff}
                className="flex items-center justify-between gap-2 px-2 py-1 rounded-md bg-white/[0.02] hover:bg-white/[0.06] text-[11.5px] font-mono cursor-pointer transition-colors"
              >
                <div className="flex items-center gap-1.5 min-w-0">
                  <span
                    className={`text-[9.5px] font-bold px-1 rounded shrink-0 ${
                      f.status === "A"
                        ? "bg-emerald-500/20 text-emerald-300"
                        : f.status === "D"
                        ? "bg-rose-500/20 text-rose-300"
                        : "bg-amber-500/20 text-amber-300"
                    }`}
                  >
                    {f.status}
                  </span>
                  <span className="text-slate-300 truncate">{f.path}</span>
                </div>
                <span className="text-[10.5px] tabular-nums shrink-0">
                  <span className="text-emerald-400">+{f.additions}</span>{" "}
                  <span className="text-rose-400">-{f.deletions}</span>
                </span>
              </div>
            ))}
            {filesCount > 6 && (
              <p className="text-[11px] text-slate-500 px-2 pt-0.5">
                {t("widgets.diff.moreFiles", { count: filesCount - 6 })}
              </p>
            )}
          </div>
        )}
      </div>
    </div>
  );
};

