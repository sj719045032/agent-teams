import React, { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./lib/api";
import { appUpdater } from "./lib/appUpdater";
import type {
  AppSettings,
  ApprovalDecisionAction,
  AutonomyLevel,
  Project,
  StartupRecoveryState,
  Task,
  TaskEvent,
  UiActionEvent,
} from "./types";
import {
  appStoreActions,
  selectStandaloneTaskCounts,
  useAppStore,
} from "./store/appStore";
import { useBackendBridge } from "./hooks/useBackendBridge";
import { I18nProvider, useI18n, type Locale } from "./i18n";
import { TopBar } from "./components/TopBar";
import { MasterChat } from "./components/MasterChat";
import {
  projectToMention,
  taskToMention,
  type ComposerPrefill,
} from "./components/composer/mentionHelpers";
import { SettingsModal } from "./components/SettingsModal";
import { ProjectSettingsModal } from "./components/settings/ProjectSettingsModal";
import { getAutonomyLevelLabelKey } from "./components/settings/AutonomySettingsSection";
import {
  OnboardingQuickstart,
  OnboardingTour,
  useOnboarding,
} from "./components/onboarding";
import type { ArtifactTab } from "./components/TaskArtifactDrawer";
import type { WidgetContext } from "./components/widgets/WidgetRegistry";
import { AlertTriangle, Play, RotateCw, X } from "lucide-react";
import {
  AUTO_SPLIT_MIN_WIDTH_PX,
  DEFAULT_SPLIT_WIDTH_VW,
  SPLIT_WIDTH_CSS_VAR,
  hasExplicitSplitPinnedPreference,
  initSplitWidthCssVar,
  loadSplitPinnedPreference,
  saveSplitPinnedPreference,
} from "./utils/splitPaneWidth";
import { createMasterSendGuard } from "./utils/masterSendGuard";

initSplitWidthCssVar();

const LazyTaskArtifactDrawer = lazy(() =>
  import("./components/TaskArtifactDrawer").then((m) => ({
    default: m.TaskArtifactDrawer,
  }))
);

const LazyTeamBoardDrawer = lazy(() =>
  import("./components/TeamBoardDrawer").then((m) => ({
    default: m.TeamBoardDrawer,
  }))
);

const LazyFilePreviewDrawer = lazy(() =>
  import("./components/FilePreviewDrawer").then((m) => ({
    default: m.FilePreviewDrawer,
  }))
);

interface AppWorkspaceProps {
  onSyncBackendLocale: (language: string | null) => void;
  persistLocaleRef: React.MutableRefObject<((locale: Locale) => void) | null>;
}

function AppWorkspace({
  onSyncBackendLocale,
  persistLocaleRef,
}: AppWorkspaceProps) {
  const { t, locale } = useI18n();
  const projects = useAppStore((s) => s.projects);
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);
  const messages = useAppStore((s) => s.masterMessages);
  const settings = useAppStore((s) => s.settings);
  const health = useAppStore((s) => s.health);
  const toasts = useAppStore((s) => s.toasts);
  const models = useAppStore((s) => s.availableModels);
  const providers = useAppStore((s) => s.providers);
  const previewFile = useAppStore((s) => s.previewFile);

  // Pure ephemeral UI state (drawers, modals, input prefill) stays local to App shell
  const [teamBoardDrawer, setTeamBoardDrawer] = useState<{
    open: boolean;
    teamId: string | null;
  }>({ open: false, teamId: null });
  const [compact, setCompact] = useState(false);
  const [inspectedTask, setInspectedTask] = useState<{
    id: string;
    tab?: ArtifactTab;
    returnTeamId?: string | null;
  } | null>(null);
  const [inspectedTaskEvents, setInspectedTaskEvents] = useState<TaskEvent[]>([]);
  const [healthDismissed, setHealthDismissed] = useState(false);
  const [startupRecovery, setStartupRecovery] =
    useState<StartupRecoveryState | null>(null);
  const [resumingInterrupted, setResumingInterrupted] = useState(false);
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

  const inspectedTaskIdRef = useRef<string | null>(null);
  const taskEventsReqSeqRef = useRef(0);

  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const compactRef = useRef(compact);
  compactRef.current = compact;
  const pendingApprovalsRef = useRef(pendingApprovals);
  pendingApprovalsRef.current = pendingApprovals;
  const tRef = useRef(t);
  tRef.current = t;
  const masterSendGuardRef = useRef(createMasterSendGuard());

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

  // Centralized auto-dismiss lifecycle for ALL toasts (including direct appStoreActions.pushToast callers).
  useEffect(() => {
    if (!toast) return;
    const id = toast.id;
    const timer = setTimeout(() => {
      appStoreActions.dismissToast(id);
    }, 4200);
    return () => clearTimeout(timer);
  }, [toast?.id]);

  // Check & subscribe to startup crash-recovery banner (both standalone tasks & teams)
  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    api
      .getStartupRecovery()
      .then((state) => {
        if (active) setStartupRecovery(state);
      })
      .catch(() => {});

    api
      .onStartupRecoveryChanged((state) => {
        if (active) setStartupRecovery(state);
      })
      .then((un) => {
        if (active) unlisteners.push(un);
        else un();
      })
      .catch(() => {});

    api
      .onStartupRecoveryAutoResumed((res) => {
        if (!active) return;
        const count =
          res.resumedTasks + res.resumedTeams + (res.resumedWorkflows ?? 0);
        if (count > 0) {
          appStoreActions.pushToast({
            type: "success",
            text: tRef.current("common.recovery.autoResumedToast", { count }),
          });
        }
      })
      .then((un) => {
        if (active) unlisteners.push(un);
        else un();
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisteners.forEach((u) => u());
    };
  }, []);

  const handleResumeInterruptedWork = useCallback(async () => {
    if (resumingInterrupted) return;
    setResumingInterrupted(true);
    try {
      const res = await api.resumeInterruptedWork();
      setStartupRecovery(null);
      const count =
        res.resumedTasks + res.resumedTeams + (res.resumedWorkflows ?? 0);
      if (count > 0) {
        const [refreshedTeams, refreshedTasks, refreshedWorkflows] =
          await Promise.all([
            api.listTeams(),
            api.listTasks(true),
            api.listWorkflowRuns(null).catch(() => null),
          ]);
        appStoreActions.setTeams(refreshedTeams);
        appStoreActions.setTasks(refreshedTasks);
        if (refreshedWorkflows) {
          appStoreActions.setWorkflowRuns(refreshedWorkflows);
        }
        showToast(
          "success",
          tRef.current("common.recovery.resumedToast", { count })
        );
      }
    } catch (e) {
      showToast("error", String(e));
    } finally {
      setResumingInterrupted(false);
    }
  }, [resumingInterrupted, showToast]);

  const handleDismissStartupRecovery = useCallback(() => {
    setStartupRecovery(null);
    void api.dismissStartupRecovery().catch(() => {});
  }, []);

  // Persist instant UI language switches to backend SQLite settings.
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

  const loadTaskEvents = useCallback(async (taskId: string) => {
    const reqSeq = ++taskEventsReqSeqRef.current;
    setInspectedTaskEvents((prev) =>
      prev.length > 0 && prev[0].taskId === taskId ? prev : []
    );
    try {
      const evs = await api.getTaskEvents(taskId);
      if (
        inspectedTaskIdRef.current !== taskId ||
        reqSeq !== taskEventsReqSeqRef.current
      ) {
        return;
      }
      setInspectedTaskEvents((prev) => {
        const byId = new Map<number, TaskEvent>();
        for (const item of evs) {
          byId.set(item.id, item);
        }
        for (const live of prev) {
          if (live.taskId === taskId && !byId.has(live.id)) {
            byId.set(live.id, live);
          }
        }
        return Array.from(byId.values()).sort((a, b) => a.id - b.id);
      });
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    const nextTaskId = inspectedTask?.id ?? null;
    inspectedTaskIdRef.current = nextTaskId;
    if (!nextTaskId) {
      taskEventsReqSeqRef.current += 1;
      setInspectedTaskEvents([]);
      return;
    }
    void loadTaskEvents(nextTaskId);
  }, [inspectedTask?.id, loadTaskEvents]);

  const handleBridgeTaskEvent = useCallback((ev: TaskEvent) => {
    if (inspectedTaskIdRef.current !== ev.taskId) return;
    setInspectedTaskEvents((prev) => {
      if (prev.length > 0 && prev[0].taskId !== ev.taskId) return [ev];
      if (prev.some((x) => x.id === ev.id)) return prev;
      return [...prev, ev];
    });
  }, []);

  const handleBridgeUiAction = useCallback(
    (evt: UiActionEvent) => {
      const p = evt.payload || {};
      switch (evt.kind) {
        case "open_diff": {
          const taskId = typeof p.taskId === "string" ? p.taskId : "";
          if (taskId) {
            if (compactRef.current) {
              setCompact(false);
              void api.setCompactMode(false);
            }
            setInspectedTask({ id: taskId, tab: "diff" });
          }
          break;
        }
        case "open_task": {
          const taskId = typeof p.taskId === "string" ? p.taskId : "";
          const tab =
            typeof p.tab === "string" ? (p.tab as ArtifactTab) : undefined;
          if (taskId) {
            if (compactRef.current) {
              setCompact(false);
              void api.setCompactMode(false);
            }
            setInspectedTask({ id: taskId, tab });
          }
          break;
        }
        case "open_settings": {
          setSettingsOpen(true);
          break;
        }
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

  // Initialize desktop auto-updater (version lookup + silent production check)
  useEffect(() => {
    appUpdater.init();
    return () => appUpdater.dispose();
  }, []);

  // Global shortcut: Cmd+M toggles mini always-on-top mode
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey)) return;
      if (e.key.toLowerCase() === "m") {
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

  const handleOpenSettings = useCallback(() => {
    setSettingsOpen(true);
  }, []);

  const handleSendMaster = useCallback(
    async (
      text: string,
      attachmentIds: string[],
      skillId?: string | null,
      quotedMessageId?: string | null,
      relatedTaskIds?: string[]
    ) => {
      const attempt = masterSendGuardRef.current.begin(
        text,
        attachmentIds,
        skillId
      );
      if (!attempt) return;
      let succeeded = false;
      try {
        await api.sendMasterMessage(
          text,
          attachmentIds,
          skillId,
          attempt.clientMessageId,
          quotedMessageId,
          relatedTaskIds
        );
        succeeded = true;
      } catch (e) {
        showToast(
          "error",
          tRef.current("common.toast.sendFailed", { error: String(e) })
        );
      } finally {
        attempt.finish(succeeded);
      }
    },
    [showToast]
  );

  const handlePromptMaster = useCallback(
    (text: string, autoSend = false) => {
      if (autoSend) {
        void handleSendMaster(text, []);
      } else {
        setChatPrefill(text);
      }
    },
    [handleSendMaster]
  );

  const handleCancelMaster = useCallback(async () => {
    try {
      const cancelled = await api.cancelMasterTurn();
      if (cancelled) {
        showToast("info", tRef.current("common.toast.masterCancelled"));
      }
    } catch (e) {
      showToast("error", String(e));
    }
  }, [showToast]);

  const handleChangeDefaultWorkerProvider = useCallback(
    async (provider: string) => {
      try {
        const next: AppSettings = {
          ...settingsRef.current,
          defaultWorkerProvider: provider,
          workerModel:
            (settingsRef.current.defaultWorkerProvider || "agy") === provider
              ? settingsRef.current.workerModel
              : "",
        };
        const saved = await api.saveSettings(next);
        appStoreActions.setSettings(saved);
        showToast(
          "success",
          tRef.current("common.toast.workerProviderSwitched", {
            provider: saved.defaultWorkerProvider || provider,
          })
        );
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleChangeWorkerModel = useCallback(
    async (model: string) => {
      try {
        const saved = await api.saveSettings({
          ...settingsRef.current,
          workerModel: model,
        });
        appStoreActions.setSettings(saved);
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleChangeWorkerMode = useCallback(
    async (mode: string) => {
      try {
        const saved = await api.setDefaultWorkerMode(mode, true);
        appStoreActions.setSettings(saved);
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleChangeAutonomyLevel = useCallback(
    async (level: AutonomyLevel) => {
      try {
        const saved = await api.setDefaultAutonomyLevel(level);
        appStoreActions.setSettings(saved);
        showToast(
          "success",
          tRef.current("autonomy.levelSwitchedToast", {
            level: tRef.current(getAutonomyLevelLabelKey(level)),
          })
        );
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleChangeTaskProvider = useCallback(
    async (taskId: string, provider: string) => {
      try {
        const updated = await api.updateTaskProvider(taskId, provider);
        showToast(
          "success",
          tRef.current("common.toast.taskProviderSwitched", {
            provider: updated.provider || provider,
          })
        );
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleResetMaster = useCallback(async () => {
    try {
      await api.resetMasterContext();
      masterSendGuardRef.current.reset();
      showToast("info", tRef.current("common.toast.masterReset"));
    } catch (e) {
      showToast("error", String(e));
    }
  }, [showToast]);

  const handleInspectTask = useCallback(
    (taskId: string, tab?: ArtifactTab, returnTeamId?: string | null) => {
      if (compactRef.current) {
        setCompact(false);
        void api.setCompactMode(false);
      }
      setInspectedTask({ id: taskId, tab, returnTeamId: returnTeamId ?? null });
    },
    []
  );

  const handleStopTask = useCallback(
    async (taskId: string) => {
      try {
        await api.stopTask(taskId);
        showToast("info", tRef.current("common.toast.taskStopRequested"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleOpenTeamBoard = useCallback((teamId?: string) => {
    if (compactRef.current) {
      setCompact(false);
      void api.setCompactMode(false);
    }
    setInspectedTask(null);
    setTeamBoardDrawer({ open: true, teamId: teamId ?? null });
    api.listTeams().then(appStoreActions.setTeams).catch(() => {});
  }, []);

  const handlePostTeamMessage = useCallback(
    async (teamId: string, content: string, attachmentIds?: string[]) => {
      try {
        await api.postTeamMessage(teamId, content, null, attachmentIds);
        const refreshed = await api.listTeams();
        appStoreActions.setTeams(refreshed);
      } catch (e) {
        showToast("error", String(e));
        throw e;
      }
    },
    [showToast]
  );

  const handleDisbandTeam = useCallback(
    async (teamId: string) => {
      try {
        await api.disbandTeam(teamId);
        const refreshed = await api.listTeams();
        appStoreActions.setTeams(refreshed);
        showToast("info", tRef.current("team.statusDisbanded"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleResumeTeam = useCallback(
    async (teamId: string) => {
      try {
        await api.resumeTeam(teamId);
        const [refreshedTeams, refreshedTasks] = await Promise.all([
          api.listTeams(),
          api.listTasks(true),
        ]);
        appStoreActions.setTeams(refreshedTeams);
        appStoreActions.setTasks(refreshedTasks);
        showToast("success", tRef.current("team.resumedToast"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleResumeTask = useCallback(
    async (task: Task) => {
      try {
        await api.resumeTask(task.id, {
          provider: task.provider || undefined,
          model: task.model || undefined,
        });
        showToast(
          "success",
          tRef.current("common.toast.taskResumed", { title: task.title })
        );
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleArchiveAllDone = useCallback(
    async (done: Task[]) => {
      let ok = 0;
      for (const t of done) {
        try {
          await api.archiveTask(t.id);
          ok++;
        } catch {
          // continue
        }
      }
      showToast(
        ok === done.length ? "info" : "error",
        ok === done.length
          ? tRef.current("common.toast.tasksArchivedAll", { count: ok })
          : tRef.current("common.toast.tasksArchivedPartial", {
              done: ok,
              total: done.length,
            })
      );
    },
    [showToast]
  );

  const handleArchiveTask = useCallback(
    async (taskId: string) => {
      try {
        await api.archiveTask(taskId);
        showToast("info", tRef.current("common.toast.taskArchived"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleUnarchiveTask = useCallback(
    async (taskId: string) => {
      try {
        await api.unarchiveTask(taskId);
        showToast("success", tRef.current("common.toast.taskUnarchived"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleDeleteTask = useCallback(
    async (taskId: string) => {
      try {
        await api.deleteTask(taskId);
        showToast("info", tRef.current("common.toast.taskDeleted"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleQuickMerge = useCallback(
    async (taskId: string) => {
      try {
        const res = await api.mergeTaskWorktree(taskId);
        showToast(res.success ? "success" : "error", res.message);
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleResolveApproval = useCallback(
    async (
      approvalId: string,
      decision: ApprovalDecisionAction,
      reason?: string,
      answers?: Record<string, string[]>,
      overrides?: Record<string, unknown>
    ) => {
      try {
        await api.resolveTaskApproval(
          approvalId,
          decision,
          reason,
          answers,
          overrides
        );
        appStoreActions.removePendingApproval(approvalId);
        if (decision === "allow_task") {
          showToast("success", tRef.current("approval.toastAllowedTask"));
        } else if (decision === "allow_once") {
          showToast("success", tRef.current("approval.toastAllowedOnce"));
        } else if (decision === "answer") {
          showToast("success", tRef.current("approval.toastAnswered"));
        } else if (decision === "approve" || decision === "approve_gate") {
          showToast("success", tRef.current("approval.toastGateApproved"));
        } else if (decision === "edit" || decision === "edit_and_continue") {
          showToast("success", tRef.current("approval.toastGateEdited"));
        } else if (decision === "cancel" || decision === "cancel_gate") {
          showToast("info", tRef.current("approval.toastGateCancelled"));
        } else {
          showToast("info", tRef.current("approval.toastDenied"));
        }
      } catch (e) {
        showToast("error", String(e));
        // Resync in case the approval already expired/completed
        api
          .listPendingApprovals()
          .then(appStoreActions.setPendingApprovals)
          .catch(() => {});
      }
    },
    [showToast]
  );

  const handleQuickApprove = useCallback(
    async (taskId: string) => {
      const live = pendingApprovalsRef.current.find(
        (a) => a.taskId === taskId
      );
      if (live) {
        if (live.interactionType === "question") {
          showToast("info", tRef.current("approval.questionBannerTitle"));
          return;
        }
        await handleResolveApproval(live.approvalId, "allow_once");
        return;
      }
      try {
        await api.sendToTask(
          taskId,
          "我已确认批准，请继续完成剩余工作。",
          undefined,
          false
        );
        showToast("success", tRef.current("common.toast.taskApproved"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [handleResolveApproval, showToast]
  );

  const handleQuoteTaskToMaster = useCallback(
    (task: Task, hint?: string) => {
      setChatPrefill({
        mentions: [taskToMention(task)],
        text: hint?.trim() ?? "",
      });
    },
    []
  );

  const handleQuoteProjectToMaster = useCallback((project: Project) => {
    setChatPrefill({
      mentions: [projectToMention(project)],
    });
  }, []);

  const handleDeleteProject = useCallback(
    async (projectId: string) => {
      try {
        await api.deleteProject(projectId);
        showToast("info", tRef.current("common.toast.projectRemoved"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleUpdatePartialSettings = useCallback(
    async (patch: Partial<AppSettings>) => {
      try {
        const next: AppSettings = { ...settingsRef.current, ...patch };
        const modeChanged =
          next.defaultWorkerMode !== settingsRef.current.defaultWorkerMode;
        const saved = await api.saveSettings(next);
        if (modeChanged) {
          await api.setDefaultWorkerMode(saved.defaultWorkerMode, true);
        }
        appStoreActions.setSettings(saved);
        if (saved.language) {
          onSyncBackendLocale(saved.language);
        }
        showToast("success", tRef.current("common.toast.settingsSaved"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast, onSyncBackendLocale]
  );

  const handleRefreshProviders = useCallback(async () => {
    try {
      const detected = await api.detectProviders();
      appStoreActions.setProviders(detected);
      const readyCount = detected.filter((p) => p.installed).length;
      showToast(
        "success",
        tRef.current("onboarding.step1.detected", { count: readyCount })
      );
    } catch (e) {
      showToast("error", String(e));
    }
  }, [showToast]);

  const handlePickFolderForOnboarding = useCallback(async () => {
    const dir = await api.pickDirectory();
    if (!dir) return;
    await handleSendMaster(
      locale === "en-US"
        ? `Connect local directory \`${dir}\` to my project list.`
        : `请把本地目录 \`${dir}\` 接入项目列表。`,
      []
    );
  }, [handleSendMaster, locale]);

  const handleRegisterRepo = useCallback(
    async (repo: { name: string; path: string }) => {
      try {
        const created = await api.saveProject({
          name: repo.name,
          path: repo.path,
          description: "",
          defaultMode: settingsRef.current.defaultWorkerMode,
        });
        showToast("success", `已接入项目「${created.name}」`);
      } catch (e) {
        showToast("error", `接入项目失败: ${String(e)}`);
      }
    },
    [showToast]
  );

  const handleClearPrefill = useCallback(() => {
    setChatPrefill(undefined);
  }, []);

  const widgetContext = useMemo<WidgetContext>(
    () => ({
      onInspectTask: handleInspectTask,
      onOpenTeamBoard: handleOpenTeamBoard,
      onResumeTeam: handleResumeTeam,
      onDisbandTeam: handleDisbandTeam,
      onStopTask: handleStopTask,
      onResumeTask: handleResumeTask,
      onQuickApprove: handleQuickApprove,
      onQuickMerge: handleQuickMerge,
      onArchiveTask: handleArchiveTask,
      onArchiveAllDone: handleArchiveAllDone,
      onQuoteTaskToMaster: handleQuoteTaskToMaster,
      onQuoteProjectToMaster: handleQuoteProjectToMaster,
      onDeleteProject: handleDeleteProject,
      onPromptMaster: handlePromptMaster,
      onRegisterRepo: handleRegisterRepo,
    }),
    [
      handleInspectTask,
      handleOpenTeamBoard,
      handleResumeTeam,
      handleDisbandTeam,
      handleStopTask,
      handleResumeTask,
      handleQuickApprove,
      handleQuickMerge,
      handleArchiveTask,
      handleArchiveAllDone,
      handleQuoteTaskToMaster,
      handleQuoteProjectToMaster,
      handleDeleteProject,
      handlePromptMaster,
      handleRegisterRepo,
    ]
  );

  const { runningCount, attentionCount } = useMemo(
    () => selectStandaloneTaskCounts(tasks),
    [tasks]
  );

  const activeArtifactTask = inspectedTask
    ? tasks.find((t) => t.id === inspectedTask.id) ?? null
    : null;
  const editingProject = editingProjectId
    ? projects.find((p) => p.id === editingProjectId) ?? null
    : null;

  const anyDrawerOpen =
    teamBoardDrawer.open || Boolean(activeArtifactTask);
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
    (!activeArtifactTask &&
      !teamBoardDrawer.open &&
      !previewFile &&
      !settingsOpen &&
      !editingProject) ||
    (effectiveDrawerPinned && !previewFile && !settingsOpen && !editingProject);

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
      if (e.key === "Escape") {
        onboarding.dismiss();
      }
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
    setInspectedTask(null);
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
        return handleSendMaster(prompt, []);
      }}
      onFillPrompt={(prompt) => {
        if (closeAfterAction) onboarding.dismiss();
        setChatPrefill(prompt);
      }}
      onPickFolder={async () => {
        await handlePickFolderForOnboarding();
      }}
      onUpdateSettings={handleUpdatePartialSettings}
      onOpenSettings={() => {
        if (closeAfterAction) onboarding.dismiss();
        handleOpenSettings();
      }}
      onMarkFirstCommandSent={onboarding.markFirstCommandSent}
    />
  );

  const onboardingSlot = showOnboardingInline
    ? renderOnboardingCard(false)
    : null;

  return (
    <div className="h-screen w-screen flex flex-col overflow-hidden bg-canvas text-slate-100">
      <TopBar
        tasks={tasks}
        projects={projects}
        teams={teams}
        runningCount={runningCount}
        attentionCount={attentionCount}
        compact={compact}
        onToggleCompact={handleToggleCompact}
        onOpenSettings={handleOpenSettings}
        onOpenOnboarding={handleOpenOnboardingGuide}
        onOpenTeamBoard={handleOpenTeamBoard}
        onResumeTeam={handleResumeTeam}
        onDisbandTeam={handleDisbandTeam}
        onInspectTask={handleInspectTask}
        onStopTask={handleStopTask}
        onResumeTask={handleResumeTask}
        onQuickApprove={handleQuickApprove}
        onQuickMerge={handleQuickMerge}
        onArchiveTask={handleArchiveTask}
        onArchiveAllDone={handleArchiveAllDone}
        onUnarchiveTask={handleUnarchiveTask}
        onDeleteTask={handleDeleteTask}
        onQuoteTaskToMaster={handleQuoteTaskToMaster}
        onQuoteProjectToMaster={handleQuoteProjectToMaster}
        onConfigureProject={setEditingProjectId}
        onDeleteProject={handleDeleteProject}
        onPromptMaster={handlePromptMaster}
      />

      {/* Startup Interrupted Work Recovery Banner (Standalone Tasks, Teams & Workflows) */}
      {startupRecovery &&
        (startupRecovery.standaloneTaskIds.length > 0 ||
          startupRecovery.teamIds.length > 0 ||
          (startupRecovery.workflowRunIds?.length ?? 0) > 0) && (
          <div className="px-4 py-2 bg-emerald-500/10 border-b border-emerald-400/25 flex items-center justify-between gap-3 text-[12px] text-emerald-100 shrink-0">
            <div className="flex items-center gap-2 min-w-0">
              <RotateCw className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
              <span className="truncate">
                {(() => {
                  const taskCount = startupRecovery.standaloneTaskIds.length;
                  const teamCount = startupRecovery.teamIds.length;
                  const wfCount = startupRecovery.workflowRunIds?.length ?? 0;
                  if (wfCount === 0) {
                    if (taskCount > 0 && teamCount > 0) {
                      return t("common.recovery.bannerTasksAndTeams", {
                        tasks: taskCount,
                        teams: teamCount,
                      });
                    }
                    if (taskCount > 0) {
                      return t("common.recovery.bannerTasksOnly", {
                        tasks: taskCount,
                      });
                    }
                    return t("common.recovery.bannerTeamsOnly", {
                      teams: teamCount,
                    });
                  }
                  if (taskCount === 0 && teamCount === 0) {
                    return t("common.recovery.bannerWorkflowsOnly", {
                      workflows: wfCount,
                    });
                  }
                  const parts: string[] = [];
                  if (taskCount > 0) {
                    parts.push(
                      t("common.recovery.summaryTasks", { count: taskCount })
                    );
                  }
                  if (teamCount > 0) {
                    parts.push(
                      t("common.recovery.summaryTeams", { count: teamCount })
                    );
                  }
                  parts.push(
                    t("common.recovery.summaryWorkflows", { count: wfCount })
                  );
                  return t("common.recovery.bannerMixedSummary", {
                    summary: parts.join(" · "),
                  });
                })()}
              </span>
            </div>
            <div className="flex items-center gap-2 shrink-0">
              <button
                type="button"
                disabled={resumingInterrupted}
                onClick={() => void handleResumeInterruptedWork()}
                className="inline-flex items-center gap-1 px-2.5 py-0.5 rounded-md bg-emerald-500/25 hover:bg-emerald-500/35 border border-emerald-400/35 text-[11.5px] font-medium text-emerald-100 disabled:opacity-50 cursor-pointer transition-colors"
              >
                <Play className="w-2.5 h-2.5 fill-current" />
                <span>
                  {resumingInterrupted
                    ? t("common.recovery.resumingBtn")
                    : t("common.recovery.resumeAllBtn")}
                </span>
              </button>
              <button
                type="button"
                onClick={handleDismissStartupRecovery}
                className="px-2 py-0.5 rounded hover:bg-tint-strong text-[11px] text-slate-300 cursor-pointer"
                title={t("common.recovery.dismissBtn")}
              >
                {t("common.recovery.dismissBtn")}
              </button>
            </div>
          </div>
        )}

      {/* Health Diagnostic Warning Strip */}
      {health && health.warnings.length > 0 && !healthDismissed && (
        <div className="px-4 py-2 bg-amber-500/12 border-b border-amber-400/25 flex items-center justify-between gap-3 text-[12px] text-amber-200 shrink-0">
          <div className="flex items-center gap-2 min-w-0">
            <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0" />
            <span className="truncate">{health.warnings.join(" · ")}</span>
          </div>
          <div className="flex items-center gap-2 shrink-0">
            <button
              onClick={handleOpenSettings}
              className="px-2 py-0.5 rounded bg-amber-500/20 hover:bg-amber-500/30 text-[11px] font-medium cursor-pointer"
            >
              {t("common.health.goToSettings")}
            </button>
            <button
              onClick={() => setHealthDismissed(true)}
              className="p-0.5 rounded hover:bg-tint-strong cursor-pointer"
              title={t("common.health.dismiss")}
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      )}

      {/* Single-Canvas Master Console (smoothly yields right split when a drawer is pinned) */}
      <main
        className="split-main-pane flex-1 min-h-0 overflow-hidden"
        style={{
          paddingRight: pinnedRightOffset,
          transition: "padding-right 250ms cubic-bezier(0.22, 1, 0.36, 1)",
        }}
      >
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
          onChangeDefaultWorkerProvider={handleChangeDefaultWorkerProvider}
          onChangeWorkerModel={handleChangeWorkerModel}
          onChangeWorkerMode={handleChangeWorkerMode}
          onChangeAutonomyLevel={handleChangeAutonomyLevel}
          onSend={handleSendMaster}
          onCancelMaster={handleCancelMaster}
          onReset={handleResetMaster}
          onInspectTask={handleInspectTask}
          onOpenTeamBoard={handleOpenTeamBoard}
          onStopTask={handleStopTask}
          onResumeTask={handleResumeTask}
          onQuickApprove={handleQuickApprove}
          pendingApprovals={pendingApprovals}
          onResolveApproval={handleResolveApproval}
          onQuickMerge={handleQuickMerge}
          onArchiveTask={handleArchiveTask}
          onQuoteTaskToMaster={handleQuoteTaskToMaster}
          prefillInput={chatPrefill}
          onClearPrefill={handleClearPrefill}
          onboardingSlot={onboardingSlot}
          onOpenOnboarding={handleOpenOnboardingGuide}
          onOpenSettings={handleOpenSettings}
        />
      </main>

      {/* Centered Quickstart Guide Modal when opened from an active conversation */}
      {showOnboardingModal && (
        <div
          className="fixed inset-0 z-40 flex items-center justify-center bg-black/55 backdrop-blur-[2px] p-4"
          onClick={onboarding.dismiss}
        >
          <div
            className="w-full max-w-[820px] max-h-[88vh] overflow-y-auto rounded-2xl shadow-[0_24px_80px_rgba(0,0,0,0.75)]"
            onClick={(e) => e.stopPropagation()}
          >
            {renderOnboardingCard(true)}
          </div>
        </div>
      )}

      {/* Lazy Team Collaboration Board Drawer (Base Layer z-40; stays mounted when member drawer stacks on top) */}
      {teamBoardDrawer.open && (
        <Suspense fallback={null}>
          <LazyTeamBoardDrawer
            teams={teams}
            activeTeamId={teamBoardDrawer.teamId}
            isTopLayer={!activeArtifactTask && !previewFile}
            pinned={effectiveDrawerPinned}
            nativeDropEnabled={!previewFile && !settingsOpen && !editingProject}
            onTogglePin={isWideViewport && !compact ? toggleDrawerPin : undefined}
            onSelectTeam={(tid) =>
              setTeamBoardDrawer({ open: true, teamId: tid })
            }
            onClose={() =>
              setTeamBoardDrawer((prev) => ({ ...prev, open: false }))
            }
            onInspectTask={(taskId, tab) => {
              const sourceTeamId =
                teamBoardDrawer.teamId ??
                teams.find((x) => x.members.some((m) => m.id === taskId))?.team
                  .id ??
                null;
              handleInspectTask(taskId, tab, sourceTeamId);
            }}
            onPostMessage={handlePostTeamMessage}
            onResumeTeam={handleResumeTeam}
            onDisbandTeam={handleDisbandTeam}
          />
        </Suspense>
      )}

      {/* Lazy Read-Only Output & Diff Drawer (Stacks at z-50 above TeamBoardDrawer when opened from a Team) */}
      {activeArtifactTask && (
        <Suspense fallback={null}>
          <LazyTaskArtifactDrawer
            key={`${activeArtifactTask.id}-${inspectedTask?.tab ?? "auto"}`}
            task={activeArtifactTask}
            events={inspectedTaskEvents}
            initialTab={inspectedTask?.tab}
            stacked={teamBoardDrawer.open}
            pinned={effectiveDrawerPinned}
            nativeDropEnabled={!previewFile && !settingsOpen && !editingProject}
            onTogglePin={isWideViewport && !compact ? toggleDrawerPin : undefined}
            providers={providers}
            onClose={() => setInspectedTask(null)}
            onBackToTeam={
              teamBoardDrawer.open
                ? () => setInspectedTask(null)
                : inspectedTask?.returnTeamId
                ? () => handleOpenTeamBoard(inspectedTask.returnTeamId!)
                : undefined
            }
            onSwitchToTask={(nextId, tab) =>
              handleInspectTask(nextId, tab, inspectedTask?.returnTeamId)
            }
            onRefreshEvents={loadTaskEvents}
            onStopTask={handleStopTask}
            onResumeTask={handleResumeTask}
            onChangeTaskProvider={handleChangeTaskProvider}
            onOpenTeamBoard={handleOpenTeamBoard}
            onQuickApprove={handleQuickApprove}
            onQuickMerge={handleQuickMerge}
            onArchiveTask={handleArchiveTask}
            onUnarchiveTask={handleUnarchiveTask}
            onDeleteTask={handleDeleteTask}
            onQuoteToMaster={handleQuoteTaskToMaster}
          />
        </Suspense>
      )}

      {/* Lazy Local Document & Code Preview Drawer (z-[60], overlays existing drawers without closing them) */}
      {previewFile && (
        <Suspense fallback={null}>
          <LazyFilePreviewDrawer
            key={`${previewFile.path}::${previewFile.baseDir ?? ""}`}
            target={previewFile}
            onClose={() => appStoreActions.setPreviewFile(null)}
          />
        </Suspense>
      )}

      {/* Per-Project Verification Gate, Delivery Policy & Autonomy Override Modal */}
      {editingProject && (
        <ProjectSettingsModal
          project={editingProject}
          globalAutonomyLevel={settings.defaultAutonomyLevel ?? "milestone"}
          onClose={() => setEditingProjectId(null)}
        />
      )}

      {/* Discoverable Settings Overview (Synced with AI) */}
      {settingsOpen && (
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
              tRef.current("common.toast.modelsRefreshed", {
                count: refreshed.length,
              })
            );
          }}
          onRefreshProviders={handleRefreshProviders}
          onClose={() => setSettingsOpen(false)}
          onSaved={(s) => {
            appStoreActions.setSettings(s);
            if (s.language) {
              onSyncBackendLocale(s.language);
            }
            api.checkHealth().then(appStoreActions.setHealth).catch(() => {});
            api.detectProviders().then(appStoreActions.setProviders).catch(() => {});
            showToast("success", tRef.current("common.toast.settingsSaved"));
          }}
          onResetMaster={handleResetMaster}
          onToast={showToast}
        />
      )}

      {/* Interactive Onboarding Spotlight Tour */}
      <OnboardingTour
        open={onboarding.tourOpen}
        stepIndex={onboarding.tourStep}
        onStepChange={onboarding.setTourStep}
        onClose={onboarding.closeTour}
        onComplete={onboarding.completeTour}
      />

      {/* Subtle Floating Toast */}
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
