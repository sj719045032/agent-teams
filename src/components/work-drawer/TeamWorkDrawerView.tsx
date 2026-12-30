import React from "react";
import {
  ArrowDown,
  FileDiff,
  FileText,
  FolderGit2,
  Loader2,
  MessageSquare,
  Network,
  Paperclip,
  RefreshCw,
  ScrollText,
  Users,
} from "lucide-react";
import type {
  ProviderBinaryStatus,
  Task,
  TaskEvent,
  TeamDetail,
} from "../../types";
import { useI18n } from "../../i18n";
import { SlideDrawer } from "../SlideDrawer";
import { TeamMessageList } from "../team-board/TeamMessageList";
import { AgentTimeline } from "../AgentTimeline";
import { NativeSwarmPanel } from "../NativeSwarmPanel";
import { TaskChangesPanel } from "../TaskChangesPanel";
import { TaskDrawerFeedbackBanner } from "../task-drawer/TaskDrawerFeedbackBanner";
import { TaskFollowupComposer } from "../task-drawer/TaskFollowupComposer";
import { TeamDrawerHeader } from "./TeamDrawerHeader";
import { TeamMemberSwitcherStrip } from "./TeamMemberSwitcherStrip";
import { WorkspaceDeliveryBar } from "./WorkspaceDeliveryBar";
import { MultiWorkspaceSummaryStrip } from "./MultiWorkspaceSummaryStrip";
import { TeamConclusionPanel } from "./TeamConclusionPanel";
import { MultiWorkspaceChangesPanel } from "./MultiWorkspaceChangesPanel";
import { TeamBoardComposer } from "./TeamBoardComposer";
import { TeamDrawerFooter } from "./TeamDrawerFooter";
import { useTeamWorkDrawerController } from "./useTeamWorkDrawerController";
import type { WorkDrawerTab } from "./types";

export interface TeamWorkDrawerViewProps {
  teams: TeamDetail[];
  teamId: string | null;
  initialMemberId?: string | null;
  initialTab?: WorkDrawerTab;
  navSeq?: number;
  eventsByTaskId?: TaskEvent[];
  inspectedMemberId?: string | null;
  onSelectMemberId?: (memberId: string | null) => void;
  onSelectTab?: (tab: WorkDrawerTab) => void;
  stacked?: boolean;
  isTopLayer?: boolean;
  pinned?: boolean;
  nativeDropEnabled?: boolean;
  providers?: ProviderBinaryStatus[];
  onTogglePin?: () => void;
  onClose: () => void;
  onRefreshEvents?: (taskId: string) => void;
  onPostMessage: (
    teamId: string,
    content: string,
    attachmentIds?: string[]
  ) => Promise<void>;
  onResumeTeam?: (teamId: string) => Promise<void> | void;
  onRestoreTeam?: (teamId: string) => Promise<void> | void;
  onDisbandTeam: (
    teamId: string,
    force?: boolean
  ) => Promise<boolean | void>;
  onStopTask?: (taskId: string) => void;
  onResumeTask?: (task: Task) => void;
  onChangeTaskProvider?: (
    taskId: string,
    provider: string
  ) => Promise<void> | void;
  onQuickApprove?: (taskId: string) => void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onQuoteTeamToMaster?: (detail: TeamDetail) => void;
}

