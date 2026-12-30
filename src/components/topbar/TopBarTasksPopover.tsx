import React, { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  CheckCircle2,
  ChevronDown,
  Code2,
  CornerDownLeft,
  ExternalLink,
  FileDiff,
  GitMerge,
  GitPullRequest,
  PauseCircle,
  Play,
  Radar,
  RefreshCw,
  Search,
  ShieldAlert,
  ShieldCheck,
  Square,
  Trash2,
  XCircle,
} from "lucide-react";
import type { Task } from "../../types";
import { api } from "../../lib/api";
import { trackUiAction } from "../../lib/uiActionTracker";
import { formatDuration } from "../../lib/format";
import {
  getTaskSortRank,
  getTaskStatusFlags,
  isTaskArchived,
  isTaskDone,
  isTaskUnarchived,
} from "../../utils/status";
import {
  assessTaskArchiveSafety,
  partitionBatchArchiveCandidates,
} from "../../utils/closureSafety";
import { resolveTaskCardCapabilities } from "../../utils/cardQuickActions";
import { useI18n } from "../../i18n";
import { ONBOARDING_TARGETS } from "../onboarding";
import { ConfirmPopover } from "../ConfirmPopover";
import {
  TaskClosureBadge,
  formatTaskArchiveButtonTitle,
} from "../ClosureSafetyBadge";
import { TaskArchiveAction } from "../SafeArchiveAction";
import {
  RowOverflowMenu,
  type RowOverflowMenuItem,
} from "../RowOverflowMenu";
import { useTaskArchivePreflights } from "../../hooks/useTaskArchivePreflights";
import type { ArtifactTab } from "../TaskArtifactDrawer";
import { ProviderBadge } from "../ProviderBadge";
import { RunLocationBadge } from "../RunLocationBadge";
import { StepActivityText } from "../StepActivityText";
import {
  appStoreActions,
  formatTaskProjectLabel,
  isWorkspaceTask,
  selectLatestVerification,
  useAppStore,
} from "../../store/appStore";

interface TopBarTasksPopoverProps {
  standaloneTasks: Task[];
  runningCount: number;
  attentionCount: number;
  compact: boolean;
  isOpen: boolean;
  onToggle: () => void;
  onClose: () => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onRunTaskVerification?: (taskId: string) => Promise<void> | void;
  onArchiveTask: (taskId: string, force?: boolean) => void;
  onArchiveAllDone: (doneTasks: Task[]) => void;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
}

