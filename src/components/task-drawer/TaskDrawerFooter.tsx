import React, { useMemo } from "react";
import {
  Archive,
  ArchiveRestore,
  CornerDownLeft,
  GitMerge,
  Loader2,
  Trash2,
} from "lucide-react";
import type { Task } from "../../types";
import { useI18n } from "../../i18n";
import { useAppStore } from "../../store/appStore";
import { assessTaskArchiveSafety } from "../../utils/closureSafety";
import { CopyButton } from "../CopyButton";
import { ConfirmPopover } from "../ConfirmPopover";
import { formatTaskArchiveButtonTitle } from "../ClosureSafetyBadge";
import { TaskArchiveAction } from "../SafeArchiveAction";
import type { ArtifactTab } from "./taskDrawerUtils";

interface TaskDrawerFooterProps {
  task: Task;
  tab: ArtifactTab;
  isRunning: boolean;
  isArchived: boolean;
  canMerge: boolean;
  delivering: boolean;
  cleaning: boolean;
  onAtomicMergeAndCleanup: () => Promise<void>;
  onCleanupWorktree: () => Promise<void>;
  onArchiveTask: (
    taskId: string,
    force?: boolean
  ) => void | boolean | Promise<boolean | void>;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteToMaster: (task: Task, hint?: string) => void;
  onClose: () => void;
}

export const TaskDrawerFooter: React.FC<TaskDrawerFooterProps> = ({
  task,
  tab,
  isRunning,
  isArchived,
  canMerge,
  delivering,
  cleaning,
  onAtomicMergeAndCleanup,
  onCleanupWorktree,
  onArchiveTask,
  onUnarchiveTask,
  onDeleteTask,
  onQuoteToMaster,
  onClose,
}) => {
  const { t } = useI18n();
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const pendingContinuations = useAppStore((s) => s.pendingContinuations);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);
  const livePreflights = useAppStore((s) => s.taskArchivePreflights);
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

  return (
    <div className="px-4 h-11 border-t border-line-subtle bg-field flex items-center justify-between gap-3 shrink-0">
      <div className="flex items-center gap-2 min-w-0">
        <span
          className="text-[11px] font-mono text-slate-500 truncate max-w-[260px]"
          title={task.workdir}
        >
          {task.workdir}
        </span>
        <CopyButton
          text={task.workdir}
          title={t("artifactDrawer.copyWorkdir")}
        />
      </div>

      <div className="flex items-center gap-1.5 shrink-0">
        {canMerge && !isArchived && (
          <ConfirmPopover
            title={t("delivery.mergeAndCleanupTitle")}
            description={t("delivery.mergeAndCleanupDesc")}
            okText={t("delivery.mergeAndCleanupBtn")}
            cancelText={t("common.actions.cancel")}
            disabled={delivering}
            onConfirm={onAtomicMergeAndCleanup}
          >
            <button
              type="button"
              data-testid="atomic-merge-cleanup-btn"
              disabled={delivering}
              className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-white bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 shadow-[0_2px_10px_rgba(16,185,129,0.25)] transition-colors cursor-pointer"
            >
              {delivering ? (
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
              ) : (
                <GitMerge className="w-3.5 h-3.5" />
              )}
              <span>
                {delivering
                  ? t("delivery.deliveringBtn")
                  : t("delivery.mergeAndCleanupBtn")}
              </span>
            </button>
          </ConfirmPopover>
        )}

        {task.isolationType === "worktree" && !isRunning && (
          <ConfirmPopover
            title={t("common.confirm.cleanupWorktreeTitle")}
            description={t("common.confirm.cleanupWorktreeDesc")}
            okText={t("common.confirm.cleanupWorktreeOk")}
            cancelText={t("common.actions.cancel")}
            danger
            onConfirm={onCleanupWorktree}
          >
            <button
              disabled={cleaning}
              className="px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-400 hover:text-amber-200 hover:bg-tint cursor-pointer"
            >
              {t("common.actions.cleanupWorktree")}
            </button>
          </ConfirmPopover>
        )}

        {isArchived ? (
          <button
            onClick={() => onUnarchiveTask(task.id)}
            className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-300 hover:bg-tint cursor-pointer"
          >
            <ArchiveRestore className="w-3.5 h-3.5" />
            {t("common.actions.unarchive")}
          </button>
        ) : !isRunning ? (
          <TaskArchiveAction
            preflight={preflight}
            onConfirmArchive={async (force) => {
              const archived = await onArchiveTask(task.id, force);
              if (archived !== false) {
                onClose();
              }
              return archived;
            }}
          >
            <button
              type="button"
              data-testid="drawer-archive-task-btn"
              title={formatTaskArchiveButtonTitle(preflight, t)}
              className={`inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] cursor-pointer ${
                preflight.requiresConfirmation
                  ? "text-amber-300/90 hover:text-amber-200 hover:bg-amber-500/15"
                  : preflight.safeForBatchArchive
                  ? "text-emerald-300/90 hover:text-emerald-200 hover:bg-emerald-500/15"
                  : "text-slate-400 hover:text-slate-100 hover:bg-tint"
              }`}
            >
              <Archive className="w-3.5 h-3.5" />
              {t("common.actions.archive")}
            </button>
          </TaskArchiveAction>
        ) : null}

        <ConfirmPopover
          title={t("common.confirm.deleteTaskTitle")}
          description={t("common.confirm.deleteTaskDesc")}
          okText={t("common.actions.delete")}
          cancelText={t("common.actions.cancel")}
          danger
          onConfirm={() => {
            onDeleteTask(task.id);
            onClose();
          }}
        >
          <button
            title={t("artifactDrawer.deleteTaskTitle")}
            className="p-1.5 rounded-lg text-slate-500 hover:text-rose-300 hover:bg-rose-500/10 cursor-pointer"
          >
            <Trash2 className="w-3.5 h-3.5" />
          </button>
        </ConfirmPopover>

        <button
          onClick={() => {
            onQuoteToMaster(
              task,
              tab === "diff" ? t("artifactDrawer.quoteDiffHint") : undefined
            );
            onClose();
          }}
          className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/14 hover:bg-indigo-500/24 border border-indigo-400/25 transition-colors cursor-pointer"
        >
          <CornerDownLeft className="w-3.5 h-3.5" />
          {t("artifactDrawer.quoteToMaster")}
        </button>
      </div>
    </div>
  );
};
