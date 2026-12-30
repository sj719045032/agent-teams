import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  CheckCircle2,
  Clock,
  Code2,
  CornerDownLeft,
  ExternalLink,
  Eye,
  FileDiff,
  GitMerge,
  GitPullRequest,
  Loader2,
  PauseCircle,
  Play,
  RefreshCw,
  ShieldCheck,
  Square,
  Users,
  XCircle,
} from "lucide-react";
import type { Task } from "../types";
import { api } from "../lib/api";
import { useI18n } from "../i18n";
import {
  appStoreActions,
  formatTaskProjectLabel,
  isWorkspaceTask,
  selectLatestVerification,
  useAppStore,
} from "../store/appStore";
import { getTaskStatusFlags } from "../utils/status";
import { assessTaskArchiveSafety } from "../utils/closureSafety";
import { resolveTaskCardCapabilities } from "../utils/cardQuickActions";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { ProviderBadge } from "./ProviderBadge";
import { CiStatusBadge } from "./CiStatusBadge";
import { RunLocationBadge } from "./RunLocationBadge";
import { StepActivityText } from "./StepActivityText";
import {
  TaskClosureBadge,
  formatTaskArchiveButtonTitle,
} from "./ClosureSafetyBadge";
import { TaskArchiveAction } from "./SafeArchiveAction";
import { ConfirmPopover } from "./ConfirmPopover";

interface InlineTaskCardProps {
  task: Task;
  variant?: "card" | "row";
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge?: (taskId: string) => Promise<void> | void;
  onRunTaskVerification?: (taskId: string) => Promise<void> | void;
  onArchiveTask: (taskId: string, force?: boolean) => void;
  onUnarchiveTask?: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
}

