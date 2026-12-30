import React, { useMemo } from "react";
import {
  AlertTriangle,
  Archive,
  ArrowLeft,
  CheckCircle2,
  Maximize2,
  Minimize2,
  PanelRight,
  PauseCircle,
  Pencil,
  X,
  XCircle,
} from "lucide-react";
import type { Task } from "../../types";
import { getTaskStatusFlags } from "../../utils/status";
import { assessTaskArchiveSafety } from "../../utils/closureSafety";
import {
  formatTaskProjectLabel,
  isWorkspaceTask,
  useAppStore,
} from "../../store/appStore";
import { useI18n } from "../../i18n";
import { TaskClosureBadge } from "../ClosureSafetyBadge";
import { useTaskArchivePreflights } from "../../hooks/useTaskArchivePreflights";

interface TaskDrawerHeaderProps {
  task: Task;
  stacked: boolean;
  pinned: boolean;
  expanded: boolean;
  elapsed: string;
  editingTitle: boolean;
  titleDraft: string;
  savingTitle: boolean;
  titleInputRef: React.RefObject<HTMLInputElement | null>;
  onTitleDraftChange: (value: string) => void;
  onStartTitleRename: () => void;
  onCommitTitleRename: () => Promise<void>;
  onCancelTitleRename: () => void;
  onBackToTeam?: () => void;
  onOpenTeamBoard?: (teamId: string) => void;
  onTogglePin?: () => void;
  onToggleExpanded: () => void;
  onRequestClose: () => void;
}

export const TaskDrawerHeader: React.FC<TaskDrawerHeaderProps> = ({
  task,
  stacked,
  pinned,
  expanded,
  elapsed,
  editingTitle,
  titleDraft,
  savingTitle,
  titleInputRef,
  onTitleDraftChange,
  onStartTitleRename,
  onCommitTitleRename,
  onCancelTitleRename,
  onBackToTeam,
  onOpenTeamBoard,
  onTogglePin,
  onToggleExpanded,
  onRequestClose,
}) => {
  const { t } = useI18n();
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const pendingContinuations = useAppStore((s) => s.pendingContinuations);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);
  const livePreflights = useAppStore((s) => s.taskArchivePreflights);
  const singleTaskList = useMemo(() => [task], [task]);
  useTaskArchivePreflights(singleTaskList, true);
  const preflight = useMemo(
    () =>
      assessTaskArchiveSafety(task, {
        workflowRuns,
        pendingContinuations,
        pendingApprovals,
        livePreflights,
      }),
    [task, workflowRuns, pendingContinuations, pendingApprovals, livePreflights]
  );
  const { isRunning, isWaiting, isError, isDone, isStopped, isArchived } =
    getTaskStatusFlags(task);

  return (
    <div className="px-4 py-3 border-b border-line-subtle bg-card flex items-center justify-between gap-3 shrink-0">
      <div className="flex items-center gap-2 min-w-0 flex-1 overflow-hidden">
        {(onBackToTeam || (task.teamId && onOpenTeamBoard)) && (
          <button
            type="button"
            onClick={() => {
              if (stacked) {
                onRequestClose();
              } else if (onBackToTeam) {
                onBackToTeam();
              } else if (task.teamId && onOpenTeamBoard) {
                onOpenTeamBoard(task.teamId);
              }
            }}
            title={t("team.backToBoard")}
            className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] font-medium bg-violet-500/15 hover:bg-violet-500/28 border border-violet-400/30 text-violet-200 transition-colors cursor-pointer shrink-0"
          >
            <ArrowLeft className="w-3.5 h-3.5" />
            <span>{t("team.backToBoard")}</span>
          </button>
        )}
        {isRunning && (
          <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0" />
        )}
        {isWaiting && (
          <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0" />
        )}
        {isError && <XCircle className="w-4 h-4 text-rose-400 shrink-0" />}
        {isDone && (
          <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0" />
        )}
        {isStopped && (
          <PauseCircle className="w-4 h-4 text-slate-400 shrink-0" />
        )}
        {isArchived && (
          <Archive className="w-4 h-4 text-slate-500 shrink-0" />
        )}

        <span
          className={`px-1.5 py-0.5 rounded text-[11px] font-medium shrink-0 ${
            isWorkspaceTask(task)
              ? "bg-teal-500/16 text-teal-300"
              : "bg-indigo-500/18 text-indigo-300"
          }`}
        >
          {formatTaskProjectLabel(task, t("common.generalWorkspace"))}
        </span>

        {editingTitle ? (
          <input
            ref={titleInputRef}
            type="text"
            value={titleDraft}
            maxLength={120}
            disabled={savingTitle}
            placeholder={t("artifactDrawer.renameTitlePlaceholder")}
            onChange={(e) => onTitleDraftChange(e.target.value)}
            onBlur={() => void onCommitTitleRename()}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing) return;
              if (e.key === "Enter") {
                e.preventDefault();
                e.stopPropagation();
                void onCommitTitleRename();
              } else if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                onCancelTitleRename();
              }
            }}
            className="flex-1 min-w-0 px-2 py-0.5 rounded-md bg-field border border-indigo-400/55 text-[13.5px] font-semibold text-slate-100 placeholder:text-slate-500 focus:outline-none focus:ring-2 focus:ring-indigo-500/25"
          />
        ) : (
          <div
            className="group/title flex items-center gap-1.5 min-w-0 flex-1"
            onDoubleClick={onStartTitleRename}
          >
            <h3
              className="text-[13.5px] font-semibold text-slate-100 truncate min-w-0 cursor-text"
              title={`${task.title} · ${t("artifactDrawer.renameTitleHint")}`}
            >
              {task.title}
            </h3>
            <button
              type="button"
              onClick={onStartTitleRename}
              disabled={savingTitle}
              title={t("artifactDrawer.renameTitleHint")}
              className="p-1 rounded-md text-slate-500 hover:text-slate-200 hover:bg-tint opacity-0 group-hover/title:opacity-100 focus:opacity-100 transition-all cursor-pointer shrink-0 disabled:opacity-35"
            >
              <Pencil className="w-3 h-3" />
            </button>
            <TaskClosureBadge preflight={preflight} compact />
          </div>
        )}
      </div>

      <div className="flex items-center gap-1.5 shrink-0">
        <span className="text-[11px] text-slate-500 font-mono tabular-nums mr-1 shrink-0">
          {elapsed}
        </span>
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
                : "bg-tint text-slate-300 hover:text-slate-100 hover:bg-tint-strong border-line"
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
        {!pinned && (
          <button
            onClick={onToggleExpanded}
            title={
              expanded
                ? t("artifactDrawer.restoreWidth")
                : t("artifactDrawer.expandWidth")
            }
            className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
          >
            {expanded ? (
              <Minimize2 className="w-3.5 h-3.5" />
            ) : (
              <Maximize2 className="w-3.5 h-3.5" />
            )}
          </button>
        )}
        <button
          onClick={onRequestClose}
          title={t("common.actions.closeEsc")}
          className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
        >
          <X className="w-4 h-4" />
        </button>
      </div>
    </div>
  );
};
