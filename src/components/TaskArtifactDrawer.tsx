import React from "react";
import {
  ArrowDown,
  FileDiff,
  FileText,
  Network,
  Paperclip,
  RefreshCw,
  ScrollText,
} from "lucide-react";
import type { ProviderBinaryStatus, Task, TaskEvent } from "../types";
import { useI18n } from "../i18n";
import { selectTaskCiState, useAppStore } from "../store/appStore";
import { isCiFailing, isTaskArchived } from "../utils/status";
import { AgentTimeline } from "./AgentTimeline";
import { CiStatusBadge } from "./CiStatusBadge";
import { TaskChangesPanel } from "./TaskChangesPanel";
import { NativeSwarmPanel } from "./NativeSwarmPanel";
import { SlideDrawer } from "./SlideDrawer";
import {
  type ArtifactTab,
  resolveLatestTaskOutput,
} from "./task-drawer/taskDrawerUtils";
import {
  TaskOutputCopyButton,
  TaskSummaryPanel,
} from "./task-drawer/TaskSummaryPanel";
import { TaskDrawerHeader } from "./task-drawer/TaskDrawerHeader";
import { TaskDrawerActionBar } from "./task-drawer/TaskDrawerActionBar";
import { TaskDrawerFeedbackBanner } from "./task-drawer/TaskDrawerFeedbackBanner";
import { TaskFollowupComposer } from "./task-drawer/TaskFollowupComposer";
import { TaskDrawerFooter } from "./task-drawer/TaskDrawerFooter";
import { useTaskDrawerController } from "./task-drawer/useTaskDrawerController";

export type { ArtifactTab };
export { resolveLatestTaskOutput };

