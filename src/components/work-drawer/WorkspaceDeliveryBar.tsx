import React, { useEffect, useRef, useState } from "react";
import {
  Archive,
  CheckCircle2,
  Code2,
  ExternalLink,
  FolderOpen,
  GitBranch,
  GitMerge,
  GitPullRequest,
  Loader2,
  MoreHorizontal,
  Terminal,
  Upload,
} from "lucide-react";
import type { TaskGitContext, WorkspaceDeliverable } from "../../types";
import { api } from "../../lib/api";
import { appStoreActions } from "../../store/appStore";
import { isTaskArchived, isTaskRunning } from "../../utils/status";
import { isFeatureBranchIsolation } from "../../utils/closureSafety";
import { useI18n } from "../../i18n";
import { CopyButton } from "../CopyButton";
import { VerificationReceiptBadge } from "../VerificationReceiptBadge";
import { CiStatusBadge } from "../CiStatusBadge";
import { CreatePrPopover, UpdatePrPopover } from "../CreatePrPopover";
import { ConfirmPopover } from "../ConfirmPopover";
import { formatCompactWorkdir } from "../RunLocationBadge";

export interface WorkspaceDeliveryBarProps {
  deliverable: WorkspaceDeliverable;
  /** Compact bar at top of single-workspace drawer vs card header inside multi-workspace panel. */
  density?: "bar" | "card";
  defaultPrTitle?: string;
  hasRemote: boolean;
  activePrUrl: string | null;
  isPrMerged: boolean;
  isLocallyMerged: boolean;
  canCreatePr: boolean;
  canMerge: boolean;
  canDirectPush: boolean;
  effectiveBaseBranch: string;
  pushTargetBranch: string;
  gitCtx: TaskGitContext | null;
  creatingPr: boolean;
  updatingPr: boolean;
  merging: boolean;
  delivering?: boolean;
  pushing: boolean;
  cleaning: boolean;
  onCreatePr: (options: {
    title: string;
    draft: boolean;
    baseBranch: string;
  }) => Promise<void>;
  onUpdatePr: (commitMessage?: string) => Promise<void>;
  onMerge: () => Promise<void>;
  onAtomicMergeAndCleanup?: () => Promise<void>;
  onDirectPush: () => Promise<void>;
  onCleanupWorktree: () => Promise<void>;
  /** Optional leading slot (e.g. provider badge / member controls in single-task or single-repo mode). */
  leadingSlot?: React.ReactNode;
}

export const WorkspaceDeliveryBar: React.FC<WorkspaceDeliveryBarProps> = ({
  deliverable,
  density = "bar",
  defaultPrTitle,
  hasRemote,
  activePrUrl,
  isPrMerged,
  isLocallyMerged,
  canCreatePr,
  canMerge,
  canDirectPush,
  effectiveBaseBranch,
  pushTargetBranch,
  gitCtx,
  creatingPr,
  updatingPr,
  merging,
  delivering = false,
  pushing,
  cleaning,
  onCreatePr,
  onUpdatePr,
  onMerge,
  onAtomicMergeAndCleanup,
  onDirectPush,
  onCleanupWorktree,
  leadingSlot,
}) => {
  const { t } = useI18n();
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const moreMenuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!moreMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (
        moreMenuRef.current &&
        !moreMenuRef.current.contains(e.target as Node)
      ) {
        setMoreMenuOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [moreMenuOpen]);

  const ownerStatusLike = { status: deliverable.ownerStatus };
  const isRunning = isTaskRunning(ownerStatusLike);
  const isArchived = isTaskArchived(ownerStatusLike);
  const isWorktree = isFeatureBranchIsolation(deliverable.isolationType);
  const prTitle =
    defaultPrTitle?.trim() ||
    deliverable.branchName ||
    deliverable.projectName;

  return (
    <div
      data-testid={
        density === "card"
          ? `workspace-card-delivery-bar-${deliverable.ownerTaskId}`
          : "workspace-delivery-bar"
      }
      className={
        density === "bar"
          ? "px-4 py-2 border-b border-line-subtle bg-panel space-y-1.5 shrink-0"
          : "px-3.5 py-2.5 border-b border-line-subtle bg-panel/70 space-y-2"
      }
    >
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 min-w-0 flex-wrap">
          {leadingSlot}

          {deliverable.branchName && (
            <span
              data-testid="workspace-branch-pill"
              title={`${deliverable.branchName} · ${t("artifactDrawer.changes.vsBase", {
                base: effectiveBaseBranch,
              })}`}
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-violet-500/15 border border-violet-400/25 text-violet-200 text-[10.5px] font-mono max-w-[220px] truncate"
            >
              <GitBranch className="w-3 h-3 shrink-0" />
              <span className="truncate">{deliverable.branchName}</span>
            </span>
          )}

          <VerificationReceiptBadge
            taskId={deliverable.ownerTaskId}
            receiptOverride={deliverable.latestVerification}
            compact
          />

          {activePrUrl &&
            !isPrMerged &&
            !isArchived &&
            deliverable.isolationType !== "worktree_cleaned" && (
              <CiStatusBadge
                taskId={deliverable.ownerTaskId}
                ciStateOverride={deliverable.ciState}
                compact
              />
            )}
        </div>

        <div className="flex items-center gap-1.5 flex-wrap shrink-0">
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
                  {isWorktree && !isRunning && !isArchived && (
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
                    branchName={deliverable.branchName}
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
              {isWorktree && !isRunning && !isArchived && (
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
          ) : hasRemote && canCreatePr && deliverable.branchName ? (
            <CreatePrPopover
              branchName={deliverable.branchName}
              baseBranch={effectiveBaseBranch}
              targetBranches={gitCtx?.targetBranches}
              defaultTitle={prTitle}
              submitting={creatingPr}
              onConfirm={onCreatePr}
            >
              <button
                type="button"
                data-testid={`create-pr-btn-${deliverable.ownerTaskId}`}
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
                type="button"
                data-testid={`merge-branch-btn-${deliverable.ownerTaskId}`}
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

          {density === "card" &&
            canMerge &&
            !isArchived &&
            onAtomicMergeAndCleanup && (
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
                  data-testid={`card-atomic-merge-btn-${deliverable.ownerTaskId}`}
                  disabled={delivering}
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-emerald-100 bg-emerald-600/85 hover:bg-emerald-500 disabled:opacity-40 transition-colors cursor-pointer"
                >
                  {delivering ? (
                    <Loader2 className="w-3 h-3 animate-spin" />
                  ) : (
                    <GitMerge className="w-3 h-3" />
                  )}
                  <span>{t("delivery.mergeAndCleanupBtn")}</span>
                </button>
              </ConfirmPopover>
            )}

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
            onClick={() =>
              void api.openInIde(deliverable.workdir).catch((err) => {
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
            type="button"
            onClick={() =>
              void api.openInTerminal(deliverable.workdir).catch((err) => {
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
                onClick={() => setMoreMenuOpen((v) => !v)}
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
                      setMoreMenuOpen(false);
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

      {deliverable.workdir && (
        <div
          data-testid="drawer-header-workdir"
          className="flex items-center gap-1.5 min-w-0 text-[11px] text-slate-400"
        >
          <FolderOpen className="w-3 h-3 text-slate-500 shrink-0" />
          <span
            className="font-mono truncate min-w-0"
            title={deliverable.workdir}
          >
            {formatCompactWorkdir(deliverable.workdir)}
          </span>
          <CopyButton
            text={deliverable.workdir}
            title={t("artifactDrawer.copyWorkdir")}
          />
        </div>
      )}
    </div>
  );
};