export const TopBarTasksPopover: React.FC<TopBarTasksPopoverProps> = ({
  standaloneTasks,
  runningCount,
  attentionCount,
  compact,
  isOpen,
  onToggle,
  onClose,
  onInspectTask,
  onStopTask,
  onResumeTask,
  onQuickApprove,
  onQuickMerge,
  onRunTaskVerification,
  onArchiveTask,
  onArchiveAllDone,
  onUnarchiveTask,
  onDeleteTask,
  onQuoteTaskToMaster,
}) => {
  const { t, formatRelativeTime } = useI18n();
  const projects = useAppStore((s) => s.projects);
  const verificationsByTask = useAppStore((s) => s.verificationsByTask);
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const pendingContinuations = useAppStore((s) => s.pendingContinuations);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);
  const livePreflights = useAppStore((s) => s.taskArchivePreflights);
  const [taskFilter, setTaskFilter] = useState<"active" | "archived">("active");
  const [taskSearch, setTaskSearch] = useState("");
  const [nowTs, setNowTs] = useState(() => Date.now());
  const [verifyingTaskId, setVerifyingTaskId] = useState<string | null>(null);

  const projectById = useMemo(() => {
    const map = new Map<string, (typeof projects)[number]>();
    for (const p of projects) map.set(p.id, p);
    return map;
  }, [projects]);

  const safetyCtx = useMemo(
    () => ({
      workflowRuns,
      pendingContinuations,
      pendingApprovals,
      livePreflights,
    }),
    [workflowRuns, pendingContinuations, pendingApprovals, livePreflights]
  );

  useEffect(() => {
    if (!isOpen || runningCount === 0) return;
    const timer = setInterval(() => setNowTs(Date.now()), 5000);
    return () => clearInterval(timer);
  }, [isOpen, runningCount]);

  const activeTasks = useMemo(
    () => standaloneTasks.filter(isTaskUnarchived),
    [standaloneTasks]
  );
  const archivedTasks = useMemo(
    () => standaloneTasks.filter(isTaskArchived),
    [standaloneTasks]
  );
  const doneTasks = useMemo(
    () => activeTasks.filter(isTaskDone),
    [activeTasks]
  );
  useTaskArchivePreflights(activeTasks, isOpen);
  const doneBatchPartition = useMemo(
    () => partitionBatchArchiveCandidates(doneTasks, safetyCtx),
    [doneTasks, safetyCtx]
  );
  const skippedDoneCount =
    doneBatchPartition.protectedSkipped.length +
    doneBatchPartition.unmergedSkipped.length;

  const visibleTasks = useMemo(() => {
    const base = taskFilter === "active" ? activeTasks : archivedTasks;
    const q = taskSearch.trim().toLowerCase();
    const filtered = q
      ? base.filter(
          (item) =>
            item.title.toLowerCase().includes(q) ||
            item.projectName.toLowerCase().includes(q) ||
            item.latestStepText.toLowerCase().includes(q) ||
            (item.branchName ?? "").toLowerCase().includes(q) ||
            item.workdir.toLowerCase().includes(q)
        )
      : base;
    return [...filtered].sort((a, b) => {
      const d = getTaskSortRank(a) - getTaskSortRank(b);
      return d !== 0 ? d : b.lastActivityAt - a.lastActivityAt;
    });
  }, [activeTasks, archivedTasks, taskFilter, taskSearch]);

  return (
    <div
      className="relative"
      data-onboarding-target={ONBOARDING_TARGETS.TOPBAR_TASKS}
    >
      <button
        type="button"
        onClick={onToggle}
        className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer ${
          isOpen
            ? "bg-indigo-500/20 text-indigo-100 border-indigo-400/40"
            : attentionCount > 0
            ? "bg-amber-500/12 text-amber-200 border-amber-400/35 hover:bg-amber-500/20"
            : runningCount > 0
            ? "bg-sky-500/10 text-sky-200 border-sky-400/30 hover:bg-sky-500/18"
            : "bg-tint text-slate-300 border-line hover:bg-tint-strong"
        }`}
      >
        {attentionCount > 0 ? (
          <AlertTriangle className="w-3 h-3 text-amber-400 shrink-0" />
        ) : runningCount > 0 ? (
          <span className="w-1.5 h-1.5 rounded-full bg-sky-400 status-pulse shrink-0" />
        ) : (
          <Radar className="w-3 h-3 text-slate-400 shrink-0" />
        )}

        <span className="tabular-nums">
          {compact
            ? attentionCount > 0
              ? t("topBar.tasks.attention", { count: attentionCount })
              : runningCount > 0
              ? t("topBar.tasks.runningCompact", { count: runningCount })
              : `${activeTasks.length}`
            : attentionCount > 0 && runningCount > 0
            ? t("topBar.tasks.runningAndAttention", {
                running: runningCount,
                attention: attentionCount,
              })
            : attentionCount > 0
            ? t("topBar.tasks.attention", { count: attentionCount })
            : runningCount > 0
            ? t("topBar.tasks.running", { count: runningCount })
            : activeTasks.length > 0
            ? t("topBar.tasks.count", { count: activeTasks.length })
            : t("topBar.tasks.idle")}
        </span>
        <ChevronDown
          className={`w-3 h-3 opacity-70 transition-transform ${
            isOpen ? "rotate-180" : ""
          }`}
        />
      </button>

      {isOpen && (
        <div className="absolute left-0 top-full mt-2 w-[450px] max-w-[92vw] rounded-2xl bg-card border border-line-strong shadow-[0_20px_60px_rgba(0,0,0,0.75)] overflow-hidden z-50">
          {/* Popover Header */}
          <div className="px-3.5 py-2.5 border-b border-line-subtle flex items-center justify-between gap-2 bg-card-header">
            <div className="flex items-center gap-1">
              <button
                type="button"
                onClick={() => setTaskFilter("active")}
                className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                  taskFilter === "active"
                    ? "bg-indigo-500/25 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200"
                }`}
              >
                {t("topBar.tasks.tabActive", { count: activeTasks.length })}
              </button>
              <button
                type="button"
                onClick={() => setTaskFilter("archived")}
                className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                  taskFilter === "archived"
                    ? "bg-indigo-500/25 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200"
                }`}
              >
                {t("topBar.tasks.tabArchived", { count: archivedTasks.length })}
              </button>
            </div>

            <div className="flex items-center gap-1.5">
              {taskFilter === "active" && doneTasks.length > 0 && (
                <button
                  type="button"
                  data-testid="topbar-archive-all-done-btn"
                  onClick={() => onArchiveAllDone(doneTasks)}
                  title={
                    doneBatchPartition.safeToArchive.length === 0
                      ? t("archiveSafety.batchTaskProtectedHint")
                      : undefined
                  }
                  className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] cursor-pointer transition-colors ${
                    doneBatchPartition.safeToArchive.length === 0
                      ? "text-amber-300/90 hover:text-amber-200 hover:bg-amber-500/15"
                      : "text-slate-400 hover:text-slate-100 hover:bg-tint"
                  }`}
                >
                  {doneBatchPartition.safeToArchive.length === 0 ? (
                    <ShieldAlert className="w-3 h-3 shrink-0" />
                  ) : (
                    <Archive className="w-3 h-3 shrink-0" />
                  )}
                  <span>
                    {skippedDoneCount > 0
                      ? t("archiveSafety.batchTaskBtnWithSkipped", {
                          safe: doneBatchPartition.safeToArchive.length,
                          skipped: skippedDoneCount,
                        })
                      : t("topBar.tasks.archiveAllDone")}
                  </span>
                </button>
              )}
            </div>
          </div>

          {/* Optional Search */}
          {(activeTasks.length > 5 || archivedTasks.length > 5) && (
            <div className="px-3 py-2 border-b border-line-subtle bg-panel">
              <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-tint border border-line-subtle">
                <Search className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                <input
                  value={taskSearch}
                  onChange={(e) => setTaskSearch(e.target.value)}
                  placeholder={t("topBar.tasks.searchPlaceholder")}
                  className="w-full bg-transparent text-[12px] text-slate-200 placeholder:text-slate-500 focus:outline-none"
                />
              </div>
            </div>
          )}

          {/* Task List */}
          <div className="max-h-[420px] overflow-y-auto p-2 space-y-1">
            {visibleTasks.length === 0 ? (
              <div className="py-10 text-center text-[12px] text-slate-500">
                {taskFilter === "active"
                  ? t("topBar.tasks.emptyActive")
                  : t("topBar.tasks.emptyArchived")}
              </div>
            ) : (
              visibleTasks.map((task) => {
                const {
                  isRunning: isRun,
                  isWaiting: isWait,
                  isError: isErr,
                  isDone,
                  isStopped: isStop,
                  isArchived: isArch,
                } = getTaskStatusFlags(task);
                const caps = resolveTaskCardCapabilities(task, {
                  project: projectById.get(task.projectId) ?? null,
                  latestVerification: selectLatestVerification(
                    verificationsByTask,
                    task.id
                  ),
                });
                const hasDiff = caps.hasDiff;
                const preflight = assessTaskArchiveSafety(task, safetyCtx);

                const overflowItems: RowOverflowMenuItem[] = [];
                if (caps.canRunVerify && onRunTaskVerification) {
                  overflowItems.push({
                    id: "task.verify",
                    label: t("masterChat.inlineCard.verifyNow"),
                    title: t("masterChat.inlineCard.verifyNowTitle"),
                    icon: <RefreshCw className="w-3.5 h-3.5 text-amber-300" />,
                    loading: verifyingTaskId === task.id,
                    testId: `topbar-verify-task-${task.id}`,
                    onSelect: async () => {
                      setVerifyingTaskId(task.id);
                      try {
                        await onRunTaskVerification(task.id);
                      } finally {
                        setVerifyingTaskId((cur) =>
                          cur === task.id ? null : cur
                        );
                      }
                    },
                  });
                }
                if (caps.canQuickMerge) {
                  overflowItems.push({
                    id: "task.merge",
                    render: ({ closeMenu, itemClassName, trackClick }) => (
                      <ConfirmPopover
                        title={t("topBar.tasks.mergeTitle")}
                        description={t(
                          "masterChat.inlineCard.mergeConfirmDesc"
                        )}
                        okText={t("common.actions.confirm")}
                        cancelText={t("common.actions.cancel")}
                        onConfirm={() => {
                          trackClick("task.merge");
                          closeMenu();
                          void onQuickMerge(task.id);
                        }}
                      >
                        <button
                          type="button"
                          role="menuitem"
                          className={itemClassName}
                        >
                          <GitMerge className="w-3.5 h-3.5 shrink-0 text-emerald-400" />
                          <span className="truncate">
                            {t("masterChat.inlineCard.merge")}
                          </span>
                        </button>
                      </ConfirmPopover>
                    ),
                  });
                }
                if (caps.canOpenIde) {
                  overflowItems.push({
                    id: "task.open_ide",
                    label: t("common.actions.openInIde"),
                    icon: <Code2 className="w-3.5 h-3.5 text-slate-400" />,
                    testId: `topbar-ide-task-${task.id}`,
                    onSelect: () => {
                      void api.openInIde(task.workdir).catch((err) => {
                        appStoreActions.pushToast({
                          type: "error",
                          text: String(err),
                        });
                      });
                    },
                  });
                }
                overflowItems.push({
                  id: "task.quote_to_master",
                  label: t("common.actions.quoteToMaster"),
                  icon: (
                    <CornerDownLeft className="w-3.5 h-3.5 text-indigo-300" />
                  ),
                  onSelect: () => {
                    onClose();
                    onQuoteTaskToMaster(task);
                  },
                });
                if (isArch) {
                  overflowItems.push({
                    id: "task.unarchive",
                    dividerBefore: true,
                    label: t("common.actions.unarchive"),
                    title: t("topBar.tasks.unarchiveTitle"),
                    icon: (
                      <ArchiveRestore className="w-3.5 h-3.5 text-slate-400" />
                    ),
                    onSelect: () => onUnarchiveTask(task.id),
                  });
                  overflowItems.push({
                    id: "task.delete_permanent",
                    render: ({ closeMenu, dangerItemClassName, trackClick }) => (
                      <ConfirmPopover
                        title={t("common.confirm.deleteTaskPermanent")}
                        okText={t("common.actions.delete")}
                        cancelText={t("common.actions.cancel")}
                        danger
                        onConfirm={() => {
                          trackClick("task.delete_permanent");
                          closeMenu();
                          onDeleteTask(task.id);
                        }}
                      >
                        <button
                          type="button"
                          role="menuitem"
                          title={t("topBar.tasks.deletePermanentTitle")}
                          className={dangerItemClassName}
                        >
                          <Trash2 className="w-3.5 h-3.5 shrink-0" />
                          <span className="truncate">
                            {t("common.actions.delete")}
                          </span>
                        </button>
                      </ConfirmPopover>
                    ),
                  });
                } else if (!isRun) {
                  overflowItems.push({
                    id: "task.archive",
                    dividerBefore: true,
                    render: ({ closeMenu, itemClassName, trackClick }) => (
                      <TaskArchiveAction
                        preflight={preflight}
                        onConfirmArchive={(force) => {
                          trackClick("task.archive");
                          closeMenu();
                          onArchiveTask(task.id, force);
                        }}
                      >
                        <button
                          type="button"
                          role="menuitem"
                          data-testid={`topbar-archive-task-${task.id}`}
                          title={formatTaskArchiveButtonTitle(preflight, t)}
                          className={itemClassName}
                        >
                          <Archive
                            className={`w-3.5 h-3.5 shrink-0 ${
                              preflight.requiresConfirmation
                                ? "text-amber-400"
                                : "text-slate-400"
                            }`}
                          />
                          <span className="truncate">
                            {t("common.actions.archive")}
                          </span>
                        </button>
                      </TaskArchiveAction>
                    ),
                  });
                }

                return (
                  <div
                    key={task.id}
                    onClick={() => {
                      trackUiAction("task.inspect_row", "topbar_tasks_popover");
                      onClose();
                      onInspectTask(task.id);
                    }}
                    className={`group rounded-xl px-3 py-2 border transition-colors cursor-pointer ${
                      isWait
                        ? "bg-amber-500/[0.07] border-amber-400/30 hover:border-amber-400/50"
                        : isErr
                        ? "bg-rose-500/[0.06] border-rose-500/25 hover:border-rose-400/45"
                        : isRun
                        ? "bg-sky-500/[0.05] border-sky-400/25 hover:border-sky-400/45"
                        : "bg-tint-subtle border-line-subtle hover:bg-tint hover:border-line-strong"
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-1.5 min-w-0 flex-1">
                        {isRun && (
                          <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0" />
                        )}
                        {isWait && (
                          <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0" />
                        )}
                        {isErr && (
                          <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
                        )}
                        {isDone && (
                          <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                        )}
                        {isStop && (
                          <PauseCircle className="w-3.5 h-3.5 text-slate-400 shrink-0" />
                        )}
                        {isArch && (
                          <Archive className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                        )}
                        <span className="text-[12.5px] font-medium text-slate-100 truncate">
                          {task.title}
                        </span>
                        <TaskClosureBadge preflight={preflight} compact />
                      </div>

                      <span className="text-[10.5px] text-slate-500 tabular-nums shrink-0">
                        {isRun
                          ? formatDuration(task.createdAt, nowTs)
                          : formatRelativeTime(task.lastActivityAt)}
                      </span>
                    </div>

                    <div className="mt-1 flex items-center justify-between gap-2">
                      <div className="flex items-center gap-1.5 min-w-0 flex-wrap text-[11px]">
                        <span
                          className={`font-medium shrink-0 ${
                            isWorkspaceTask(task)
                              ? "text-teal-300/90"
                              : "text-indigo-300/90"
                          }`}
                        >
                          {formatTaskProjectLabel(
                            task,
                            t("common.generalWorkspace")
                          )}
                        </span>
                        <ProviderBadge provider={task.provider} />
                        <RunLocationBadge
                          task={task}
                          compact
                          branchMaxWidthClass="max-w-[96px]"
                        />
                        {hasDiff && (
                          <span className="font-mono text-[10.5px] shrink-0">
                            <span className="text-emerald-400">
                              +{task.diffAdditions}
                            </span>{" "}
                            <span className="text-rose-400">
                              -{task.diffDeletions}
                            </span>
                          </span>
                        )}
                      </div>

                      {/* Primary Action + Overflow Menu */}
                      <div
                        className="flex items-center gap-1 shrink-0"
                        onClick={(e) => e.stopPropagation()}
                      >
                        {isWait && (
                          <button
                            type="button"
                            onClick={() => {
                              trackUiAction(
                                "task.quick_approve",
                                "topbar_tasks_popover"
                              );
                              onQuickApprove(task.id);
                            }}
                            className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded bg-amber-500/25 text-amber-100 hover:bg-amber-500/35 text-[10.5px] font-medium cursor-pointer"
                          >
                            <ShieldCheck className="w-3 h-3" />
                            {t("topBar.tasks.approveShort")}
                          </button>
                        )}
                        {isRun && (
                          <button
                            type="button"
                            onClick={() => {
                              trackUiAction("task.stop", "topbar_tasks_popover");
                              onStopTask(task.id);
                            }}
                            title={t("topBar.tasks.stopTitle")}
                            className="p-1 rounded text-rose-300 hover:bg-rose-500/20 cursor-pointer"
                          >
                            <Square className="w-3 h-3 fill-current" />
                          </button>
                        )}
                        {(isStop || isErr) && (
                          <button
                            type="button"
                            onClick={() => {
                              trackUiAction(
                                "task.resume",
                                "topbar_tasks_popover"
                              );
                              onResumeTask(task);
                            }}
                            title={
                              isErr
                                ? t("common.actions.retry")
                                : t("common.actions.resume")
                            }
                            className="p-1 rounded text-sky-300 hover:bg-sky-500/20 cursor-pointer"
                          >
                            <Play className="w-3 h-3 fill-current" />
                          </button>
                        )}
                        {caps.canOpenPr && task.prUrl && (
                          <button
                            type="button"
                            onClick={() => {
                              trackUiAction(
                                "task.open_pr",
                                "topbar_tasks_popover"
                              );
                              void api.openExternalUrl(task.prUrl!);
                            }}
                            title={t("artifactDrawer.pr.openInBrowser")}
                            className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[10.5px] font-medium text-indigo-200 bg-indigo-500/20 hover:bg-indigo-500/30 border border-indigo-400/30 cursor-pointer"
                          >
                            <GitPullRequest className="w-3 h-3" />
                            <span>PR</span>
                            <ExternalLink className="w-2.5 h-2.5 opacity-80" />
                          </button>
                        )}
                        {isDone && hasDiff && (
                          <button
                            type="button"
                            onClick={() => {
                              trackUiAction(
                                "task.view_diff",
                                "topbar_tasks_popover"
                              );
                              onClose();
                              onInspectTask(task.id, "diff");
                            }}
                            title={t("topBar.tasks.viewDiffTitle")}
                            className="p-1 rounded text-indigo-300 hover:bg-indigo-500/20 cursor-pointer"
                          >
                            <FileDiff className="w-3.5 h-3.5" />
                          </button>
                        )}
                        <RowOverflowMenu
                          items={overflowItems}
                          testId={`topbar-task-overflow-${task.id}`}
                          title={t("artifactDrawer.git.moreActions")}
                          telemetrySurface="topbar_tasks_popover"
                        />
                      </div>
                    </div>

                    {(isRun || isWait || isErr) && (
                      <div className="mt-1 pl-3.5 text-[11px] text-slate-400 flex items-center min-w-0">
                        <StepActivityText
                          text={
                            isErr
                              ? task.errorMessage || task.latestStepText
                              : isWait
                              ? task.waitingReason || task.latestStepText
                              : task.latestStepText
                          }
                          kind={
                            isErr || isWait ? "step" : task.latestStepKind
                          }
                          iconClassName="w-3 h-3 text-indigo-300/80 shrink-0"
                        />
                      </div>
                    )}
                  </div>
                );
              })
            )}
          </div>
        </div>
      )}
    </div>
  );
};
