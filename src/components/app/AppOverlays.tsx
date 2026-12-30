import React, { Suspense, lazy } from "react";
import { api } from "../../lib/api";
import type {
  AppSettings,
  ApprovalDecisionAction,
  AttentionInboxSnapshot,
  DeliveryAction,
  HealthStatus,
  ModelInfo,
  PendingApproval,
  Project,
  ProviderBinaryStatus,
  Task,
  TaskEvent,
  TeamDetail,
} from "../../types";
import {
  appStoreActions,
  type AppToast,
  type PreviewFileTarget,
} from "../../store/appStore";
import { useI18n } from "../../i18n";
import { ErrorBoundary } from "../ErrorBoundary";
import { SettingsModal } from "../SettingsModal";
import { ProjectSettingsModal } from "../settings/ProjectSettingsModal";
import { QuickActionsPalette } from "../QuickActionsPalette";
import { OnboardingTour } from "../onboarding";
import type { ArtifactTab } from "../TaskArtifactDrawer";
import type { ComposerPrefill } from "../composer/mentionHelpers";

const LazyTaskArtifactDrawer = lazy(() =>
  import("../TaskArtifactDrawer").then((m) => ({
    default: m.TaskArtifactDrawer,
  }))
);

const LazyTeamBoardDrawer = lazy(() =>
  import("../TeamBoardDrawer").then((m) => ({
    default: m.TeamBoardDrawer,
  }))
);

const LazyFilePreviewDrawer = lazy(() =>
  import("../FilePreviewDrawer").then((m) => ({
    default: m.FilePreviewDrawer,
  }))
);

const LazyAttentionInboxDrawer = lazy(() =>
  import("../AttentionInboxDrawer").then((m) => ({
    default: m.AttentionInboxDrawer,
  }))
);

interface AppOverlaysProps {
  quickActionsOpen: boolean;
  onCloseQuickActions: () => void;
  projects: Project[];
  hasMessages: boolean;
  compact: boolean;
  onOpenAttentionInbox: () => void;
  onArchiveAllDone: (doneTasks: Task[]) => void;
  onDisbandCompletedTeams: (completedTeams: TeamDetail[]) => void;
  onQuoteTeamToMaster: (detail: TeamDetail) => void;
  onQuoteProjectToMaster: (project: Project) => void;
  onConfigureProject: (projectId: string) => void;
  onApplyComposerPrefill: (prefill: ComposerPrefill) => void;
  onSendMaster: (
    text: string,
    attachmentIds: string[],
    skillId?: string | null
  ) => Promise<void>;
  onPromptMaster: (text: string, autoSend?: boolean) => void;
  onPickFolder: () => Promise<void>;
  onToggleCompact: () => void;
  onOpenSettings: () => void;
  onOpenOnboarding: () => void;
  attentionDrawerOpen: boolean;
  onCloseAttentionDrawer: () => void;
  attentionInbox: AttentionInboxSnapshot;
  pendingApprovals: PendingApproval[];
  tasks: Task[];
  onRefreshAttentionInbox: () => Promise<void>;
  onResolveApproval: (
    approvalId: string,
    decision: ApprovalDecisionAction,
    reason?: string,
    answers?: Record<string, string[]>,
    overrides?: Record<string, unknown>
  ) => Promise<void>;
  onRunTaskVerification: (taskId: string) => Promise<void>;
  onDeliverTask: (taskId: string, action: DeliveryAction) => Promise<void>;
  teams: TeamDetail[];
  teamBoardDrawer: { open: boolean; teamId: string | null };
  setTeamBoardDrawer: React.Dispatch<
    React.SetStateAction<{ open: boolean; teamId: string | null }>
  >;
  activeArtifactTask: Task | null;
  inspectedTask: {
    id: string;
    tab?: ArtifactTab;
    returnTeamId?: string | null;
  } | null;
  inspectedTaskEvents: TaskEvent[];
  onCloseInspectedTask: () => void;
  onInspectTask: (
    taskId: string,
    tab?: ArtifactTab,
    returnTeamId?: string | null
  ) => void;
  onOpenTeamBoard: (teamId?: string) => void;
  onRefreshEvents: (taskId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onChangeTaskProvider: (taskId: string, provider: string) => Promise<void>;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => Promise<void>;
  onArchiveTask: (
    taskId: string,
    force?: boolean
  ) => void | boolean | Promise<boolean | void>;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task, hint?: string) => void;
  onPostTeamMessage: (
    teamId: string,
    content: string,
    attachmentIds?: string[]
  ) => Promise<void>;
  onResumeTeam: (teamId: string) => Promise<void> | void;
  onRestoreTeam: (teamId: string) => Promise<void> | void;
  onDisbandTeam: (
    teamId: string,
    force?: boolean
  ) => Promise<boolean | void>;
  previewFile: PreviewFileTarget | null;
  editingProject: Project | null;
  onCloseEditingProject: () => void;
  settingsOpen: boolean;
  onCloseSettings: () => void;
  settings: AppSettings;
  models: ModelInfo[];
  providers: ProviderBinaryStatus[];
  health: HealthStatus | null;
  onRefreshProviders: () => Promise<void>;
  onResetMaster: () => Promise<void>;
  onSyncBackendLocale: (language: string | null) => void;
  showToast: (type: "info" | "success" | "error", text: string) => void;
  effectiveDrawerPinned: boolean;
  canToggleDrawerPin: boolean;
  onToggleDrawerPin: () => void;
  showOnboardingModal: boolean;
  onDismissOnboarding: () => void;
  onboardingModalContent: React.ReactNode;
  tourOpen: boolean;
  tourStep: number;
  onTourStepChange: (step: number) => void;
  onCloseTour: () => void;
  onCompleteTour: () => void;
  toast: AppToast | null;
}

