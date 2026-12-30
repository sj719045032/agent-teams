import React from "react";
import {
  Archive,
  CheckCircle2,
  Code2,
  ExternalLink,
  FolderOpen,
  GitMerge,
  GitPullRequest,
  Loader2,
  MoreHorizontal,
  Play,
  ShieldCheck,
  Square,
  Terminal,
  Upload,
  Users,
} from "lucide-react";
import type { ProviderBinaryStatus, Task, TaskGitContext } from "../../types";
import { api } from "../../lib/api";
import { getTaskStatusFlags } from "../../utils/status";
import { appStoreActions } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { CopyButton } from "../CopyButton";
import { VerificationReceiptBadge } from "../VerificationReceiptBadge";
import { CiStatusBadge } from "../CiStatusBadge";
import { CreatePrPopover, UpdatePrPopover } from "../CreatePrPopover";
import { ConfirmPopover } from "../ConfirmPopover";
import {
  KNOWN_PROVIDERS,
  ProviderBadge,
  getProviderActiveButtonStyle,
  normalizeProviderId,
} from "../ProviderBadge";
import { RunLocationBadge, formatCompactWorkdir } from "../RunLocationBadge";

interface TaskDrawerActionBarProps {
  task: Task;
  teamPeerTasks?: Task[];
  providers: ProviderBinaryStatus[];
  switchingProvider: boolean;
  onChangeProvider?: (providerId: string) => Promise<void>;
  onOpenTeamBoard?: (teamId: string) => void;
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
  pushing: boolean;
  cleaning: boolean;
  moreMenuOpen: boolean;
  moreMenuRef: React.RefObject<HTMLDivElement | null>;
  onToggleMoreMenu: () => void;
  onCloseMoreMenu: () => void;
  onCreatePr: (options: {
    title: string;
    draft: boolean;
    baseBranch: string;
  }) => Promise<void>;
  onUpdatePr: (commitMessage?: string) => Promise<void>;
  onMerge: () => Promise<void>;
  onDirectPush: () => Promise<void>;
  onCleanupWorktree: () => Promise<void>;
}