interface TaskArtifactDrawerProps {
  task: Task;
  events: TaskEvent[];
  initialTab?: ArtifactTab;
  stacked?: boolean;
  pinned?: boolean;
  nativeDropEnabled?: boolean;
  onTogglePin?: () => void;
  providers?: ProviderBinaryStatus[];
  onClose: () => void;
  onBackToTeam?: () => void;
  onSwitchToTask?: (taskId: string, tab?: ArtifactTab) => void;
  onRefreshEvents: (taskId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onChangeTaskProvider?: (taskId: string, provider: string) => Promise<void> | void;
  onOpenTeamBoard?: (teamId: string) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onArchiveTask: (
    taskId: string,
    force?: boolean
  ) => void | boolean | Promise<boolean | void>;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteToMaster: (task: Task, hint?: string) => void;
}

export const TaskArtifactDrawer: React.FC<TaskArtifactDrawerProps> = ({
  task,
  events,
  initialTab,
  stacked = false,
  pinned = false,
  nativeDropEnabled = true,
  onTogglePin,
  providers = [],
  onClose,
  onBackToTeam,
  onRefreshEvents,
  onStopTask,
  onResumeTask,
  onChangeTaskProvider,
  onOpenTeamBoard,
  onQuickApprove,
  onQuickMerge,
  onArchiveTask,
  onUnarchiveTask,
  onDeleteTask,
  onQuoteToMaster,
}) => {
  const { t } = useI18n();
  const ciState = useAppStore((s) =>
    selectTaskCiState(s.ciStatesByTask, task.id)
  );
  const ctrl = useTaskDrawerController({
    task,
    initialTab,
    pinned,
    nativeDropEnabled,
    onRefreshEvents,
    onChangeTaskProvider,
    onQuickMerge,
  });

  return (
    <SlideDrawer
      width={
        pinned
          ? stacked
            ? "44vw"
            : "46vw"
          : ctrl.expanded
          ? "min(1280px, 94vw)"
          : stacked
          ? "min(680px, 52vw)"
          : "min(720px, 56vw)"
      }
      pinned={pinned}
      stacked={stacked}
      onClose={onClose}
      onEscape={(requestClose) => {
        if (ctrl.editingTitle) {
          ctrl.cancelTitleRename();
          return;
        }
        if (onBackToTeam && !stacked) {
          onBackToTeam();
        } else {
          requestClose();
        }
      }}
    >
      {({ requestClose }) => (
        <div
          ref={ctrl.drawerContainerRef}
          {...ctrl.imageAttachments.dropHandlers}
          className="relative flex flex-col flex-1 min-h-0"
        >
          {ctrl.imageAttachments.draggingOver && (
            <div className="pointer-events-none absolute inset-2 z-30 rounded-2xl border-2 border-dashed border-indigo-400/75 bg-indigo-950/75 backdrop-blur-[2px] flex flex-col items-center justify-center gap-2 text-indigo-100">
              <Paperclip className="w-7 h-7 text-indigo-300" />
              <p className="text-[13px] font-medium">
                {t("artifactDrawer.dropImagesHint")}
              </p>
            </div>
          )}

          <TaskDrawerHeader
            task={task}
            stacked={stacked}
            pinned={pinned}
            expanded={ctrl.expanded}
            elapsed={ctrl.elapsed}
            editingTitle={ctrl.editingTitle}
            titleDraft={ctrl.titleDraft}
            savingTitle={ctrl.savingTitle}
            titleInputRef={ctrl.titleInputRef}
            onTitleDraftChange={ctrl.setTitleDraft}
            onStartTitleRename={ctrl.startTitleRename}
            onCommitTitleRename={ctrl.commitTitleRename}
            onCancelTitleRename={ctrl.cancelTitleRename}
            onBackToTeam={onBackToTeam}
            onOpenTeamBoard={onOpenTeamBoard}
            onTogglePin={onTogglePin}
            onToggleExpanded={ctrl.toggleExpanded}
            onRequestClose={requestClose}
          />

          <TaskDrawerActionBar
            task={task}
            teamPeerTasks={ctrl.teamPeerTasks}
            providers={providers}
            switchingProvider={ctrl.switchingProvider}
            onChangeProvider={ctrl.handleChangeProvider}
            onOpenTeamBoard={onOpenTeamBoard}
            onStopTask={onStopTask}
            onQuickApprove={onQuickApprove}
            onResumeTask={onResumeTask}
            hasRemote={ctrl.hasRemote}
            activePrUrl={ctrl.activePrUrl}
            isPrMerged={ctrl.isPrMerged}
            isLocallyMerged={ctrl.isLocallyMerged}
            canCreatePr={ctrl.canCreatePr}
            canMerge={ctrl.canMerge}
            canDirectPush={ctrl.canDirectPush}
            effectiveBaseBranch={ctrl.effectiveBaseBranch}
            pushTargetBranch={ctrl.pushTargetBranch}
            gitCtx={ctrl.gitCtx}
            creatingPr={ctrl.creatingPr}
            updatingPr={ctrl.updatingPr}
            merging={ctrl.merging}
            pushing={ctrl.pushing}
            cleaning={ctrl.cleaning}
            moreMenuOpen={ctrl.moreMenuOpen}
            moreMenuRef={ctrl.moreMenuRef}
            onToggleMoreMenu={ctrl.toggleMoreMenu}
            onCloseMoreMenu={ctrl.closeMoreMenu}
            onCreatePr={ctrl.handleCreatePr}
            onUpdatePr={ctrl.handleUpdatePr}
            onMerge={ctrl.handleMerge}
            onDirectPush={ctrl.handleDirectPush}
            onCleanupWorktree={ctrl.handleCleanupWorktree}
          />

          {ciState &&
            isCiFailing(ciState) &&
            !isTaskArchived(task) &&
            task.isolationType !== "worktree_cleaned" &&
            !ctrl.isPrMerged && (
              <div className="px-4 py-2 border-b border-line-subtle bg-panel shrink-0">
                <CiStatusBadge taskId={task.id} ciStateOverride={ciState} />
              </div>
            )}

          {/* Clean Tab Bar */}
          <div className="px-4 h-9 border-b border-line-subtle bg-chrome flex items-center justify-between gap-2 shrink-0">
            <div className="flex items-center gap-1">
              <button
                onClick={() => ctrl.setTab("summary")}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                  ctrl.tab === "summary"
                    ? "bg-indigo-500/20 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200 hover:bg-tint"
                }`}
              >
                <FileText className="w-3.5 h-3.5" />
                {t("artifactDrawer.tabSummary")}
              </button>

              <button
                onClick={() => ctrl.setTab("timeline")}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                  ctrl.tab === "timeline"
                    ? "bg-indigo-500/20 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200 hover:bg-tint"
                }`}
              >
                <ScrollText className="w-3.5 h-3.5" />
                {t("artifactDrawer.tabTimeline")}
                {events.length > 0 && (
                  <span className="text-[10.5px] font-mono text-slate-500">
                    ({events.length})
                  </span>
                )}
              </button>

              {ctrl.nativeSwarm && ctrl.nativeSwarm.agents.length > 0 && (
                <button
                  onClick={() => ctrl.setTab("swarm")}
                  className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                    ctrl.tab === "swarm"
                      ? "bg-indigo-500/20 text-indigo-200"
                      : "text-slate-400 hover:text-slate-200 hover:bg-tint"
                  }`}
                >
                  <Network className="w-3.5 h-3.5" />
                  {t("artifactDrawer.tabSwarm")}
                  <span className="text-[10.5px] font-mono text-slate-500">
                    ({ctrl.nativeSwarm.agents.length})
                  </span>
                </button>
              )}

              <button
                onClick={() => ctrl.setTab("diff")}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                  ctrl.tab === "diff"
                    ? "bg-indigo-500/20 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200 hover:bg-tint"
                }`}
              >
                <FileDiff className="w-3.5 h-3.5" />
                {t("artifactDrawer.tabDiff")}
                {(() => {
                  const hasLiveDiff = (ctrl.diff?.files?.length ?? 0) > 0;
                  const showStats = ctrl.hasDiff || hasLiveDiff;
                  if (!showStats) return null;
                  const displayAdditions = hasLiveDiff
                    ? ctrl.diff!.totalAdditions
                    : task.diffAdditions;
                  const displayDeletions = hasLiveDiff
                    ? ctrl.diff!.totalDeletions
                    : task.diffDeletions;
                  return (
                    <span className="text-[10.5px] font-mono">
                      <span className="text-emerald-400">
                        +{displayAdditions}
                      </span>{" "}
                      <span className="text-rose-400">
                        -{displayDeletions}
                      </span>
                    </span>
                  );
                })()}
              </button>
            </div>

            <div className="flex items-center gap-2 text-[11px] text-slate-500">
              {ctrl.tab === "diff" ? (
                <button
                  onClick={() => {
                    void ctrl.loadDiff();
                    void ctrl.loadGitContext();
                  }}
                  disabled={ctrl.diffLoading}
                  className="inline-flex items-center gap-1 text-slate-400 hover:text-slate-200 cursor-pointer"
                >
                  <RefreshCw
                    className={`w-3 h-3 ${ctrl.diffLoading ? "animate-spin" : ""}`}
                  />
                  {t("artifactDrawer.refreshDiff")}
                </button>
              ) : ctrl.tab === "swarm" ? null : (
                <TaskOutputCopyButton
                  taskId={task.id}
                  finalSummary={task.finalSummary}
                  events={events}
                  label={t("artifactDrawer.copyFullText")}
                />
              )}
            </div>
          </div>

          <TaskDrawerFeedbackBanner
            task={task}
            prResult={ctrl.prResult}
            feedback={ctrl.feedback}
            onDismissPrResult={ctrl.dismissPrResult}
          />

          {/* Main Pure Read-Only Content Area */}
          {ctrl.tab === "diff" ? (
            <TaskChangesPanel
              taskId={task.id}
              diff={ctrl.diff}
              loading={ctrl.diffLoading}
              workdir={task.workdir}
              baseBranch={ctrl.effectiveBaseBranch}
              isolationType={task.isolationType}
              historicalStats={
                ctrl.hasDiff
                  ? {
                      filesCount: task.diffFilesCount,
                      additions: task.diffAdditions,
                      deletions: task.diffDeletions,
                    }
                  : undefined
              }
            />
          ) : ctrl.tab === "swarm" && ctrl.nativeSwarm ? (
            <NativeSwarmPanel
              snapshot={ctrl.nativeSwarm}
              loading={ctrl.swarmLoading}
              onRefresh={() => void ctrl.loadNativeSwarm(true)}
            />
          ) : ctrl.tab === "timeline" ? (
            <div
              key="timeline-panel"
              className="relative flex-1 min-h-0 flex flex-col"
            >
              <div
                ref={ctrl.scrollContainerRef}
                onScroll={ctrl.handleContentScroll}
                data-testid="task-timeline-scroll-container"
                className="flex-1 overflow-y-auto px-5 py-4 min-h-0 scroll-stable no-scroll-anchor"
              >
                <div ref={ctrl.contentContainerRef}>
                  <AgentTimeline
                    task={task}
                    events={events}
                    nowTs={ctrl.nowTs}
                  />
                </div>
              </div>
              {ctrl.showScrollToBottom && (
                <button
                  type="button"
                  onClick={() => ctrl.scrollToBottom({ smooth: true })}
                  className="absolute bottom-3 right-5 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-elevated text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-slate-100 transition-colors cursor-pointer"
                >
                  <ArrowDown className="w-3 h-3" />
                  {t("masterChat.latestMessages")}
                </button>
              )}
            </div>
          ) : (
            <div
              key="summary-panel"
              className="relative flex-1 min-h-0 flex flex-col"
            >
              <div
                ref={ctrl.summaryScrollContainerRef}
                data-testid="task-summary-scroll-container"
                className="flex-1 overflow-y-auto px-6 py-5 min-h-0 scroll-stable no-scroll-anchor"
              >
                <TaskSummaryPanel
                  task={task}
                  events={events}
                  isRunning={ctrl.isRunning}
                  onSwitchToTimeline={ctrl.switchToTimeline}
                />
              </div>
            </div>
          )}

          {!ctrl.isArchived && (
            <TaskFollowupComposer
              isRunning={ctrl.isRunning}
              isSteerMode={ctrl.isSteerMode}
              steerKeyHeld={ctrl.steerKeyHeld}
              queuedFollowups={ctrl.queuedFollowups}
              steeringFollowupId={ctrl.steeringFollowupId}
              followupInput={ctrl.followupInput}
              sendingFollowup={ctrl.sendingFollowup}
              imageAttachments={ctrl.imageAttachments}
              onFollowupInputChange={ctrl.setFollowupInput}
              onSendFollowup={ctrl.handleSendFollowup}
              onSteerQueuedNow={ctrl.handleSteerQueuedNow}
              onCancelQueuedFollowup={ctrl.handleCancelQueuedFollowup}
            />
          )}

          <TaskDrawerFooter
            task={task}
            tab={ctrl.tab}
            isRunning={ctrl.isRunning}
            isArchived={ctrl.isArchived}
            canMerge={ctrl.canMerge}
            delivering={ctrl.delivering}
            cleaning={ctrl.cleaning}
            onAtomicMergeAndCleanup={ctrl.handleAtomicMergeAndCleanup}
            onCleanupWorktree={ctrl.handleCleanupWorktree}
            onArchiveTask={onArchiveTask}
            onUnarchiveTask={onUnarchiveTask}
            onDeleteTask={onDeleteTask}
            onQuoteToMaster={onQuoteToMaster}
            onClose={onClose}
          />
        </div>
      )}
    </SlideDrawer>
  );
};
