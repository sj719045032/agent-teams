import React from "react";
import {
  Archive,
  ArchiveRestore,
  ExternalLink,
  FileDiff,
  GitPullRequest,
  Play,
  ShieldCheck,
  Square,
} from "lucide-react";
import type { Task, TaskArchivePreflight } from "../types";
import { api } from "../lib/api";
import { trackUiAction } from "../lib/uiActionTracker";
import { useI18n } from "../i18n";
import { isTaskArchived } from "../utils/status";
import type { TaskPrimaryQuickAction } from "../utils/cardQuickActions";
import { CiStatusBadge } from "./CiStatusBadge";
import { formatTaskArchiveButtonTitle } from "./ClosureSafetyBadge";
import { TaskArchiveAction } from "./SafeArchiveAction";

interface TaskPrimaryActionButtonProps {
  task: Task;
  action: TaskPrimaryQuickAction;
  preflight: TaskArchivePreflight;
  density: "compact" | "inline";
  telemetrySurface: "topbar_tasks_popover" | "inline_task_card";
  onQuickApprove: (taskId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onViewDiff: () => void;
  onArchiveTask: (taskId: string, force?: boolean) => void;
  onUnarchiveTask?: (taskId: string) => void;
}

/**
 * Single shared renderer for the 1 primary inline quick action on a task row/card
 * (`TopBarTasksPopover` at `density="compact"`, `InlineTaskCard` at `density="inline"`).
 *
 * Strictly renders AT MOST ONE interactive action button (`AGENTS.md §1.9`) so
 * TopBar task rows and conversation stream task cards never drift or crowd the row.
 */
export const TaskPrimaryActionButton: React.FC<
  TaskPrimaryActionButtonProps
> = ({
  task,
  action,
  preflight,
  density,
  telemetrySurface,
  onQuickApprove,
  onStopTask,
  onResumeTask,
  onViewDiff,
  onArchiveTask,
  onUnarchiveTask,
}) => {
  const { t } = useI18n();
  const isCompact = density === "compact";
  const testIdPrefix = isCompact ? "topbar-primary" : "inline-primary";

  switch (action) {
    case "approve":
      return (
        <button
          type="button"
          data-testid={`${testIdPrefix}-approve-${task.id}`}
          data-primary-action="approve"
          onClick={() => {
            trackUiAction("task.quick_approve", telemetrySurface);
            onQuickApprove(task.id);
          }}
          className={
            isCompact
              ? "inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded bg-amber-500/25 text-amber-100 hover:bg-amber-500/35 text-[10.5px] font-medium cursor-pointer"
              : "inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-amber-100 bg-amber-500/25 hover:bg-amber-500/35 border border-amber-400/35 transition-colors cursor-pointer"
          }
        >
          <ShieldCheck className="w-3 h-3 shrink-0" />
          <span>
            {isCompact
              ? t("topBar.tasks.approveShort")
              : t("common.actions.quickApprove")}
          </span>
        </button>
      );

    case "stop":
      return (
        <button
          type="button"
          data-testid={`${testIdPrefix}-stop-${task.id}`}
          data-primary-action="stop"
          onClick={() => {
            trackUiAction("task.stop", telemetrySurface);
            onStopTask(task.id);
          }}
          title={t("topBar.tasks.stopTitle")}
          className={
            isCompact
              ? "p-1 rounded text-rose-300 hover:bg-rose-500/20 cursor-pointer"
              : "inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-rose-300 bg-rose-500/12 hover:bg-rose-500/25 border border-rose-500/20 transition-colors cursor-pointer"
          }
        >
          <Square
            className={
              isCompact
                ? "w-3 h-3 fill-current"
                : "w-2.5 h-2.5 fill-current shrink-0"
            }
          />
          {!isCompact && <span>{t("common.actions.stop")}</span>}
        </button>
      );

    case "retry":
    case "resume": {
      const label =
        action === "retry"
          ? t("common.actions.retry")
          : t("common.actions.resume");
      return (
        <button
          type="button"
          data-testid={`${testIdPrefix}-${action}-${task.id}`}
          data-primary-action={action}
          onClick={() => {
            trackUiAction("task.resume", telemetrySurface);
            onResumeTask(task);
          }}
          title={label}
          className={
            isCompact
              ? "p-1 rounded text-sky-300 hover:bg-sky-500/20 cursor-pointer"
              : "inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-sky-100 bg-sky-500/20 hover:bg-sky-500/30 border border-sky-400/30 transition-colors cursor-pointer"
          }
        >
          <Play
            className={
              isCompact
                ? "w-3 h-3 fill-current"
                : "w-2.5 h-2.5 fill-current shrink-0"
            }
          />
          {!isCompact && <span>{label}</span>}
        </button>
      );
    }

    case "open_pr": {
      if (!task.prUrl) return null;
      return (
        <>
          {!isCompact &&
            !isTaskArchived(task) &&
            task.isolationType !== "worktree_cleaned" && (
              <CiStatusBadge taskId={task.id} compact />
            )}
          <button
            type="button"
            data-testid={`${testIdPrefix}-open-pr-${task.id}`}
            data-primary-action="open_pr"
            onClick={(e) => {
              e.stopPropagation();
              trackUiAction("task.open_pr", telemetrySurface);
              void api.openExternalUrl(task.prUrl!);
            }}
            title={t("artifactDrawer.pr.openInBrowser")}
            className={
              isCompact
                ? "inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[10.5px] font-medium text-indigo-200 bg-indigo-500/20 hover:bg-indigo-500/30 border border-indigo-400/30 cursor-pointer"
                : "inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/20 hover:bg-indigo-500/32 border border-indigo-400/35 transition-colors cursor-pointer shrink-0"
            }
          >
            <GitPullRequest className="w-3 h-3 shrink-0" />
            <span>PR</span>
            <ExternalLink className="w-2.5 h-2.5 opacity-80 shrink-0" />
          </button>
        </>
      );
    }

    case "view_diff":
      return (
        <button
          type="button"
          data-testid={`${testIdPrefix}-view-diff-${task.id}`}
          data-primary-action="view_diff"
          onClick={() => {
            trackUiAction("task.view_diff", telemetrySurface);
            onViewDiff();
          }}
          title={t("topBar.tasks.viewDiffTitle")}
          className={
            isCompact
              ? "p-1 rounded text-indigo-300 hover:bg-indigo-500/20 cursor-pointer"
              : "inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/20 hover:bg-indigo-500/30 border border-indigo-400/30 transition-colors cursor-pointer"
          }
        >
          <FileDiff
            className={isCompact ? "w-3.5 h-3.5" : "w-3 h-3 shrink-0"}
          />
          {!isCompact && <span>{t("common.actions.viewDiff")}</span>}
        </button>
      );

    case "archive":
      return (
        <TaskArchiveAction
          preflight={preflight}
          onConfirmArchive={(force) => {
            trackUiAction("task.archive", telemetrySurface);
            onArchiveTask(task.id, force);
          }}
        >
          <button
            type="button"
            data-testid={`${testIdPrefix}-archive-${task.id}`}
            data-primary-action="archive"
            title={formatTaskArchiveButtonTitle(preflight, t)}
            className={
              isCompact
                ? "inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] font-medium text-emerald-200 bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/30 transition-colors cursor-pointer"
                : "inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-emerald-200 bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/30 transition-colors cursor-pointer"
            }
          >
            <Archive className="w-3 h-3 shrink-0" />
            <span>{t("common.actions.archive")}</span>
          </button>
        </TaskArchiveAction>
      );

    case "unarchive":
      if (!onUnarchiveTask) return null;
      return (
        <button
          type="button"
          data-testid={`${testIdPrefix}-unarchive-${task.id}`}
          data-primary-action="unarchive"
          onClick={() => {
            trackUiAction("task.unarchive", telemetrySurface);
            onUnarchiveTask(task.id);
          }}
          title={t("topBar.tasks.unarchiveTitle")}
          className={
            isCompact
              ? "p-1 rounded text-slate-300 hover:text-slate-100 hover:bg-tint-strong transition-colors cursor-pointer"
              : "inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-slate-300 bg-tint hover:bg-tint-strong hover:text-slate-100 border border-line transition-colors cursor-pointer"
          }
        >
          <ArchiveRestore
            className={isCompact ? "w-3.5 h-3.5" : "w-3 h-3 shrink-0"}
          />
          {!isCompact && <span>{t("common.actions.unarchive")}</span>}
        </button>
      );

    case null:
      return null;
  }
};
