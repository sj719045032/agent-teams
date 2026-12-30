import React, { useEffect, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  FolderGit2,
  RefreshCw,
} from "lucide-react";
import type { WorkspaceDeliverable } from "../../types";
import { useI18n } from "../../i18n";
import { TaskChangesPanel } from "../TaskChangesPanel";
import { useWorkspaceGitActions } from "./useWorkspaceGitActions";
import { WorkspaceDeliveryBar } from "./WorkspaceDeliveryBar";

interface WorkspaceDeliverableCardProps {
  deliverable: WorkspaceDeliverable;
  initiallyExpanded: boolean;
  isFocused: boolean;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onRefreshDeliverables: () => void;
}

const WorkspaceDeliverableCard: React.FC<WorkspaceDeliverableCardProps> = ({
  deliverable,
  initiallyExpanded,
  isFocused,
  onQuickMerge,
  onRefreshDeliverables,
}) => {
  const { t } = useI18n();
  const [expanded, setExpanded] = useState(initiallyExpanded);
  const git = useWorkspaceGitActions({
    deliverable,
    activeDiffTab: expanded,
    onQuickMerge,
    onRefreshDeliverables,
  });

  useEffect(() => {
    if (isFocused) setExpanded(true);
  }, [isFocused]);

  const roleLabel = (access: string) => {
    switch (access) {
      case "owner_rw":
        return t("team.workspace.ownerRole");
      case "shared_rw":
        return t("team.workspace.sharedRole");
      default:
        return t("team.workspace.mountedRoRole");
    }
  };

  return (
    <div
      data-testid={`workspace-deliverable-card-${deliverable.ownerTaskId}`}
      className={`rounded-xl border overflow-hidden transition-colors ${
        isFocused
          ? "border-indigo-400/55 bg-card"
          : "border-line-subtle bg-card"
      }`}
    >
      {/* Collapsible Repo Card Header */}
      <div className="px-3.5 py-2.5 bg-card-header flex items-center justify-between gap-2 flex-wrap">
        <button
          type="button"
          onClick={() => setExpanded((v) => !v)}
          className="inline-flex items-center gap-2 min-w-0 cursor-pointer text-left"
        >
          {expanded ? (
            <ChevronDown className="w-3.5 h-3.5 text-indigo-300 shrink-0" />
          ) : (
            <ChevronRight className="w-3.5 h-3.5 text-slate-500 shrink-0" />
          )}
          <FolderGit2 className="w-4 h-4 text-indigo-300 shrink-0" />
          <span className="text-[13px] font-semibold text-slate-100 truncate">
            {deliverable.projectName}
          </span>
          <span className="inline-flex items-center gap-1 text-[11px] font-mono tabular-nums">
            <span className="text-emerald-400">
              +{git.diff?.totalAdditions ?? deliverable.diffAdditions}
            </span>
            <span className="text-rose-400">
              -{git.diff?.totalDeletions ?? deliverable.diffDeletions}
            </span>
          </span>
        </button>

        <div className="flex items-center gap-1.5 flex-wrap">
          {deliverable.participants.map((p) => (
            <span
              key={p.taskId}
              className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] font-mono border ${
                p.access === "mounted_ro"
                  ? "bg-amber-500/10 border-amber-400/25 text-amber-200"
                  : "bg-tint border-line-subtle text-slate-300"
              }`}
            >
              <span>@{p.memberName}</span>
              <span className="text-[9.5px] opacity-75">
                ({roleLabel(p.access)})
              </span>
            </span>
          ))}
          <button
            type="button"
            onClick={() => {
              void git.loadDiff();
              void git.loadGitContext();
            }}
            disabled={git.diffLoading}
            title={t("artifactDrawer.refreshDiff")}
            className="p-1 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint cursor-pointer"
          >
            <RefreshCw
              className={`w-3 h-3 ${git.diffLoading ? "animate-spin" : ""}`}
            />
          </button>
        </div>
      </div>

      {/* Per-Repo Delivery Controls */}
      <WorkspaceDeliveryBar
        deliverable={deliverable}
        density="card"
        defaultPrTitle={`${deliverable.projectName}: ${deliverable.ownerMemberName}`}
        hasRemote={git.hasRemote}
        activePrUrl={git.activePrUrl}
        isPrMerged={git.isPrMerged}
        isLocallyMerged={git.isLocallyMerged}
        canCreatePr={git.canCreatePr}
        canMerge={git.canMerge}
        canDirectPush={git.canDirectPush}
        effectiveBaseBranch={git.effectiveBaseBranch}
        pushTargetBranch={git.pushTargetBranch}
        gitCtx={git.gitCtx}
        creatingPr={git.creatingPr}
        updatingPr={git.updatingPr}
        merging={git.merging}
        delivering={git.delivering}
        pushing={git.pushing}
        cleaning={git.cleaning}
        onCreatePr={git.handleCreatePr}
        onUpdatePr={git.handleUpdatePr}
        onMerge={git.handleMerge}
        onAtomicMergeAndCleanup={git.handleAtomicMergeAndCleanup}
        onDirectPush={git.handleDirectPush}
        onCleanupWorktree={git.handleCleanupWorktree}
      />

      {/* Embedded Changed Files Panel */}
      {expanded && (
        <div className="max-h-[420px] flex flex-col min-h-[160px] overflow-hidden">
          <TaskChangesPanel
            taskId={deliverable.ownerTaskId}
            receiptOverride={deliverable.latestVerification}
            diff={git.diff}
            loading={git.diffLoading}
            workdir={deliverable.workdir}
            branchName={deliverable.branchName}
            baseBranch={git.effectiveBaseBranch}
            isolationType={deliverable.isolationType}
            hideVerificationBadge
            historicalStats={
              deliverable.diffFilesCount > 0 ||
              deliverable.diffAdditions > 0 ||
              deliverable.diffDeletions > 0
                ? {
                    filesCount: deliverable.diffFilesCount,
                    additions: deliverable.diffAdditions,
                    deletions: deliverable.diffDeletions,
                  }
                : undefined
            }
          />
        </div>
      )}
    </div>
  );
};

interface MultiWorkspaceChangesPanelProps {
  deliverables: WorkspaceDeliverable[];
  focusedWorkspaceKey?: string | null;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onRefreshDeliverables: () => void;
}

export const MultiWorkspaceChangesPanel: React.FC<
  MultiWorkspaceChangesPanelProps
> = ({
  deliverables,
  focusedWorkspaceKey,
  onQuickMerge,
  onRefreshDeliverables,
}) => {
  const { t } = useI18n();

  if (deliverables.length === 0) {
    return (
      <div className="flex-1 flex items-center justify-center text-slate-500 text-[13px] px-6 text-center min-h-0">
        {t("team.workspace.noWorkspaces")}
      </div>
    );
  }

  return (
    <div
      data-testid="multi-workspace-changes-panel"
      className="flex-1 overflow-y-auto px-4 py-3 space-y-3 min-h-0 bg-chrome"
    >
      {deliverables.map((d) => (
        <WorkspaceDeliverableCard
          key={d.workspaceKey}
          deliverable={d}
          initiallyExpanded
          isFocused={focusedWorkspaceKey === d.workspaceKey}
          onQuickMerge={onQuickMerge}
          onRefreshDeliverables={onRefreshDeliverables}
        />
      ))}
    </div>
  );
};