export const TaskDrawerActionBar: React.FC<TaskDrawerActionBarProps> = ({
  task,
  teamPeerTasks,
  providers,
  switchingProvider,
  onChangeProvider,
  onOpenTeamBoard,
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
  pushing,
  cleaning,
  moreMenuOpen,
  moreMenuRef,
  onToggleMoreMenu,
  onCloseMoreMenu,
  onCreatePr,
  onUpdatePr,
  onMerge,
  onDirectPush,
  onCleanupWorktree,
}) => {
  const { t } = useI18n();
  const { isRunning, isStandby, isWaiting, isError, isStopped, isArchived } =
    getTaskStatusFlags(task);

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
                      if (!active) void onChangeProvider(pid);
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

          {task.teamId && onOpenTeamBoard && (
            <button
              type="button"
              onClick={() => onOpenTeamBoard(task.teamId!)}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-indigo-500/18 hover:bg-indigo-500/28 border border-indigo-400/30 text-indigo-200 text-[10.5px] font-medium cursor-pointer shrink-0"
            >
              <Users className="w-3 h-3" />
              <span>
                {task.memberName
                  ? `@${task.memberName} · ${t("team.openBoard")}`
                  : t("team.openBoard")}
              </span>
            </button>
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
              onClick={() => onStopTask(task.id)}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-rose-300 bg-rose-500/12 hover:bg-rose-500/25 border border-rose-500/25 cursor-pointer"
            >
              <Square className="w-3 h-3 fill-current" />
              {t("common.actions.stop")}
            </button>
          )}

          {isWaiting && (
            <button
              onClick={() => onQuickApprove(task.id)}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-amber-100 bg-amber-500/25 hover:bg-amber-500/35 border border-amber-400/35 cursor-pointer"
            >
              <ShieldCheck className="w-3.5 h-3.5" />
              {t("common.actions.quickApprove")}
            </button>
          )}

          {isStandby ? (
            <span className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-violet-200 bg-violet-500/15 border border-violet-400/30 select-none">
              待命中
            </span>
          ) : (
            (isStopped || isError) && (
              <button
                onClick={() => onResumeTask(task)}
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
                onClick={() => void api.openExternalUrl(activePrUrl)}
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
                  {task.isolationType === "worktree" &&
                    !isRunning &&
                    !isArchived && (
                      <ConfirmPopover
                        title={t("common.confirm.cleanupWorktreeTitle")}
                        description={t("common.confirm.cleanupWorktreeDesc")}
                        okText={t("common.confirm.cleanupWorktreeOk")}
                        cancelText={t("common.actions.cancel")}
                        danger
                        disabled={cleaning}
                        onConfirm={onCleanupWorktree}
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
                    onConfirm={onUpdatePr}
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
              {task.isolationType === "worktree" &&
                !isRunning &&
                !isArchived && (
                  <ConfirmPopover
                    title={t("common.confirm.cleanupWorktreeTitle")}
                    description={t("common.confirm.cleanupWorktreeDesc")}
                    okText={t("common.confirm.cleanupWorktreeOk")}
                    cancelText={t("common.actions.cancel")}
                    danger
                    disabled={cleaning}
                    onConfirm={onCleanupWorktree}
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
              onConfirm={onCreatePr}
            >
              <button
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
          ) : !hasRemote && canMerge ? (
            <ConfirmPopover
              title={t("artifactDrawer.git.mergeIntoBranch", {
                branch: effectiveBaseBranch,
              })}
              okText={t("common.actions.confirm")}
              cancelText={t("common.actions.cancel")}
              disabled={merging}
              onConfirm={onMerge}
            >
              <button
                disabled={merging}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-white bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 shadow-[0_2px_10px_rgba(16,185,129,0.28)] transition-colors cursor-pointer"
              >
                {merging ? (
                  <Loader2 className="w-3 h-3 animate-spin" />
                ) : (
                  <GitMerge className="w-3.5 h-3.5" />
                )}
                {t("artifactDrawer.git.mergeIntoBranch", {
                  branch: effectiveBaseBranch,
                })}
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
              onConfirm={onDirectPush}
              disabled={pushing}
            >
              <button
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
            onClick={() =>
              void api.openInIde(task.workdir).catch((err) => {
                appStoreActions.pushToast({
                  type: "error",
                  text: String(err),
                });
              })
            }
            title={t("artifactDrawer.openIdeTitle")}
            className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
          >
            <Code2 className="w-3.5 h-3.5" />
          </button>
          <button
            onClick={() =>
              void api.openInTerminal(task.workdir).catch((err) => {
                appStoreActions.pushToast({
                  type: "error",
                  text: String(err),
                });
              })
            }
            title={t("artifactDrawer.openTerminalTitle")}
            className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
          >
            <Terminal className="w-3.5 h-3.5" />
          </button>
          {hasRemote && canMerge && !isPrMerged && (
            <div ref={moreMenuRef} className="relative">
              <button
                type="button"
                onClick={onToggleMoreMenu}
                title={t("artifactDrawer.git.moreActions")}
                aria-label={t("artifactDrawer.git.moreActions")}
                className={`p-1.5 rounded-lg transition-colors cursor-pointer ${
                  moreMenuOpen
                    ? "text-slate-100 bg-tint-strong"
                    : "text-slate-400 hover:text-slate-100 hover:bg-tint-strong"
                }`}
              >
                <MoreHorizontal className="w-3.5 h-3.5" />
              </button>
              {moreMenuOpen && (
                <div className="absolute right-0 top-full mt-1.5 z-50 min-w-[196px] rounded-xl bg-elevated border border-line-strong shadow-[0_14px_38px_rgba(0,0,0,0.75)] p-1">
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
                      onCloseMoreMenu();
                      await onMerge();
                    }}
                  >
                    <button
                      type="button"
                      disabled={merging}
                      className="w-full flex items-center gap-2 px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-200 hover:text-emerald-200 hover:bg-tint-strong disabled:opacity-40 transition-colors cursor-pointer text-left"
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
                </div>
              )}
            </div>
          )}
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