export const InlineTaskCard: React.FC<InlineTaskCardProps> = React.memo(
  ({
    task,
    variant = "card",
    onInspectTask,
    onOpenTeamBoard,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onQuickMerge,
    onRunTaskVerification,
    onArchiveTask,
    onUnarchiveTask,
    onQuoteTaskToMaster,
  }) => {
    const { t } = useI18n();
    const projects = useAppStore((s) => s.projects);
    const latestVerification = useAppStore((s) =>
      selectLatestVerification(s.verificationsByTask, task.id)
    );
    const workflowRuns = useAppStore((s) => s.workflowRuns);
    const pendingContinuations = useAppStore((s) => s.pendingContinuations);
    const pendingApprovals = useAppStore((s) => s.pendingApprovals);
    const livePreflights = useAppStore((s) => s.taskArchivePreflights);
    const [verifying, setVerifying] = useState(false);
    const [merging, setMerging] = useState(false);

    const project = useMemo(
      () => projects.find((p) => p.id === task.projectId) ?? null,
      [projects, task.projectId]
    );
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
    const {
      isRunning,
      isStandby,
      isWaiting,
      isError,
      isDone,
      isStopped,
      isArchived,
    } = getTaskStatusFlags(task);
    const caps = useMemo(
      () =>
        resolveTaskCardCapabilities(task, {
          project,
          latestVerification,
        }),
      [task, project, latestVerification]
    );
    const displayTitle =
      task.teamId && task.memberName
        ? task.title.replace(
            new RegExp(
              `^@${task.memberName.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*[·\\-:]\\s*`,
              "i"
            ),
            ""
          )
        : task.title;

    const borderTone = isWaiting
      ? "border-amber-400/35 bg-amber-500/[0.06]"
      : isError
      ? "border-rose-500/30 bg-rose-500/[0.05]"
      : isRunning
      ? "border-sky-400/30 bg-sky-500/[0.05]"
      : isDone
      ? "border-emerald-400/20 bg-tint-subtle"
      : "border-line bg-tint-subtle";

    const containerClass =
      variant === "row"
        ? `px-2.5 py-1.5 transition-colors hover:bg-tint cursor-pointer ${
            isWaiting
              ? "bg-amber-500/[0.04]"
              : isError
              ? "bg-rose-500/[0.04]"
              : ""
          }`
        : `rounded-xl border px-3 py-2 transition-colors hover:border-indigo-400/40 cursor-pointer ${borderTone}`;

    const handleVerifyClick = async () => {
      if (!onRunTaskVerification || verifying) return;
      setVerifying(true);
      try {
        await onRunTaskVerification(task.id);
      } finally {
        setVerifying(false);
      }
    };

    const handleMergeConfirm = async () => {
      if (!onQuickMerge || merging) return;
      setMerging(true);
      try {
        await onQuickMerge(task.id);
      } finally {
        setMerging(false);
      }
    };

    const handleOpenIde = () => {
      void api.openInIde(task.workdir).catch((err) => {
        appStoreActions.pushToast({ type: "error", text: String(err) });
      });
    };

    return (
      <div
        onClick={() => onInspectTask(task.id, isRunning ? "timeline" : "summary")}
        className={containerClass}
      >
        <div className="flex items-center justify-between gap-2.5">
          {/* Left: Live Status + Project + Title + Diff Badge */}
          <div className="flex items-center gap-2 min-w-0 flex-1">
            {isRunning && (
              <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0" />
            )}
            {isWaiting && (
              <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0" />
            )}
            {isError && (
              <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
            )}
            {isDone && (
              <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
            )}
            {isStandby ? (
              <Clock className="w-3.5 h-3.5 text-violet-400/90 shrink-0" />
            ) : (
              isStopped && (
                <PauseCircle className="w-3.5 h-3.5 text-slate-400 shrink-0" />
              )
            )}
            {isArchived && (
              <Archive className="w-3.5 h-3.5 text-slate-500 shrink-0" />
            )}

            <span
              className={`text-[11px] font-medium px-1.5 py-0.2 rounded shrink-0 ${
                isWorkspaceTask(task)
                  ? "bg-teal-500/16 text-teal-300"
                  : "bg-indigo-500/18 text-indigo-300"
              }`}
            >
              {formatTaskProjectLabel(task, t("common.generalWorkspace"))}
            </span>

            <ProviderBadge provider={task.provider} />

            {task.teamId && task.memberName && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  onOpenTeamBoard?.(task.teamId!);
                }}
                title={t("masterChat.inlineCard.openTeamBoardTitle")}
                className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded bg-violet-500/18 hover:bg-violet-500/28 border border-violet-400/25 text-[10.5px] font-mono text-violet-200 shrink-0 cursor-pointer"
              >
                <Users className="w-2.5 h-2.5" />@{task.memberName}
              </button>
            )}

            <span className="text-[12.5px] font-medium text-slate-100 truncate">
              {displayTitle}
            </span>

            <TaskClosureBadge preflight={preflight} compact />

            <RunLocationBadge
              task={task}
              compact
              branchMaxWidthClass="max-w-[120px]"
            />

            {caps.hasDiff && (
              <span className="inline-flex items-center gap-1 text-[11px] font-mono tabular-nums shrink-0">
                <span className="text-emerald-400">+{task.diffAdditions}</span>
                <span className="text-rose-400">-{task.diffDeletions}</span>
              </span>
            )}
          </div>

          {/* Right: Contextual 1-Click Actions */}
          <div
            className="flex items-center gap-1 shrink-0"
            onClick={(e) => e.stopPropagation()}
          >
            {isRunning && (
              <>
                <button
                  type="button"
                  onClick={() => onInspectTask(task.id, "timeline")}
                  title={t("masterChat.inlineCard.viewProgressTitle")}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-sky-200 bg-sky-500/15 hover:bg-sky-500/25 border border-sky-400/25 transition-colors cursor-pointer"
                >
                  <Eye className="w-3 h-3" />
                  {t("masterChat.inlineCard.viewProgress")}
                </button>
                <button
                  type="button"
                  onClick={() => onStopTask(task.id)}
                  title={t("topBar.tasks.stopTitle")}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-rose-300 bg-rose-500/12 hover:bg-rose-500/25 border border-rose-500/20 transition-colors cursor-pointer"
                >
                  <Square className="w-2.5 h-2.5 fill-current" />
                  {t("common.actions.stop")}
                </button>
              </>
            )}

            {isWaiting && (
              <button
                type="button"
                onClick={() => onQuickApprove(task.id)}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-amber-100 bg-amber-500/25 hover:bg-amber-500/35 border border-amber-400/35 transition-colors cursor-pointer"
              >
                <ShieldCheck className="w-3 h-3" />
                {t("common.actions.quickApprove")}
              </button>
            )}

            {isStandby ? (
              <span
                title={t("masterChat.inlineCard.standbyTitle")}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-violet-200/90 bg-violet-500/12 border border-violet-400/25 shrink-0 select-none"
              >
                {t("masterChat.inlineCard.standbyLabel")}
              </span>
            ) : (
              (isStopped || isError) && (
                <button
                  type="button"
                  onClick={() => onResumeTask(task)}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-sky-100 bg-sky-500/20 hover:bg-sky-500/30 border border-sky-400/30 transition-colors cursor-pointer"
                >
                  <Play className="w-2.5 h-2.5 fill-current" />
                  {isError
                    ? t("common.actions.retry")
                    : t("common.actions.resume")}
                </button>
              )
            )}

            {caps.canOpenPr && task.prUrl && (
              <>
                {!isArchived && task.isolationType !== "worktree_cleaned" && (
                  <CiStatusBadge taskId={task.id} compact />
                )}
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    void api.openExternalUrl(task.prUrl!);
                  }}
                  title={t("artifactDrawer.pr.openInBrowser")}
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/20 hover:bg-indigo-500/32 border border-indigo-400/35 transition-colors cursor-pointer shrink-0"
                >
                  <GitPullRequest className="w-3 h-3" />
                  <span>PR</span>
                  <ExternalLink className="w-2.5 h-2.5 opacity-80" />
                </button>
              </>
            )}

            {isDone && (
              <button
                type="button"
                onClick={() => onInspectTask(task.id, "summary")}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-slate-200 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer"
              >
                <Eye className="w-3 h-3" />
                {t("masterChat.inlineCard.viewSummary")}
              </button>
            )}

            {isDone && caps.hasDiff && (
              <button
                type="button"
                onClick={() => onInspectTask(task.id, "diff")}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/20 hover:bg-indigo-500/30 border border-indigo-400/30 transition-colors cursor-pointer"
              >
                <FileDiff className="w-3 h-3" />
                {t("common.actions.viewDiff")}
              </button>
            )}

            {caps.canRunVerify && onRunTaskVerification && (
              <button
                type="button"
                data-testid={`inline-verify-task-${task.id}`}
                disabled={verifying}
                onClick={() => void handleVerifyClick()}
                title={t("masterChat.inlineCard.verifyNowTitle")}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-amber-200 bg-amber-500/15 hover:bg-amber-500/25 border border-amber-400/30 transition-colors cursor-pointer disabled:opacity-45"
              >
                <RefreshCw
                  className={`w-3 h-3 ${verifying ? "animate-spin" : ""}`}
                />
                {t("masterChat.inlineCard.verifyNow")}
              </button>
            )}

            {caps.canQuickMerge && onQuickMerge && (
              <ConfirmPopover
                title={t("topBar.tasks.mergeTitle")}
                description={t("masterChat.inlineCard.mergeConfirmDesc")}
                okText={t("common.actions.confirm")}
                cancelText={t("common.actions.cancel")}
                disabled={merging}
                onConfirm={handleMergeConfirm}
              >
                <button
                  type="button"
                  data-testid={`inline-merge-task-${task.id}`}
                  disabled={merging}
                  title={t("topBar.tasks.mergeTitle")}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-emerald-200 bg-emerald-500/18 hover:bg-emerald-500/30 border border-emerald-400/30 transition-colors cursor-pointer disabled:opacity-45"
                >
                  {merging ? (
                    <Loader2 className="w-3 h-3 animate-spin" />
                  ) : (
                    <GitMerge className="w-3 h-3" />
                  )}
                  {t("masterChat.inlineCard.merge")}
                </button>
              </ConfirmPopover>
            )}

            {caps.canOpenIde && (
              <button
                type="button"
                data-testid={`inline-ide-task-${task.id}`}
                onClick={handleOpenIde}
                title={t("common.actions.openInIde")}
                aria-label={t("common.actions.openInIde")}
                className="p-1 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint-strong transition-colors cursor-pointer"
              >
                <Code2 className="w-3.5 h-3.5" />
              </button>
            )}

            <button
              type="button"
              onClick={() => onQuoteTaskToMaster(task)}
              title={t("common.actions.quoteToMaster")}
              aria-label={t("common.actions.quoteToMaster")}
              className="p-1 rounded-md text-slate-400 hover:text-indigo-200 hover:bg-tint-strong transition-colors cursor-pointer"
            >
              <CornerDownLeft className="w-3.5 h-3.5" />
            </button>

            {isDone && (
              <TaskArchiveAction
                preflight={preflight}
                onConfirmArchive={(force) => onArchiveTask(task.id, force)}
              >
                <button
                  type="button"
                  data-testid={`inline-archive-task-${task.id}`}
                  title={formatTaskArchiveButtonTitle(preflight, t)}
                  className={`p-1 rounded-md transition-colors cursor-pointer ${
                    preflight.requiresConfirmation
                      ? "text-amber-400/90 hover:text-amber-200 hover:bg-amber-500/15"
                      : preflight.safeForBatchArchive
                      ? "text-emerald-400/80 hover:text-emerald-200 hover:bg-emerald-500/15"
                      : "text-slate-500 hover:text-slate-100 hover:bg-tint-strong"
                  }`}
                >
                  <Archive className="w-3 h-3" />
                </button>
              </TaskArchiveAction>
            )}

            {isArchived &&
              (onUnarchiveTask ? (
                <button
                  type="button"
                  data-testid={`inline-unarchive-task-${task.id}`}
                  onClick={() => onUnarchiveTask(task.id)}
                  title={t("topBar.tasks.unarchiveTitle")}
                  className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] text-slate-400 hover:text-slate-100 hover:bg-tint-strong transition-colors cursor-pointer"
                >
                  <ArchiveRestore className="w-3 h-3" />
                  <span>{t("common.actions.unarchive")}</span>
                </button>
              ) : (
                <span className="text-[10.5px] text-slate-500 px-1">
                  {t("masterChat.inlineCard.archived")}
                </span>
              ))}
          </div>
        </div>

        {/* Live 1-line status subtitle ONLY when active / attention needed */}
        {(isRunning || isWaiting || isError) && (
          <div
            className={`mt-1 text-[11.5px] pl-4 flex items-center min-w-0 ${
              isError
                ? "text-rose-300/90"
                : isWaiting
                ? "text-amber-200/90"
                : "text-slate-400"
            }`}
          >
            <StepActivityText
              text={
                isError
                  ? task.errorMessage || task.latestStepText
                  : isWaiting
                  ? task.waitingReason || task.latestStepText
                  : task.latestStepText
              }
              kind={isError || isWaiting ? "step" : task.latestStepKind}
              iconClassName="w-3 h-3 text-indigo-300/80 shrink-0"
            />
          </div>
        )}
      </div>
    );
  }
);
