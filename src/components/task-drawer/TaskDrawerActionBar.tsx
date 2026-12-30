import React, { useMemo } from "react";
import {
  Archive,
  ArchiveRestore,
  CheckCircle2,
  Code2,
  CornerDownLeft,
  ExternalLink,
  FolderOpen,
  GitMerge,
  GitPullRequest,
  Loader2,
  Play,
  ShieldCheck,
  Square,
  Terminal,
  Trash2,
  Upload,
  Users,
} from "lucide-react";
import type { ProviderBinaryStatus, Task, TaskGitContext } from "../../types";
import { api } from "../../lib/api";
import { trackUiAction } from "../../lib/uiActionTracker";
import { getTaskStatusFlags } from "../../utils/status";
import {
  assessTaskArchiveSafety,
  isFeatureBranchIsolation,
} from "../../utils/closureSafety";
import { appStoreActions, useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { CopyButton } from "../CopyButton";
import { VerificationReceiptBadge } from "../VerificationReceiptBadge";
import { CiStatusBadge } from "../CiStatusBadge";
import { CreatePrPopover, UpdatePrPopover } from "../CreatePrPopover";
import { ConfirmPopover } from "../ConfirmPopover";
import { formatTaskArchiveButtonTitle } from "../ClosureSafetyBadge";
import { TaskArchiveAction } from "../SafeArchiveAction";
import {
  RowOverflowMenu,
  type RowOverflowMenuItem,
} from "../RowOverflowMenu";
import {
  KNOWN_PROVIDERS,
  ProviderBadge,
  getProviderActiveButtonStyle,
  normalizeProviderId,
} from "../ProviderBadge";
import { RunLocationBadge, formatCompactWorkdir } from "../RunLocationBadge";
import type { ArtifactTab } from "./taskDrawerUtils";

interface TaskDrawerActionBarProps {
  task: Task;
  tab: ArtifactTab;
  teamPeerTasks?: Task[];
  providers: ProviderBinaryStatus[];
  switchingProvider: boolean;
  onChangeProvider?: (providerId: string) => Promise<void>;
  onStopTask: (taskId: string) => void;
  onQuickApprove: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  hasRemote: boolean;
  activePrUrl: string | null;
  isPrMerged: boolean;
  isLocallyMerged?: boolean;
  canCreatePr: boolean;
  canMerge: boolean;
  canDirectPush: boolean;
  effectiveBaseBranch: string;
  pushTargetBranch: string;
  gitCtx: TaskGitContext | null;
  creatingPr: boolean;
  updatingPr: boolean;
  merging: boolean;
  delivering: boolean;
  pushing: boolean;
  cleaning: boolean;
  onCreatePr: (options: {
    title: string;
    draft: boolean;
    baseBranch: string;
  }) => Promise<void>;
  onUpdatePr: (commitMessage?: string) => Promise<void>;
  onMerge: () => Promise<void>;
  onAtomicMergeAndCleanup: () => Promise<void>;
  onDirectPush: () => Promise<void>;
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

export const TaskDrawerActionBar: React.FC<TaskDrawerActionBarProps> = ({
  task,
  tab,
  teamPeerTasks,
  providers,
  switchingProvider,
  onChangeProvider,
  onStopTask,
  onQuickApprove,
  onResumeTask,
  hasRemote,
  activePrUrl,
  isPrMerged,
  isLocallyMerged = false,
  canCreatePr,
  canMerge,
  canDirectPush,
  effectiveBaseBranch,
  pushTargetBranch,
  gitCtx,
  creatingPr,
  updatingPr,
  merging,
  delivering,
  pushing,
  cleaning,
  onCreatePr,
  onUpdatePr,
  onMerge,
  onAtomicMergeAndCleanup,
  onDirectPush,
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
  const { isRunning, isStandby, isWaiting, isError, isStopped, isArchived } =
    getTaskStatusFlags(task);

  const overflowItems: RowOverflowMenuItem[] = [];

  if (hasRemote && canMerge && !isPrMerged && !isArchived) {
    overflowItems.push({
      id: "drawer.merge_and_cleanup",
      render: ({ closeMenu, itemClassName, trackClick }) => (
        <ConfirmPopover
          title={t("delivery.mergeAndCleanupTitle")}
          description={t("delivery.mergeAndCleanupDesc")}
          okText={t("delivery.mergeAndCleanupBtn")}
          cancelText={t("common.actions.cancel")}
          disabled={delivering}
          onConfirm={async () => {
            trackClick("drawer.merge_and_cleanup");
            closeMenu();
            await onAtomicMergeAndCleanup();
          }}
        >
          <button
            type="button"
            role="menuitem"
            data-testid="atomic-merge-cleanup-btn"
            disabled={delivering}
            className={itemClassName}
          >
            {delivering ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin shrink-0 text-emerald-400" />
            ) : (
              <GitMerge className="w-3.5 h-3.5 shrink-0 text-emerald-400" />
            )}
            <span className="truncate">
              {delivering
                ? t("delivery.deliveringBtn")
                : t("delivery.mergeAndCleanupBtn")}
            </span>
          </button>
        </ConfirmPopover>
      ),
    });
  }

  if (canMerge && !isPrMerged && !isArchived) {
    overflowItems.push({
      id: "drawer.local_merge",
      render: ({ closeMenu, itemClassName, trackClick }) => (
        <ConfirmPopover
          title={t("artifactDrawer.git.localMergeLabel", {
            branch: effectiveBaseBranch,
          })}
          description={t("artifactDrawer.git.localMergeWarn", {
            branch: effectiveBaseBranch,
          })}
          okText={t("common.actions.confirm")}
          cancelText={t("common.actions.cancel")}
          disabled={merging}
          onConfirm={async () => {
            trackClick("drawer.local_merge");
            closeMenu();
            await onMerge();
          }}
        >
          <button
            type="button"
            role="menuitem"
            disabled={merging}
            className={itemClassName}
          >
            {merging ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin shrink-0 text-emerald-400" />
            ) : (
              <GitMerge className="w-3.5 h-3.5 shrink-0 text-emerald-400" />
            )}
            <span className="truncate">
              {t("artifactDrawer.git.localMergeLabel", {
                branch: effectiveBaseBranch,
              })}
            </span>
          </button>
        </ConfirmPopover>
      ),
    });
  }

  if (task.workdir && task.isolationType !== "worktree_cleaned") {
    overflowItems.push({
      id: "drawer.open_terminal",
      dividerBefore: overflowItems.length > 0,
      label: t("artifactDrawer.openTerminalTitle"),
      icon: <Terminal className="w-3.5 h-3.5 text-slate-400" />,
      onSelect: () => {
        void api.openInTerminal(task.workdir).catch((err) => {
          appStoreActions.pushToast({
            type: "error",
            text: String(err),
          });
        });
      },
    });
  }

  const ownsFeatureBranchWorkspace = isFeatureBranchIsolation(
    task.isolationType
  );
  if (ownsFeatureBranchWorkspace && !isRunning) {
    overflowItems.push({
      id: "drawer.cleanup_worktree",
      render: ({ closeMenu, itemClassName, trackClick }) => (
        <ConfirmPopover
          title={t("common.confirm.cleanupWorktreeTitle")}
          description={t("common.confirm.cleanupWorktreeDesc")}
          okText={t("common.confirm.cleanupWorktreeOk")}
          cancelText={t("common.actions.cancel")}
          danger
          disabled={cleaning}
          onConfirm={async () => {
            trackClick("drawer.cleanup_worktree");
            closeMenu();
            await onCleanupWorktree();
          }}
        >
          <button
            type="button"
            role="menuitem"
            disabled={cleaning}
            className={itemClassName}
          >
            {cleaning ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin shrink-0 text-amber-400" />
            ) : (
              <Archive className="w-3.5 h-3.5 shrink-0 text-amber-400" />
            )}
            <span className="truncate">
              {t("common.actions.cleanupWorktree")}
            </span>
          </button>
        </ConfirmPopover>
      ),
    });
  }

  if (isArchived) {
    overflowItems.push({
      id: "drawer.unarchive",
      dividerBefore: overflowItems.length > 0,
      label: t("common.actions.unarchive"),
      icon: <ArchiveRestore className="w-3.5 h-3.5 text-slate-400" />,
      onSelect: () => onUnarchiveTask(task.id),
    });
  } else if (!isRunning) {
    overflowItems.push({
      id: "drawer.archive",
      dividerBefore: overflowItems.length > 0,
      render: ({ closeMenu, itemClassName, trackClick }) => (
        <TaskArchiveAction
          preflight={preflight}
          onConfirmArchive={async (force) => {
            trackClick("drawer.archive");
            closeMenu();
            const archived = await onArchiveTask(task.id, force);
            if (archived !== false) {
              onClose();
            }
            return archived;
          }}
        >
          <button
            type="button"
            role="menuitem"
            data-testid="drawer-archive-task-btn"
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
            <span className="truncate">{t("common.actions.archive")}</span>
          </button>
        </TaskArchiveAction>
      ),
    });
  }

  overflowItems.push({
    id: "drawer.delete_task",
    dividerBefore: !isArchived && isRunning && overflowItems.length > 0,
    render: ({ closeMenu, dangerItemClassName, trackClick }) => (
      <ConfirmPopover
        title={t("common.confirm.deleteTaskTitle")}
        description={t("common.confirm.deleteTaskDesc")}
        okText={t("common.actions.delete")}
        cancelText={t("common.actions.cancel")}
        danger
        onConfirm={() => {
          trackClick("drawer.delete_task");
          closeMenu();
          onDeleteTask(task.id);
          onClose();
        }}
      >
        <button
          type="button"
          role="menuitem"
          title={t("artifactDrawer.deleteTaskTitle")}
          className={dangerItemClassName}
        >
          <Trash2 className="w-3.5 h-3.5 shrink-0" />
          <span className="truncate">{t("common.actions.delete")}</span>
        </button>
      </ConfirmPopover>
    ),
  });

  return (
    <div className="px-4 py-2 border-b border-line-subtle bg-panel space-y-1.5 shrink-0">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 min-w-0 flex-wrap">
          {(isError || isStopped) && onChangeProvider ? (
            <div
              title={t("artifactDrawer.switchCliTitle")}
              className="inline-flex items-center p-0.5 rounded-lg bg-canvas border border-line shrink-0"
            >
              {(providers.length > 0
                ? providers.map((p) => p.providerId)
                : [...KNOWN_PROVIDERS]
              ).map((pid) => {
                const cur = normalizeProviderId(task.provider);
                const active = cur === pid;
                const status = providers.find((x) => x.providerId === pid);
                return (
                  <button
                    key={pid}
                    type="button"
                    disabled={switchingProvider}
                    title={
                      status && !status.installed
                        ? t("composer.workerCliNotInstalled", {
                            provider: pid,
                          })
                        : `${pid} CLI`
                    }
                    onClick={() => {
                      if (!active) {
                        trackUiAction("drawer.switch_provider", "task_drawer");
                        void onChangeProvider(pid);
                      }
                    }}
                    className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] font-mono font-medium border transition-colors cursor-pointer disabled:opacity-50 ${
                      active
                        ? getProviderActiveButtonStyle(pid)
                        : "text-slate-400 hover:text-slate-200 border-transparent"
                    }`}
                  >
                    {status && (
                      <span
                        className={`w-1.5 h-1.5 rounded-full ${
                          status.installed ? "bg-emerald-400" : "bg-slate-600"
                        }`}
                      />
                    )}
                    <span>{pid}</span>
                  </button>
                );
              })}
            </div>
          ) : (
            <ProviderBadge provider={task.provider} />
          )}

          {task.teamId && task.memberName && (
            <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-indigo-500/15 border border-indigo-400/25 text-indigo-200 text-[10.5px] font-mono shrink-0 select-none">
              <Users className="w-3 h-3" />
              <span>@{task.memberName}</span>
            </span>
          )}

          <RunLocationBadge
            task={task}
            peerTasks={teamPeerTasks}
            branchMaxWidthClass="max-w-[200px]"
          />

          <VerificationReceiptBadge taskId={task.id} compact />

          {activePrUrl &&
            !isPrMerged &&
            !isArchived &&
            task.isolationType !== "worktree_cleaned" && (
              <CiStatusBadge taskId={task.id} compact />
            )}
        </div>

        <div className="flex items-center gap-1.5 flex-wrap shrink-0">
          {isRunning && (
            <button
              type="button"
              onClick={() => {
                trackUiAction("drawer.stop_task", "task_drawer");
                onStopTask(task.id);
              }}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-rose-300 bg-rose-500/12 hover:bg-rose-500/25 border border-rose-500/25 cursor-pointer"
            >
              <Square className="w-3 h-3 fill-current" />
              {t("common.actions.stop")}
            </button>
          )}

          {isWaiting && (
            <button
              type="button"
              onClick={() => {
                trackUiAction("drawer.quick_approve", "task_drawer");
                onQuickApprove(task.id);
              }}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-amber-100 bg-amber-500/25 hover:bg-amber-500/35 border border-amber-400/35 cursor-pointer"
            >
              <ShieldCheck className="w-3.5 h-3.5" />
              {t("common.actions.quickApprove")}
            </button>
          )}

          {isStandby ? (
            <span className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-violet-200 bg-violet-500/15 border border-violet-400/30 select-none">
              {t("masterChat.inlineCard.standbyLabel")}
            </span>
          ) : (
            (isStopped || isError) && (
              <button
                type="button"
                onClick={() => {
                  trackUiAction("drawer.resume_task", "task_drawer");
                  onResumeTask(task);
                }}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-sky-100 bg-sky-500/20 hover:bg-sky-500/30 border border-sky-400/30 cursor-pointer"
              >
                <Play className="w-3 h-3 fill-current" />
                {isError ? t("common.actions.retry") : t("common.actions.resume")}
              </button>
            )
          )}

          {hasRemote && activePrUrl ? (
            <>
              <button
                type="button"
                onClick={() => {
                  trackUiAction("drawer.open_pr", "task_drawer");
                  void api.openExternalUrl(activePrUrl);
                }}
                title={t("artifactDrawer.pr.openInBrowser")}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 shadow-[0_2px_10px_rgba(99,102,241,0.3)] transition-colors cursor-pointer"
              >
                <GitPullRequest className="w-3.5 h-3.5" />
                <span>{t("artifactDrawer.pr.viewPr")}</span>
                <ExternalLink className="w-3 h-3 opacity-85" />
              </button>

              {isPrMerged ? (
                <>
                  <span className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-emerald-200 bg-emerald-500/15 border border-emerald-400/30 select-none">
                    <CheckCircle2 className="w-3 h-3 text-emerald-400" />
                    {t("artifactDrawer.pr.prMerged")}
                  </span>
                  {ownsFeatureBranchWorkspace &&
                    !isRunning &&
                    !isArchived && (
                      <ConfirmPopover
                        title={t("common.confirm.cleanupWorktreeTitle")}
                        description={t("common.confirm.cleanupWorktreeDesc")}
                        okText={t("common.confirm.cleanupWorktreeOk")}
                        cancelText={t("common.actions.cancel")}
                        danger
                        disabled={cleaning}
                        onConfirm={async () => {
                          trackUiAction(
                            "drawer.clean_and_archive",
                            "task_drawer"
                          );
                          await onCleanupWorktree();
                        }}
                      >
                        <button
                          type="button"
                          disabled={cleaning}
                          className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-emerald-100 bg-emerald-600/85 hover:bg-emerald-500 disabled:opacity-40 transition-colors cursor-pointer"
                        >
                          {cleaning ? (
                            <Loader2 className="w-3 h-3 animate-spin" />
                          ) : (
                            <Archive className="w-3.5 h-3.5" />
                          )}
                          {t("artifactDrawer.pr.cleanAndArchive")}
                        </button>
                      </ConfirmPopover>
                    )}
                </>
              ) : (
                !isRunning &&
                !isArchived && (
                  <UpdatePrPopover
                    branchName={task.branchName}
                    submitting={updatingPr}
                    onConfirm={async (commitMessage) => {
                      trackUiAction("drawer.update_pr", "task_drawer");
                      await onUpdatePr(commitMessage);
                    }}
                  >
                    <button
                      type="button"
                      disabled={updatingPr}
                      className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-sky-200 bg-tint hover:bg-sky-500/20 border border-sky-400/25 disabled:opacity-40 transition-colors cursor-pointer"
                    >
                      {updatingPr ? (
                        <Loader2 className="w-3 h-3 animate-spin" />
                      ) : (
                        <Upload className="w-3.5 h-3.5" />
                      )}
                      {t("artifactDrawer.pr.updatePrBtn")}
                    </button>
                  </UpdatePrPopover>
                )
              )}
            </>
          ) : isLocallyMerged ? (
            <>
              <span className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-emerald-200 bg-emerald-500/15 border border-emerald-400/30 select-none">
                <CheckCircle2 className="w-3 h-3 text-emerald-400" />
                {t("artifactDrawer.git.branchMerged", {
                  branch: effectiveBaseBranch,
                })}
              </span>
              {ownsFeatureBranchWorkspace &&
                !isRunning &&
                !isArchived && (
                  <ConfirmPopover
                    title={t("common.confirm.cleanupWorktreeTitle")}
                    description={t("common.confirm.cleanupWorktreeDesc")}
                    okText={t("common.confirm.cleanupWorktreeOk")}
                    cancelText={t("common.actions.cancel")}
                    danger
                    disabled={cleaning}
                    onConfirm={async () => {
                      trackUiAction("drawer.clean_and_archive", "task_drawer");
                      await onCleanupWorktree();
                    }}
                  >
                    <button
                      type="button"
                      disabled={cleaning}
                      className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-emerald-100 bg-emerald-600/85 hover:bg-emerald-500 disabled:opacity-40 transition-colors cursor-pointer"
                    >
                      {cleaning ? (
                        <Loader2 className="w-3 h-3 animate-spin" />
                      ) : (
                        <Archive className="w-3.5 h-3.5" />
                      )}
                      {t("artifactDrawer.pr.cleanAndArchive")}
                    </button>
                  </ConfirmPopover>
                )}
            </>
          ) : hasRemote && canCreatePr && task.branchName ? (
            <CreatePrPopover
              branchName={task.branchName}
              baseBranch={effectiveBaseBranch}
              targetBranches={gitCtx?.targetBranches}
              defaultTitle={task.title}
              submitting={creatingPr}
              onConfirm={async (opts) => {
                trackUiAction("drawer.create_pr", "task_drawer");
                await onCreatePr(opts);
              }}
            >
              <button
                type="button"
                disabled={creatingPr}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 shadow-[0_2px_10px_rgba(99,102,241,0.3)] transition-colors cursor-pointer"
              >
                {creatingPr ? (
                  <Loader2 className="w-3 h-3 animate-spin" />
                ) : (
                  <GitPullRequest className="w-3.5 h-3.5" />
                )}
                {t("artifactDrawer.pr.createBtn")}
              </button>
            </CreatePrPopover>
          ) : !hasRemote && canMerge && !isArchived ? (
            <ConfirmPopover
              title={t("delivery.mergeAndCleanupTitle")}
              description={t("delivery.mergeAndCleanupDesc")}
              okText={t("delivery.mergeAndCleanupBtn")}
              cancelText={t("common.actions.cancel")}
              disabled={delivering}
              onConfirm={async () => {
                trackUiAction("drawer.merge_and_cleanup", "task_drawer");
                await onAtomicMergeAndCleanup();
              }}
            >
              <button
                type="button"
                data-testid="atomic-merge-cleanup-btn"
                disabled={delivering}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-white bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 shadow-[0_2px_10px_rgba(16,185,129,0.28)] transition-colors cursor-pointer"
              >
                {delivering ? (
                  <Loader2 className="w-3 h-3 animate-spin" />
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
          ) : null}

          {canDirectPush && (
            <ConfirmPopover
              title={t("artifactDrawer.push.confirmTitle")}
              description={t("artifactDrawer.push.confirmDesc", {
                branch: pushTargetBranch,
              })}
              okText={t("artifactDrawer.push.confirmOk")}
              cancelText={t("common.actions.cancel")}
              onConfirm={async () => {
                trackUiAction("drawer.direct_push", "task_drawer");
                await onDirectPush();
              }}
              disabled={pushing}
            >
              <button
                type="button"
                disabled={pushing}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-sky-200 bg-tint hover:bg-sky-500/20 border border-sky-400/25 disabled:opacity-40 transition-colors cursor-pointer"
              >
                {pushing ? (
                  <Loader2 className="w-3 h-3 animate-spin" />
                ) : (
                  <Upload className="w-3.5 h-3.5" />
                )}
                {t("artifactDrawer.push.btn")}
              </button>
            </ConfirmPopover>
          )}

          <button
            type="button"
            onClick={() => {
              trackUiAction("drawer.open_ide", "task_drawer");
              void api.openInIde(task.workdir).catch((err) => {
                appStoreActions.pushToast({
                  type: "error",
                  text: String(err),
                });
              });
            }}
            title={t("artifactDrawer.openIdeTitle")}
            aria-label={t("artifactDrawer.openIdeTitle")}
            className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
          >
            <Code2 className="w-3.5 h-3.5" />
          </button>

          <button
            type="button"
            data-testid="drawer-quote-to-master-btn"
            onClick={() => {
              trackUiAction("drawer.quote_to_master", "task_drawer");
              onQuoteToMaster(
                task,
                tab === "diff" ? t("artifactDrawer.quoteDiffHint") : undefined
              );
              onClose();
            }}
            title={t("artifactDrawer.quoteToMaster")}
            className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/14 hover:bg-indigo-500/24 border border-indigo-400/25 transition-colors cursor-pointer"
          >
            <CornerDownLeft className="w-3.5 h-3.5" />
            <span>{t("artifactDrawer.quoteToMaster")}</span>
          </button>

          <RowOverflowMenu
            items={overflowItems}
            size="sm"
            minWidth={196}
            testId="drawer-more-actions-btn"
            title={t("artifactDrawer.git.moreActions")}
            telemetrySurface="task_drawer"
          />
        </div>
      </div>

      {task.workdir && (
        <div
          data-testid="drawer-header-workdir"
          className="flex items-center gap-1.5 min-w-0 text-[11px] text-slate-400"
        >
          <FolderOpen className="w-3 h-3 text-slate-500 shrink-0" />
          <span className="font-mono truncate min-w-0" title={task.workdir}>
            {formatCompactWorkdir(task.workdir)}
          </span>
          <CopyButton
            text={task.workdir}
            title={t("artifactDrawer.copyWorkdir")}
          />
        </div>
      )}
    </div>
  );
};