export const TeamWorkDrawerView: React.FC<TeamWorkDrawerViewProps> = ({
  teams,
  teamId,
  initialMemberId = null,
  initialTab,
  navSeq,
  eventsByTaskId = [],
  inspectedMemberId,
  onSelectMemberId,
  onSelectTab,
  stacked = false,
  isTopLayer = true,
  pinned = false,
  nativeDropEnabled = true,
  providers = [],
  onTogglePin,
  onClose,
  onRefreshEvents,
  onPostMessage,
  onResumeTeam,
  onRestoreTeam,
  onDisbandTeam,
  onStopTask,
  onResumeTask,
  onChangeTaskProvider,
  onQuickApprove,
  onQuickMerge,
  onQuoteTeamToMaster,
}) => {
  const { t } = useI18n();
  const ctrl = useTeamWorkDrawerController({
    teams,
    teamId,
    initialMemberId,
    initialTab,
    navSeq,
    inspectedMemberId,
    onSelectMemberId,
    onSelectTab,
    isTopLayer,
    pinned,
    nativeDropEnabled,
    onRefreshEvents,
    onPostMessage,
    onChangeTaskProvider,
    onQuickMerge,
  });

  const singleOwnerTask =
    ctrl.singleDeliverable && ctrl.current
      ? ctrl.current.members.find(
          (m) => m.id === ctrl.singleDeliverable!.ownerTaskId
        ) ?? null
      : null;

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
          : "min(760px, 60vw)"
      }
      pinned={pinned}
      stacked={stacked}
      covered={!isTopLayer}
      isTopLayer={isTopLayer}
      onClose={onClose}
    >
      {({ requestClose }) => (
        <div
          ref={ctrl.drawerContainerRef}
          {...(ctrl.showBoardComposer
            ? ctrl.boardAttachments.dropHandlers
            : ctrl.memberAttachments.dropHandlers)}
          data-testid="work-drawer-team"
          className="relative flex flex-col flex-1 min-h-0"
        >
          {(ctrl.boardAttachments.draggingOver ||
            ctrl.memberAttachments.draggingOver) && (
            <div className="pointer-events-none absolute inset-2 z-30 rounded-2xl border-2 border-dashed border-indigo-400/75 bg-indigo-950/75 backdrop-blur-[2px] flex flex-col items-center justify-center gap-2 text-indigo-100">
              <Paperclip className="w-7 h-7 text-indigo-300" />
              <p className="text-[13px] font-medium">
                {ctrl.showBoardComposer
                  ? t("team.dropImagesHint")
                  : t("artifactDrawer.dropImagesHint")}
              </p>
            </div>
          )}

          {/* 1. Unified Header */}
          <TeamDrawerHeader
            current={ctrl.current}
            disbandPreflight={ctrl.currentDisbandPreflight}
            pinned={pinned}
            expanded={ctrl.expanded}
            onTogglePin={onTogglePin}
            onToggleExpanded={ctrl.toggleExpanded}
            onRequestClose={requestClose}
            onResumeTeam={onResumeTeam}
            onDisbandTeam={onDisbandTeam}
          />

          {!ctrl.current ? (
            <div className="flex-1 flex flex-col items-center justify-center text-slate-400 text-[13px] px-6 text-center gap-2">
              {ctrl.loadingRemote ||
              (Boolean(teamId) &&
                !ctrl.teamInStore &&
                ctrl.remoteFailedTeamId !== teamId) ? (
                <>
                  <Loader2 className="w-6 h-6 text-indigo-400 animate-spin" />
                  <p>{t("team.loadingTeamDetail")}</p>
                </>
              ) : (
                <>
                  <Users className="w-8 h-8 text-slate-600" />
                  <p>{t("team.empty")}</p>
                </>
              )}
            </div>
          ) : (
            <>
              {/* 2. Member Switcher Strip */}
              <TeamMemberSwitcherStrip
                teamDetail={ctrl.current}
                activeMemberId={ctrl.activeMemberId}
                providers={providers}
                switchingProvider={ctrl.switchingProvider}
                onSelectMember={ctrl.handleSelectMember}
                onInsertMention={
                  ctrl.canPostBoard ? ctrl.insertMention : undefined
                }
                onStopTask={onStopTask}
                onQuickApprove={onQuickApprove}
                onResumeTask={onResumeTask}
                onChangeProvider={
                  onChangeTaskProvider
                    ? ctrl.handleChangeMemberProvider
                    : undefined
                }
              />

              {/* 3. Workspace & Delivery Bar (Single vs Multi-Workspace Strip) */}
              {ctrl.singleDeliverable ? (
                <WorkspaceDeliveryBar
                  deliverable={ctrl.singleDeliverable}
                  density="bar"
                  defaultPrTitle={ctrl.current.team.title}
                  hasRemote={ctrl.singleGit.hasRemote}
                  activePrUrl={ctrl.singleGit.activePrUrl}
                  isPrMerged={ctrl.singleGit.isPrMerged}
                  isLocallyMerged={ctrl.singleGit.isLocallyMerged}
                  canCreatePr={ctrl.singleGit.canCreatePr}
                  canMerge={ctrl.singleGit.canMerge}
                  canDirectPush={ctrl.singleGit.canDirectPush}
                  effectiveBaseBranch={ctrl.singleGit.effectiveBaseBranch}
                  pushTargetBranch={ctrl.singleGit.pushTargetBranch}
                  gitCtx={ctrl.singleGit.gitCtx}
                  creatingPr={ctrl.singleGit.creatingPr}
                  updatingPr={ctrl.singleGit.updatingPr}
                  merging={ctrl.singleGit.merging}
                  delivering={ctrl.singleGit.delivering}
                  pushing={ctrl.singleGit.pushing}
                  cleaning={ctrl.singleGit.cleaning}
                  onCreatePr={ctrl.singleGit.handleCreatePr}
                  onUpdatePr={ctrl.singleGit.handleUpdatePr}
                  onMerge={ctrl.singleGit.handleMerge}
                  onAtomicMergeAndCleanup={
                    ctrl.singleGit.handleAtomicMergeAndCleanup
                  }
                  onDirectPush={ctrl.singleGit.handleDirectPush}
                  onCleanupWorktree={ctrl.singleGit.handleCleanupWorktree}
                  leadingSlot={
                    <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-indigo-500/18 text-indigo-200 text-[10.5px] font-medium shrink-0">
                      <FolderGit2 className="w-3 h-3" />
                      {ctrl.singleDeliverable.projectName}
                    </span>
                  }
                />
              ) : ctrl.isMultiWorkspace ? (
                <MultiWorkspaceSummaryStrip
                  deliverables={ctrl.deliverables}
                  isDiffTab={ctrl.tab === "diff"}
                  focusedWorkspaceKey={ctrl.focusedWorkspaceKey}
                  onFocusWorkspace={ctrl.handleFocusWorkspace}
                />
              ) : null}

              {/* 4. Unified Tab Bar */}
              <div className="px-4 h-9 border-b border-line-subtle bg-chrome flex items-center justify-between gap-2 shrink-0">
                <div className="flex items-center gap-1 overflow-x-auto">
                  <button
                    type="button"
                    data-testid="work-drawer-tab-summary"
                    onClick={() => ctrl.setTab("summary")}
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer shrink-0 ${
                      ctrl.tab === "summary"
                        ? "bg-indigo-500/20 text-indigo-200"
                        : "text-slate-400 hover:text-slate-200 hover:bg-tint"
                    }`}
                  >
                    <FileText className="w-3.5 h-3.5" />
                    {t("artifactDrawer.tabSummary")}
                  </button>

                  <button
                    type="button"
                    data-testid="work-drawer-tab-board"
                    onClick={() => ctrl.setTab("board")}
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer shrink-0 ${
                      ctrl.tab === "board"
                        ? "bg-indigo-500/20 text-indigo-200"
                        : "text-slate-400 hover:text-slate-200 hover:bg-tint"
                    }`}
                  >
                    <MessageSquare className="w-3.5 h-3.5" />
                    {t("team.tabBoard")}
                    {ctrl.current.messages.length > 0 && (
                      <span className="text-[10.5px] font-mono text-slate-500">
                        ({ctrl.current.messages.length})
                      </span>
                    )}
                  </button>

                  {ctrl.timelineMember && (
                    <button
                      type="button"
                      data-testid="work-drawer-tab-timeline"
                      onClick={() =>
                        ctrl.handleInspectMemberTimeline(
                          ctrl.timelineMember!.id
                        )
                      }
                      className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer shrink-0 ${
                        ctrl.tab === "timeline"
                          ? "bg-indigo-500/20 text-indigo-200"
                          : "text-slate-400 hover:text-slate-200 hover:bg-tint"
                      }`}
                    >
                      <ScrollText className="w-3.5 h-3.5" />
                      {t("artifactDrawer.tabTimeline")}
                      {ctrl.timelineMember.memberName && (
                        <span className="text-[10.5px] font-mono text-slate-400">
                          @{ctrl.timelineMember.memberName}
                        </span>
                      )}
                    </button>
                  )}

                  {ctrl.nativeSwarm && ctrl.nativeSwarm.agents.length > 0 && (
                    <button
                      type="button"
                      onClick={() => ctrl.setTab("swarm")}
                      className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer shrink-0 ${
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
                    type="button"
                    data-testid="work-drawer-tab-diff"
                    onClick={() => ctrl.setTab("diff")}
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer shrink-0 ${
                      ctrl.tab === "diff"
                        ? "bg-indigo-500/20 text-indigo-200"
                        : "text-slate-400 hover:text-slate-200 hover:bg-tint"
                    }`}
                  >
                    <FileDiff className="w-3.5 h-3.5" />
                    {ctrl.isMultiWorkspace
                      ? t("team.tabChangesAndDelivery")
                      : t("artifactDrawer.tabDiff")}
                    {ctrl.totalDiffStats.hasAny && (
                      <span className="text-[10.5px] font-mono">
                        <span className="text-emerald-400">
                          +{ctrl.totalDiffStats.add}
                        </span>{" "}
                        <span className="text-rose-400">
                          -{ctrl.totalDiffStats.del}
                        </span>
                      </span>
                    )}
                  </button>
                </div>

                {ctrl.tab === "diff" &&
                  !ctrl.isMultiWorkspace &&
                  ctrl.singleDeliverable && (
                    <button
                      type="button"
                      onClick={() => {
                        void ctrl.singleGit.loadDiff();
                        void ctrl.singleGit.loadGitContext();
                        ctrl.loadDeliverables();
                      }}
                      disabled={ctrl.singleGit.diffLoading}
                      className="inline-flex items-center gap-1 text-[11px] text-slate-400 hover:text-slate-200 cursor-pointer shrink-0"
                    >
                      <RefreshCw
                        className={`w-3 h-3 ${
                          ctrl.singleGit.diffLoading ? "animate-spin" : ""
                        }`}
                      />
                      {t("artifactDrawer.refreshDiff")}
                    </button>
                  )}
              </div>

              {singleOwnerTask && (
                <TaskDrawerFeedbackBanner
                  task={singleOwnerTask}
                  prResult={ctrl.singleGit.prResult}
                  feedback={ctrl.feedback}
                  onDismissPrResult={ctrl.singleGit.dismissPrResult}
                />
              )}

              {/* 5. Tab Content Area */}
              {ctrl.tab === "diff" ? (
                ctrl.isMultiWorkspace ? (
                  <MultiWorkspaceChangesPanel
                    deliverables={ctrl.deliverables}
                    focusedWorkspaceKey={ctrl.focusedWorkspaceKey}
                    onQuickMerge={onQuickMerge}
                    onRefreshDeliverables={ctrl.loadDeliverables}
                  />
                ) : ctrl.singleDeliverable ? (
                  <TaskChangesPanel
                    taskId={ctrl.singleDeliverable.ownerTaskId}
                    receiptOverride={ctrl.singleDeliverable.latestVerification}
                    diff={ctrl.singleGit.diff}
                    loading={ctrl.singleGit.diffLoading}
                    workdir={ctrl.singleDeliverable.workdir}
                    branchName={ctrl.singleDeliverable.branchName}
                    baseBranch={ctrl.singleGit.effectiveBaseBranch}
                    isolationType={ctrl.singleDeliverable.isolationType}
                    historicalStats={
                      ctrl.singleDeliverable.diffFilesCount > 0 ||
                      ctrl.singleDeliverable.diffAdditions > 0 ||
                      ctrl.singleDeliverable.diffDeletions > 0
                        ? {
                            filesCount: ctrl.singleDeliverable.diffFilesCount,
                            additions: ctrl.singleDeliverable.diffAdditions,
                            deletions: ctrl.singleDeliverable.diffDeletions,
                          }
                        : undefined
                    }
                  />
                ) : (
                  <div className="flex-1 flex items-center justify-center text-slate-500 text-[13px]">
                    {t("team.workspace.noWorkspaces")}
                  </div>
                )
              ) : ctrl.tab === "swarm" && ctrl.nativeSwarm ? (
                <NativeSwarmPanel
                  snapshot={ctrl.nativeSwarm}
                  loading={ctrl.swarmLoading}
                  onRefresh={ctrl.handleRefreshNativeSwarm}
                />
              ) : ctrl.tab === "timeline" && ctrl.timelineMember ? (
                <div className="relative flex-1 min-h-0 flex flex-col">
                  <div
                    ref={ctrl.timelineScrollRef}
                    onScroll={ctrl.handleTimelineScroll}
                    data-testid="team-member-timeline-scroll-container"
                    className="flex-1 overflow-y-auto px-5 py-4 min-h-0 scroll-stable no-scroll-anchor"
                  >
                    <div ref={ctrl.timelineContentRef}>
                      <AgentTimeline
                        task={ctrl.timelineMember}
                        events={eventsByTaskId}
                        nowTs={ctrl.nowTs}
                      />
                    </div>
                  </div>
                  {ctrl.showTimelineScrollToBottom && (
                    <button
                      type="button"
                      onClick={() =>
                        ctrl.scrollTimelineToBottom({ smooth: true })
                      }
                      className="absolute bottom-3 right-5 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-elevated text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-slate-100 transition-colors cursor-pointer"
                    >
                      <ArrowDown className="w-3 h-3" />
                      {t("masterChat.latestMessages")}
                    </button>
                  )}
                </div>
              ) : ctrl.tab === "board" ? (
                <TeamMessageList
                  messages={ctrl.current.messages}
                  scrollContainerRef={ctrl.boardScrollRef}
                  contentContainerRef={ctrl.boardContentRef}
                  onScroll={ctrl.handleBoardScroll}
                  showScrollToBottom={ctrl.showBoardScrollToBottom}
                  onScrollToBottom={() =>
                    ctrl.scrollBoardToBottom({ smooth: true })
                  }
                />
              ) : (
                <div
                  data-testid="team-summary-scroll-container"
                  className="flex-1 overflow-y-auto px-6 py-5 min-h-0 scroll-stable no-scroll-anchor"
                >
                  <TeamConclusionPanel
                    teamDetail={ctrl.current}
                    deliverables={ctrl.deliverables}
                    onSwitchToBoard={() => ctrl.setTab("board")}
                    onSwitchToChanges={(wsKey) => {
                      if (wsKey) ctrl.setFocusedWorkspaceKey(wsKey);
                      ctrl.setTab("diff");
                    }}
                    onInspectMemberTimeline={ctrl.handleInspectMemberTimeline}
                  />
                </div>
              )}

              {/* 6. Contextual Composer */}
              {ctrl.showBoardComposer && (
                <TeamBoardComposer
                  input={ctrl.boardInput}
                  sending={ctrl.sendingBoard}
                  inputRef={ctrl.boardInputRef}
                  attachments={ctrl.boardAttachments}
                  onInputChange={ctrl.setBoardInput}
                  onSubmit={ctrl.handleBoardSubmit}
                />
              )}

              {ctrl.showMemberFollowupComposer && ctrl.timelineMember && (
                <TaskFollowupComposer
                  isRunning={Boolean(ctrl.timelineMemberFlags?.isRunning)}
                  isSteerMode={
                    Boolean(ctrl.timelineMemberFlags?.isRunning) &&
                    ctrl.steerKeyHeld
                  }
                  steerKeyHeld={ctrl.steerKeyHeld}
                  queuedFollowups={ctrl.queuedFollowups}
                  steeringFollowupId={ctrl.steeringFollowupId}
                  followupInput={ctrl.followupInput}
                  sendingFollowup={ctrl.sendingFollowup}
                  imageAttachments={ctrl.memberAttachments}
                  onFollowupInputChange={ctrl.setFollowupInput}
                  onSendFollowup={ctrl.handleSendFollowup}
                  onSteerQueuedNow={ctrl.handleSteerQueuedNow}
                  onCancelQueuedFollowup={ctrl.handleCancelQueuedFollowup}
                />
              )}

              {/* 7. Team Footer */}
              <TeamDrawerFooter
                current={ctrl.current}
                deliverablesCount={ctrl.deliverables.length}
                singleDeliverable={ctrl.singleDeliverable}
                canMergeSingle={ctrl.singleGit.canMerge}
                deliveringSingle={ctrl.singleGit.delivering}
                onAtomicMergeAndCleanupSingle={
                  ctrl.singleGit.handleAtomicMergeAndCleanup
                }
                onRestoreTeam={onRestoreTeam}
                onQuoteTeamToMaster={onQuoteTeamToMaster}
                onClose={onClose}
              />
            </>
          )}
        </div>
      )}
    </SlideDrawer>
  );
};