export const AppOverlays: React.FC<AppOverlaysProps> = ({
  quickActionsOpen,
  onCloseQuickActions,
  projects,
  hasMessages,
  compact,
  onOpenAttentionInbox,
  onArchiveAllDone,
  onDisbandCompletedTeams,
  onQuoteTeamToMaster,
  onQuoteProjectToMaster,
  onConfigureProject,
  onApplyComposerPrefill,
  onSendMaster,
  onPromptMaster,
  onPickFolder,
  onToggleCompact,
  onOpenSettings,
  onOpenOnboarding,
  attentionDrawerOpen,
  onCloseAttentionDrawer,
  attentionInbox,
  pendingApprovals,
  tasks,
  onRefreshAttentionInbox,
  onResolveApproval,
  onRunTaskVerification,
  onDeliverTask,
  teams,
  teamBoardDrawer,
  setTeamBoardDrawer,
  activeArtifactTask,
  inspectedTask,
  inspectedTaskEvents,
  onCloseInspectedTask,
  onInspectTask,
  onOpenTeamBoard,
  onRefreshEvents,
  onStopTask,
  onResumeTask,
  onChangeTaskProvider,
  onQuickApprove,
  onQuickMerge,
  onArchiveTask,
  onUnarchiveTask,
  onDeleteTask,
  onQuoteTaskToMaster,
  onPostTeamMessage,
  onResumeTeam,
  onRestoreTeam,
  onDisbandTeam,
  previewFile,
  editingProject,
  onCloseEditingProject,
  settingsOpen,
  onCloseSettings,
  settings,
  models,
  providers,
  health,
  onRefreshProviders,
  onResetMaster,
  onSyncBackendLocale,
  showToast,
  effectiveDrawerPinned,
  canToggleDrawerPin,
  onToggleDrawerPin,
  showOnboardingModal,
  onDismissOnboarding,
  onboardingModalContent,
  tourOpen,
  tourStep,
  onTourStepChange,
  onCloseTour,
  onCompleteTour,
  toast,
}) => {
  const { t } = useI18n();
  const drawerNativeDropEnabled =
    !previewFile && !settingsOpen && !editingProject && !quickActionsOpen;

  return (
    <>
      {showOnboardingModal && (
        <div
          className="fixed inset-0 z-40 flex items-center justify-center bg-black/55 backdrop-blur-[2px] p-4"
          onClick={onDismissOnboarding}
        >
          <div
            className="w-full max-w-[820px] max-h-[88vh] overflow-y-auto rounded-2xl shadow-[0_24px_80px_rgba(0,0,0,0.75)]"
            onClick={(e) => e.stopPropagation()}
          >
            {onboardingModalContent}
          </div>
        </div>
      )}

      {attentionDrawerOpen && (
        <ErrorBoundary
          boundaryName="AttentionInboxDrawer"
          overlay
          fallbackTitle={t("settings.diagnostics.errorBoundaryTitle")}
          retryLabel={t("settings.diagnostics.errorBoundaryRetry")}
          dismissLabel={t("common.actions.close")}
          onDismiss={onCloseAttentionDrawer}
        >
          <Suspense fallback={null}>
            <LazyAttentionInboxDrawer
              inbox={attentionInbox}
              pendingApprovals={pendingApprovals}
              tasks={tasks}
              isTopLayer={
                !activeArtifactTask && !teamBoardDrawer.open && !previewFile
              }
              pinned={effectiveDrawerPinned}
              onTogglePin={canToggleDrawerPin ? onToggleDrawerPin : undefined}
              onClose={onCloseAttentionDrawer}
              onRefresh={onRefreshAttentionInbox}
              onResolveApproval={onResolveApproval}
              onInspectTask={(taskId, tab) => onInspectTask(taskId, tab)}
              onOpenTeamBoard={(teamId) => onOpenTeamBoard(teamId)}
              onRunVerification={onRunTaskVerification}
              onDeliverTask={onDeliverTask}
              onResumeTask={onResumeTask}
              onArchiveTask={onArchiveTask}
              onQuoteTaskToMaster={(task) => {
                onCloseAttentionDrawer();
                onQuoteTaskToMaster(task);
              }}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {teamBoardDrawer.open && (
        <ErrorBoundary
          boundaryName="TeamBoardDrawer"
          overlay
          fallbackTitle={t("settings.diagnostics.errorBoundaryTitle")}
          retryLabel={t("settings.diagnostics.errorBoundaryRetry")}
          dismissLabel={t("common.actions.close")}
          onDismiss={() =>
            setTeamBoardDrawer((prev) => ({ ...prev, open: false }))
          }
        >
          <Suspense fallback={null}>
            <LazyTeamBoardDrawer
              teams={teams}
              activeTeamId={teamBoardDrawer.teamId}
              stacked={attentionDrawerOpen}
              isTopLayer={!activeArtifactTask && !previewFile}
              pinned={effectiveDrawerPinned}
              nativeDropEnabled={drawerNativeDropEnabled}
              onTogglePin={canToggleDrawerPin ? onToggleDrawerPin : undefined}
              onSelectTeam={(tid) =>
                setTeamBoardDrawer({ open: true, teamId: tid })
              }
              onClose={() =>
                setTeamBoardDrawer((prev) => ({ ...prev, open: false }))
              }
              onInspectTask={(taskId, tab) => {
                const sourceTeamId =
                  teamBoardDrawer.teamId ??
                  teams.find((x) => x.members.some((m) => m.id === taskId))
                    ?.team.id ??
                  null;
                onInspectTask(taskId, tab, sourceTeamId);
              }}
              onPostMessage={onPostTeamMessage}
              onResumeTeam={onResumeTeam}
              onRestoreTeam={onRestoreTeam}
              onDisbandTeam={onDisbandTeam}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {activeArtifactTask && (
        <ErrorBoundary
          boundaryName="TaskArtifactDrawer"
          overlay
          fallbackTitle={t("settings.diagnostics.errorBoundaryTitle")}
          retryLabel={t("settings.diagnostics.errorBoundaryRetry")}
          dismissLabel={t("common.actions.close")}
          onDismiss={onCloseInspectedTask}
        >
          <Suspense fallback={null}>
            <LazyTaskArtifactDrawer
              key={`${activeArtifactTask.id}-${inspectedTask?.tab ?? "auto"}`}
              task={activeArtifactTask}
              events={inspectedTaskEvents}
              initialTab={inspectedTask?.tab}
              stacked={teamBoardDrawer.open || attentionDrawerOpen}
              pinned={effectiveDrawerPinned}
              nativeDropEnabled={drawerNativeDropEnabled}
              onTogglePin={canToggleDrawerPin ? onToggleDrawerPin : undefined}
              providers={providers}
              onClose={onCloseInspectedTask}
              onBackToTeam={
                teamBoardDrawer.open
                  ? onCloseInspectedTask
                  : inspectedTask?.returnTeamId
                  ? () => onOpenTeamBoard(inspectedTask.returnTeamId!)
                  : undefined
              }
              onSwitchToTask={(nextId, tab) =>
                onInspectTask(nextId, tab, inspectedTask?.returnTeamId)
              }
              onRefreshEvents={onRefreshEvents}
              onStopTask={onStopTask}
              onResumeTask={onResumeTask}
              onChangeTaskProvider={onChangeTaskProvider}
              onOpenTeamBoard={onOpenTeamBoard}
              onQuickApprove={onQuickApprove}
              onQuickMerge={onQuickMerge}
              onArchiveTask={onArchiveTask}
              onUnarchiveTask={onUnarchiveTask}
              onDeleteTask={onDeleteTask}
              onQuoteToMaster={onQuoteTaskToMaster}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {previewFile && (
        <ErrorBoundary
          boundaryName="FilePreviewDrawer"
          overlay
          fallbackTitle={t("settings.diagnostics.errorBoundaryTitle")}
          retryLabel={t("settings.diagnostics.errorBoundaryRetry")}
          dismissLabel={t("common.actions.close")}
          onDismiss={() => appStoreActions.setPreviewFile(null)}
        >
          <Suspense fallback={null}>
            <LazyFilePreviewDrawer
              key={`${previewFile.path}::${previewFile.baseDir ?? ""}`}
              target={previewFile}
              onClose={() => appStoreActions.setPreviewFile(null)}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {editingProject && (
        <ErrorBoundary
          boundaryName="ProjectSettingsModal"
          overlay
          fallbackTitle={t("settings.diagnostics.errorBoundaryTitle")}
          retryLabel={t("settings.diagnostics.errorBoundaryRetry")}
          dismissLabel={t("common.actions.close")}
          onDismiss={onCloseEditingProject}
        >
          <ProjectSettingsModal
            project={editingProject}
            globalAutonomyLevel={settings.defaultAutonomyLevel ?? "milestone"}
            onClose={onCloseEditingProject}
          />
        </ErrorBoundary>
      )}

      {settingsOpen && (
        <ErrorBoundary
          boundaryName="SettingsModal"
          overlay
          fallbackTitle={t("settings.diagnostics.errorBoundaryTitle")}
          retryLabel={t("settings.diagnostics.errorBoundaryRetry")}
          dismissLabel={t("common.actions.close")}
          onDismiss={onCloseSettings}
        >
          <SettingsModal
            settings={settings}
            models={models}
            providers={providers}
            logFile={health?.logFile}
            onRefreshModels={async () => {
              const refreshed = await api.listAvailableModels(true);
              appStoreActions.setAvailableModels(refreshed);
              showToast(
                "success",
                t("common.toast.modelsRefreshed", { count: refreshed.length })
              );
            }}
            onRefreshProviders={onRefreshProviders}
            onClose={onCloseSettings}
            onSaved={(s) => {
              appStoreActions.setSettings(s);
              if (s.language) onSyncBackendLocale(s.language);
              api.checkHealth().then(appStoreActions.setHealth).catch(() => {});
              api
                .detectProviders()
                .then(appStoreActions.setProviders)
                .catch(() => {});
              showToast("success", t("common.toast.settingsSaved"));
            }}
            onResetMaster={onResetMaster}
            onToast={showToast}
          />
        </ErrorBoundary>
      )}

      <OnboardingTour
        open={tourOpen}
        stepIndex={tourStep}
        onStepChange={onTourStepChange}
        onClose={onCloseTour}
        onComplete={onCompleteTour}
      />

      {quickActionsOpen && (
        <ErrorBoundary
          boundaryName="QuickActionsPalette"
          overlay
          fallbackTitle={t("settings.diagnostics.errorBoundaryTitle")}
          retryLabel={t("settings.diagnostics.errorBoundaryRetry")}
          dismissLabel={t("common.actions.close")}
          onDismiss={onCloseQuickActions}
        >
          <QuickActionsPalette
            open={quickActionsOpen}
            onClose={onCloseQuickActions}
            attentionInbox={attentionInbox}
            tasks={tasks}
            teams={teams}
            projects={projects}
            pendingApprovals={pendingApprovals}
            hasMessages={hasMessages}
            compact={compact}
            onOpenAttentionInbox={onOpenAttentionInbox}
            onInspectTask={(taskId, tab) => onInspectTask(taskId, tab)}
            onOpenTeamBoard={(teamId) => onOpenTeamBoard(teamId)}
            onResolveApproval={onResolveApproval}
            onRunTaskVerification={onRunTaskVerification}
            onStopTask={onStopTask}
            onResumeTask={onResumeTask}
            onQuickApprove={onQuickApprove}
            onArchiveAllDone={onArchiveAllDone}
            onResumeTeam={onResumeTeam}
            onDisbandCompletedTeams={onDisbandCompletedTeams}
            onQuoteTaskToMaster={(task) => onQuoteTaskToMaster(task)}
            onQuoteTeamToMaster={onQuoteTeamToMaster}
            onQuoteProjectToMaster={onQuoteProjectToMaster}
            onConfigureProject={onConfigureProject}
            onApplyComposerPrefill={onApplyComposerPrefill}
            onSendMaster={onSendMaster}
            onPromptMaster={onPromptMaster}
            onPickFolder={onPickFolder}
            onResetMaster={onResetMaster}
            onToggleCompact={onToggleCompact}
            onOpenSettings={onOpenSettings}
            onOpenOnboarding={onOpenOnboarding}
          />
        </ErrorBoundary>
      )}

      {toast && (
        <button
          type="button"
          role="status"
          aria-live="polite"
          onClick={() => appStoreActions.dismissToast(toast.id)}
          className={`fixed bottom-5 right-5 z-50 inline-flex items-center gap-2.5 px-4 py-2.5 rounded-xl text-[12.5px] font-medium shadow-xl border transition-all cursor-pointer hover:brightness-110 text-left max-w-[420px] ${
            toast.type === "success"
              ? "bg-emerald-950/95 text-emerald-200 border-emerald-500/35"
              : toast.type === "error"
              ? "bg-rose-950/95 text-rose-200 border-rose-500/35"
              : "bg-elevated text-slate-200 border-indigo-400/30"
          }`}
        >
          <span className="leading-snug">{toast.text}</span>
          <span
            aria-hidden="true"
            className="text-[14px] leading-none opacity-60 hover:opacity-100 shrink-0"
          >
            ×
          </span>
        </button>
      )}
    </>
  );
};
