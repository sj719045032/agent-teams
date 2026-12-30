import React, {
  Profiler,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { api } from "./lib/api";
import { appUpdater } from "./lib/appUpdater";
import type { AppSettings, UiActionEvent } from "./types";
import {
  appStoreActions,
  selectAttentionInbox,
  selectStandaloneTaskCounts,
  useAppStore,
} from "./store/appStore";
import { useBackendBridge } from "./hooks/useBackendBridge";
import { useStartupRecovery } from "./hooks/useStartupRecovery";
import { useAppCommands } from "./hooks/useAppCommands";
import { useInspectedTaskEvents } from "./hooks/useInspectedTaskEvents";
import { useFrontendObservability } from "./hooks/useFrontendObservability";
import { I18nProvider, useI18n, type Locale } from "./i18n";
import { TopBar } from "./components/TopBar";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { AppStatusBanners } from "./components/app/AppStatusBanners";
import { AppOverlays } from "./components/app/AppOverlays";
import { MasterChat } from "./components/MasterChat";
import type { ComposerPrefill } from "./components/composer/mentionHelpers";
import { OnboardingQuickstart, useOnboarding } from "./components/onboarding";
import type { ArtifactTab } from "./components/TaskArtifactDrawer";
import { normalizeArtifactTab } from "./components/task-drawer/taskDrawerUtils";
import type { ActiveWorkDrawer, WorkDrawerTab } from "./components/WorkDrawer";
import { resolveDefaultTeamMemberId } from "./components/work-drawer/types";
import type { WidgetContext } from "./components/widgets/WidgetRegistry";
import {
  AUTO_SPLIT_MIN_WIDTH_PX,
  DEFAULT_SPLIT_WIDTH_VW,
  SPLIT_WIDTH_CSS_VAR,
  hasExplicitSplitPinnedPreference,
  initSplitWidthCssVar,
  loadSplitPinnedPreference,
  saveSplitPinnedPreference,
} from "./utils/splitPaneWidth";

initSplitWidthCssVar();

interface AppWorkspaceProps {
  onSyncBackendLocale: (language: string | null) => void;
  persistLocaleRef: React.MutableRefObject<((locale: Locale) => void) | null>;
}

function AppWorkspace({
  onSyncBackendLocale,
  persistLocaleRef,
}: AppWorkspaceProps) {
  const { t } = useI18n();
  const projects = useAppStore((s) => s.projects);
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);
  const attentionInbox = useAppStore(selectAttentionInbox);
  const messages = useAppStore((s) => s.masterMessages);
  const settings = useAppStore((s) => s.settings);
  const health = useAppStore((s) => s.health);
  const toasts = useAppStore((s) => s.toasts);
  const models = useAppStore((s) => s.availableModels);
  const providers = useAppStore((s) => s.providers);
  const previewFile = useAppStore((s) => s.previewFile);

  const [attentionDrawerOpen, setAttentionDrawerOpen] = useState(false);
  const [compact, setCompact] = useState(false);
  const [activeWorkDrawer, setActiveWorkDrawer] =
    useState<ActiveWorkDrawer>(null);
  const workDrawerNavSeqRef = useRef(0);
  const inspectedEventTaskId = useMemo(() => {
    if (!activeWorkDrawer) return null;
    if (activeWorkDrawer.kind === "task") return activeWorkDrawer.taskId;
    if (activeWorkDrawer.memberId) return activeWorkDrawer.memberId;
    const teamDetail = teams.find((x) => x.team.id === activeWorkDrawer.teamId);
    return teamDetail ? resolveDefaultTeamMemberId(teamDetail.members) : null;
  }, [activeWorkDrawer, teams]);
  const { inspectedTaskEvents, loadTaskEvents, handleBridgeTaskEvent } =
    useInspectedTaskEvents(inspectedEventTaskId);
  const [healthDismissed, setHealthDismissed] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [editingProjectId, setEditingProjectId] = useState<string | null>(null);
  const [chatPrefill, setChatPrefill] = useState<
    string | ComposerPrefill | undefined
  >(undefined);
  const [drawerPinned, setDrawerPinned] = useState(() =>
    loadSplitPinnedPreference()
  );
  const [isWideViewport, setIsWideViewport] = useState(() =>
    typeof window !== "undefined" ? window.innerWidth >= 1180 : false
  );
  const toast = toasts.length > 0 ? toasts[toasts.length - 1] : null;

  useEffect(() => {
    if (typeof window === "undefined") return;
    const mqWide = window.matchMedia("(min-width: 1180px)");
    const mqAutoSplit = window.matchMedia(
      `(min-width: ${AUTO_SPLIT_MIN_WIDTH_PX}px)`
    );
    const syncWide = () => setIsWideViewport(mqWide.matches);
    const syncAutoSplit = () => {
      if (!hasExplicitSplitPinnedPreference()) {
        setDrawerPinned(mqAutoSplit.matches);
      }
    };
    syncWide();
    syncAutoSplit();
    mqWide.addEventListener("change", syncWide);
    mqAutoSplit.addEventListener("change", syncAutoSplit);
    return () => {
      mqWide.removeEventListener("change", syncWide);
      mqAutoSplit.removeEventListener("change", syncAutoSplit);
    };
  }, []);

  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const compactRef = useRef(compact);
  compactRef.current = compact;
  const attentionDrawerOpenRef = useRef(attentionDrawerOpen);
  attentionDrawerOpenRef.current = attentionDrawerOpen;
  const activeWorkDrawerRef = useRef(activeWorkDrawer);
  activeWorkDrawerRef.current = activeWorkDrawer;
  const tasksRef = useRef(tasks);
  tasksRef.current = tasks;
  const teamsRef = useRef(teams);
  teamsRef.current = teams;
  const tRef = useRef(t);
  tRef.current = t;

  const onboarding = useOnboarding({
    projects,
    tasks,
    health,
    providers,
    messages,
    settings,
  });

  const showToast = useCallback(
    (type: "info" | "success" | "error", text: string) => {
      appStoreActions.pushToast({ type, text });
    },
    []
  );

  useEffect(() => {
    if (!toast) return;
    const id = toast.id;
    const timer = setTimeout(() => {
      appStoreActions.dismissToast(id);
    }, 4200);
    return () => clearTimeout(timer);
  }, [toast?.id]);

  const {
    startupRecovery,
    resumingInterrupted,
    handleResumeInterruptedWork,
    handleDismissStartupRecovery,
  } = useStartupRecovery(showToast);

  const commands = useAppCommands({
    settings,
    pendingApprovals,
    showToast,
    setChatPrefill,
    onSyncBackendLocale,
  });

  useEffect(() => {
    persistLocaleRef.current = (nextLocale: Locale) => {
      const current = settingsRef.current;
      if (current.language === nextLocale) return;
      const nextSettings: AppSettings = { ...current, language: nextLocale };
      appStoreActions.setSettings(nextSettings);
      api
        .saveSettings(nextSettings)
        .then((saved) => appStoreActions.setSettings(saved))
        .catch((e) => showToast("error", String(e)));
    };
    return () => {
      persistLocaleRef.current = null;
    };
  }, [persistLocaleRef, showToast]);

  const openTaskInUnifiedDrawer = useCallback(
    (taskId: string, tab?: ArtifactTab, returnTeamId?: string | null) => {
      if (compactRef.current) {
        setCompact(false);
        void api.setCompactMode(false);
      }
      const foundTask = tasksRef.current.find((item) => item.id === taskId);
      const resolvedTeamId =
        returnTeamId ??
        foundTask?.teamId ??
        teamsRef.current.find((tm) => tm.members.some((m) => m.id === taskId))
          ?.team.id ??
        null;
      if (resolvedTeamId) {
        const navSeq = ++workDrawerNavSeqRef.current;
        setActiveWorkDrawer({
          kind: "team",
          teamId: resolvedTeamId,
          memberId: taskId,
          tab,
          navSeq,
        });
      } else {
        const navSeq = ++workDrawerNavSeqRef.current;
        setActiveWorkDrawer({
          kind: "task",
          taskId,
          tab,
          navSeq,
        });
      }
    },
    []
  );

  const handleBridgeUiAction = useCallback(
    (evt: UiActionEvent) => {
      const p = evt.payload || {};
      switch (evt.kind) {
        case "open_diff": {
          const taskId = typeof p.taskId === "string" ? p.taskId : "";
          if (taskId) {
            openTaskInUnifiedDrawer(taskId, "diff");
          }
          break;
        }
        case "open_task": {
          const taskId = typeof p.taskId === "string" ? p.taskId : "";
          const tab = normalizeArtifactTab(p.tab);
          if (taskId) {
            openTaskInUnifiedDrawer(taskId, tab);
          }
          break;
        }
        case "open_settings":
          setSettingsOpen(true);
          break;
        case "toast": {
          const toastType =
            p.type === "success" || p.type === "error" ? p.type : "info";
          const text =
            typeof p.text === "string"
              ? p.text
              : typeof p.message === "string"
              ? p.message
              : "";
          if (text) showToast(toastType, text);
          break;
        }
      }
    },
    [showToast]
  );

  const handleBridgeInitError = useCallback(
    (e: unknown) => {
      showToast(
        "error",
        tRef.current("common.toast.initFailed", { error: String(e) })
      );
    },
    [showToast]
  );

  useBackendBridge({
    onSyncBackendLocale,
    onTaskEvent: handleBridgeTaskEvent,
    onUiAction: handleBridgeUiAction,
    onInitError: handleBridgeInitError,
  });

  useEffect(() => {
    appUpdater.init();
    return () => appUpdater.dispose();
  }, []);

  const handleWorkspaceRender = useFrontendObservability(showToast, t);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey)) return;
      const key = e.key.toLowerCase();
      if (key === "m") {
        e.preventDefault();
        setCompact((cur) => {
          const next = !cur;
          void api.setCompactMode(next);
          return next;
        });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const handleToggleCompact = useCallback(() => {
    setCompact((cur) => {
      const next = !cur;
      void api.setCompactMode(next);
      return next;
    });
  }, []);

  const handleOpenSettings = useCallback(() => setSettingsOpen(true), []);

  const handleInspectTask = useCallback(
    (taskId: string, tab?: ArtifactTab, returnTeamId?: string | null) => {
      openTaskInUnifiedDrawer(taskId, tab, returnTeamId);
    },
    [openTaskInUnifiedDrawer]
  );

  const handleOpenTeamBoard = useCallback((teamId?: string) => {
    if (compactRef.current) {
      setCompact(false);
      void api.setCompactMode(false);
    }
    const targetTeamId = teamId ?? teamsRef.current[0]?.team.id ?? "";
    const navSeq = ++workDrawerNavSeqRef.current;
    setActiveWorkDrawer({
      kind: "team",
      teamId: targetTeamId,
      memberId: null,
      navSeq,
    });
    api.listTeams().then(appStoreActions.setTeams).catch(() => {});
  }, []);

  const handleSelectWorkDrawerTeamMember = useCallback(
    (teamId: string, memberId: string | null) => {
      setActiveWorkDrawer((prev) =>
        prev && prev.kind === "team" && prev.teamId === teamId
          ? { ...prev, memberId }
          : { kind: "team", teamId, memberId }
      );
    },
    []
  );

  const handleSelectWorkDrawerTab = useCallback((tab: WorkDrawerTab) => {
    setActiveWorkDrawer((prev) => (prev ? { ...prev, tab } : prev));
  }, []);

  const handleOpenAttentionInbox = useCallback(() => {
    if (compactRef.current) {
      setCompact(false);
      void api.setCompactMode(false);
    }
    setActiveWorkDrawer(null);
    setAttentionDrawerOpen(true);
    void commands.handleRefreshAttentionInbox();
  }, [commands.handleRefreshAttentionInbox]);

  const handleCloseAttentionInbox = useCallback(() => {
    setAttentionDrawerOpen(false);
  }, []);

  const handleToggleAttentionInbox = useCallback(() => {
    const isCovered = Boolean(activeWorkDrawerRef.current);
    if (!attentionDrawerOpenRef.current || isCovered) {
      handleOpenAttentionInbox();
    } else {
      setAttentionDrawerOpen(false);
    }
  }, [handleOpenAttentionInbox]);

  const handleClearPrefill = useCallback(() => setChatPrefill(undefined), []);

  const widgetContext = useMemo<WidgetContext>(
    () => ({
      onInspectTask: handleInspectTask,
      onOpenTeamBoard: handleOpenTeamBoard,
      onResumeTeam: commands.handleResumeTeam,
      onRestoreTeam: commands.handleRestoreTeam,
      onDisbandTeam: commands.handleDisbandTeam,
      onStopTask: commands.handleStopTask,
      onResumeTask: commands.handleResumeTask,
      onQuickApprove: commands.handleQuickApprove,
      onQuickMerge: commands.handleQuickMerge,
      onRunTaskVerification: commands.handleRunTaskVerification,
      onArchiveTask: commands.handleArchiveTask,
      onUnarchiveTask: commands.handleUnarchiveTask,
      onArchiveAllDone: commands.handleArchiveAllDone,
      onQuoteTaskToMaster: commands.handleQuoteTaskToMaster,
      onQuoteTeamToMaster: commands.handleQuoteTeamToMaster,
      onQuoteProjectToMaster: commands.handleQuoteProjectToMaster,
      onApplyComposerPrefill: commands.handleApplyComposerPrefill,
      onDeleteProject: commands.handleDeleteProject,
      onPromptMaster: commands.handlePromptMaster,
      onRegisterRepo: commands.handleRegisterRepo,
    }),
    [handleInspectTask, handleOpenTeamBoard, commands]
  );

  const { runningCount, attentionCount } = useMemo(
    () => selectStandaloneTaskCounts(tasks),
    [tasks]
  );

  const hasActiveWorkDrawer = useMemo(() => {
    if (!activeWorkDrawer) return false;
    if (activeWorkDrawer.kind === "team") return true;
    return tasks.some((item) => item.id === activeWorkDrawer.taskId);
  }, [activeWorkDrawer, tasks]);
  const editingProject = editingProjectId
    ? projects.find((p) => p.id === editingProjectId) ?? null
    : null;

  const anyDrawerOpen = attentionDrawerOpen || hasActiveWorkDrawer;
  const effectiveDrawerPinned = drawerPinned && isWideViewport && !compact;
  const pinnedRightOffset =
    effectiveDrawerPinned && anyDrawerOpen
      ? `var(${SPLIT_WIDTH_CSS_VAR}, ${DEFAULT_SPLIT_WIDTH_VW}vw)`
      : undefined;
  const toggleDrawerPin = useCallback(() => {
    setDrawerPinned((cur) => {
      const next = !cur;
      saveSplitPinnedPreference(next);
      return next;
    });
  }, []);

  const nativeDropEnabled =
    (!hasActiveWorkDrawer &&
      !attentionDrawerOpen &&
      !previewFile &&
      !settingsOpen &&
      !editingProject) ||
    (effectiveDrawerPinned &&
      !previewFile &&
      !settingsOpen &&
      !editingProject);

  const showOnboardingTrigger =
    !onboarding.progress.allCompleted && !onboarding.state.dismissed;
  const showOnboardingInline =
    onboarding.shouldShowQuickstart && messages.length === 0;
  const showOnboardingModal =
    onboarding.shouldShowQuickstart &&
    messages.length > 0 &&
    !onboarding.tourOpen;

  const canEscCancelMaster =
    !settingsOpen &&
    !editingProject &&
    !previewFile &&
    !showOnboardingModal &&
    !onboarding.tourOpen &&
    (!anyDrawerOpen || effectiveDrawerPinned);

  useEffect(() => {
    if (!showOnboardingModal) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onboarding.dismiss();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [showOnboardingModal, onboarding.dismiss]);

  const handleOpenOnboardingGuide = useCallback(() => {
    if (compactRef.current) {
      setCompact(false);
      void api.setCompactMode(false);
    }
    setSettingsOpen(false);
    setActiveWorkDrawer(null);
    onboarding.reopenQuickstart();
  }, [onboarding.reopenQuickstart]);

  const renderOnboardingCard = (closeAfterAction: boolean) => (
    <OnboardingQuickstart
      projects={projects}
      tasks={tasks}
      health={health}
      providers={providers}
      messages={messages}
      settings={settings}
      progress={onboarding.progress}
      collapsed={closeAfterAction ? false : onboarding.collapsed}
      onToggleCollapse={
        closeAfterAction ? onboarding.dismiss : onboarding.toggleCollapsed
      }
      onDismiss={onboarding.dismiss}
      onStartTour={() => {
        if (closeAfterAction) onboarding.dismiss();
        onboarding.startTour(0);
      }}
      onSendPrompt={(prompt) => {
        if (closeAfterAction) onboarding.dismiss();
        return commands.handleSendMaster(prompt, []);
      }}
      onFillPrompt={(prompt) => {
        if (closeAfterAction) onboarding.dismiss();
        setChatPrefill(prompt);
      }}
      onPickFolder={async () => {
        await commands.handlePickFolderForOnboarding();
      }}
      onUpdateSettings={commands.handleUpdatePartialSettings}
      onOpenSettings={() => {
        if (closeAfterAction) onboarding.dismiss();
        handleOpenSettings();
      }}
      onMarkFirstCommandSent={onboarding.markFirstCommandSent}
    />
  );

  return (
    <div className="h-screen w-screen flex flex-col overflow-hidden bg-canvas text-slate-100">
      <TopBar
        tasks={tasks}
        projects={projects}
        teams={teams}
        runningCount={runningCount}
        attentionCount={attentionCount}
        attentionCounts={attentionInbox.counts}
        attentionDrawerOpen={attentionDrawerOpen}
        onToggleAttentionInbox={handleToggleAttentionInbox}
        onCloseAttentionInbox={handleCloseAttentionInbox}
        compact={compact}
        onToggleCompact={handleToggleCompact}
        onOpenSettings={handleOpenSettings}
        showOnboardingTrigger={showOnboardingTrigger}
        onOpenOnboarding={handleOpenOnboardingGuide}
        onOpenTeamBoard={handleOpenTeamBoard}
        onResumeTeam={commands.handleResumeTeam}
        onRestoreTeam={commands.handleRestoreTeam}
        onDisbandTeam={commands.handleDisbandTeam}
        onDisbandCompletedTeams={commands.handleDisbandCompletedTeams}
        onInspectTask={handleInspectTask}
        onStopTask={commands.handleStopTask}
        onResumeTask={commands.handleResumeTask}
        onQuickApprove={commands.handleQuickApprove}
        onQuickMerge={commands.handleQuickMerge}
        onRunTaskVerification={commands.handleRunTaskVerification}
        onArchiveTask={commands.handleArchiveTask}
        onArchiveAllDone={commands.handleArchiveAllDone}
        onUnarchiveTask={commands.handleUnarchiveTask}
        onDeleteTask={commands.handleDeleteTask}
        onQuoteTaskToMaster={commands.handleQuoteTaskToMaster}
        onQuoteTeamToMaster={commands.handleQuoteTeamToMaster}
        onQuoteProjectToMaster={commands.handleQuoteProjectToMaster}
        onConfigureProject={setEditingProjectId}
        onDeleteProject={commands.handleDeleteProject}
        onPromptMaster={commands.handlePromptMaster}
      />

      <AppStatusBanners
        startupRecovery={startupRecovery}
        resumingInterrupted={resumingInterrupted}
        onResumeInterruptedWork={handleResumeInterruptedWork}
        onDismissStartupRecovery={handleDismissStartupRecovery}
        health={health}
        healthDismissed={healthDismissed}
        onOpenSettings={handleOpenSettings}
        onDismissHealth={() => setHealthDismissed(true)}
      />

      <main
        className="split-main-pane flex-1 min-h-0 overflow-hidden"
        style={{
          paddingRight: pinnedRightOffset,
          transition: "padding-right 250ms cubic-bezier(0.22, 1, 0.36, 1)",
        }}
      >
        <ErrorBoundary
          boundaryName="MasterChat"
          fallbackTitle={t("settings.diagnostics.errorBoundaryTitle")}
          retryLabel={t("settings.diagnostics.errorBoundaryRetry")}
        >
          <Profiler id="MasterWorkspace" onRender={handleWorkspaceRender}>
            <MasterChat
              messages={messages}
              tasks={tasks}
              projects={projects}
              models={models}
              providers={providers}
              defaultWorkerProvider={settings.defaultWorkerProvider || "agy"}
              workerModel={settings.workerModel}
              defaultWorkerMode={settings.defaultWorkerMode}
              defaultAutonomyLevel={settings.defaultAutonomyLevel ?? "milestone"}
              widgetContext={widgetContext}
              nativeDropEnabled={nativeDropEnabled}
              canEscCancelMaster={canEscCancelMaster}
              onChangeDefaultWorkerProvider={
                commands.handleChangeDefaultWorkerProvider
              }
              onChangeWorkerModel={commands.handleChangeWorkerModel}
              onChangeWorkerMode={commands.handleChangeWorkerMode}
              onChangeAutonomyLevel={commands.handleChangeAutonomyLevel}
              onSend={commands.handleSendMaster}
              onCancelMaster={commands.handleCancelMaster}
              onReset={commands.handleResetMaster}
              onInspectTask={handleInspectTask}
              onOpenTeamBoard={handleOpenTeamBoard}
              onStopTask={commands.handleStopTask}
              onResumeTask={commands.handleResumeTask}
              onQuickApprove={commands.handleQuickApprove}
              pendingApprovals={pendingApprovals}
              onResolveApproval={commands.handleResolveApproval}
              onQuickMerge={commands.handleQuickMerge}
              onArchiveTask={commands.handleArchiveTask}
              onQuoteTaskToMaster={commands.handleQuoteTaskToMaster}
              prefillInput={chatPrefill}
              onClearPrefill={handleClearPrefill}
              onboardingSlot={showOnboardingInline ? renderOnboardingCard(false) : null}
              onOpenOnboarding={handleOpenOnboardingGuide}
              onOpenSettings={handleOpenSettings}
            />
          </Profiler>
        </ErrorBoundary>
      </main>

      <AppOverlays
        onOpenOnboarding={handleOpenOnboardingGuide}
        attentionDrawerOpen={attentionDrawerOpen}
        onCloseAttentionDrawer={handleCloseAttentionInbox}
        attentionInbox={attentionInbox}
        pendingApprovals={pendingApprovals}
        tasks={tasks}
        onRefreshAttentionInbox={commands.handleRefreshAttentionInbox}
        onResolveApproval={commands.handleResolveApproval}
        onRunTaskVerification={commands.handleRunTaskVerification}
        onDeliverTask={commands.handleDeliverTask}
        teams={teams}
        activeWorkDrawer={activeWorkDrawer}
        hasActiveWorkDrawer={hasActiveWorkDrawer}
        inspectedTaskEvents={inspectedTaskEvents}
        onCloseWorkDrawer={() => setActiveWorkDrawer(null)}
        onSelectWorkDrawerTeamMember={handleSelectWorkDrawerTeamMember}
        onSelectWorkDrawerTab={handleSelectWorkDrawerTab}
        onInspectTask={handleInspectTask}
        onOpenTeamBoard={handleOpenTeamBoard}
        onRefreshEvents={loadTaskEvents}
        onStopTask={commands.handleStopTask}
        onResumeTask={commands.handleResumeTask}
        onChangeTaskProvider={commands.handleChangeTaskProvider}
        onQuickApprove={commands.handleQuickApprove}
        onQuickMerge={commands.handleQuickMerge}
        onArchiveTask={commands.handleArchiveTask}
        onUnarchiveTask={commands.handleUnarchiveTask}
        onDeleteTask={commands.handleDeleteTask}
        onQuoteTaskToMaster={commands.handleQuoteTaskToMaster}
        onQuoteTeamToMaster={commands.handleQuoteTeamToMaster}
        onPostTeamMessage={commands.handlePostTeamMessage}
        onResumeTeam={commands.handleResumeTeam}
        onRestoreTeam={commands.handleRestoreTeam}
        onDisbandTeam={commands.handleDisbandTeam}
        previewFile={previewFile}
        editingProject={editingProject}
        onCloseEditingProject={() => setEditingProjectId(null)}
        settingsOpen={settingsOpen}
        onCloseSettings={() => setSettingsOpen(false)}
        settings={settings}
        models={models}
        providers={providers}
        health={health}
        onRefreshProviders={commands.handleRefreshProviders}
        onResetMaster={commands.handleResetMaster}
        onSyncBackendLocale={onSyncBackendLocale}
        showToast={showToast}
        effectiveDrawerPinned={effectiveDrawerPinned}
        canToggleDrawerPin={isWideViewport && !compact}
        onToggleDrawerPin={toggleDrawerPin}
        showOnboardingModal={showOnboardingModal}
        onDismissOnboarding={onboarding.dismiss}
        onboardingModalContent={showOnboardingModal ? renderOnboardingCard(true) : null}
        tourOpen={onboarding.tourOpen}
        tourStep={onboarding.tourStep}
        onTourStepChange={onboarding.setTourStep}
        onCloseTour={onboarding.closeTour}
        onCompleteTour={onboarding.completeTour}
        toast={toast}
      />
    </div>
  );
}

export function App() {
  const [backendLocale, setBackendLocale] = useState<string | null>(null);
  const persistLocaleRef = useRef<((locale: Locale) => void) | null>(null);

  const handleLocaleChange = useCallback((next: Locale) => {
    setBackendLocale(next);
    persistLocaleRef.current?.(next);
  }, []);

  return (
    <I18nProvider locale={backendLocale} onLocaleChange={handleLocaleChange}>
      <AppWorkspace
        onSyncBackendLocale={setBackendLocale}
        persistLocaleRef={persistLocaleRef}
      />
    </I18nProvider>
  );
}

export default App;
