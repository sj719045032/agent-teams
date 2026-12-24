import React, { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./lib/api";
import type {
  AppSettings,
  HealthStatus,
  MasterBusyEvent,
  MasterMessage,
  MasterStreamEvent,
  MasterTraceEvent,
  ModelInfo,
  Project,
  ProjectDiffResponse,
  ProviderBinaryStatus,
  Task,
  TaskEvent,
} from "./types";
import { I18nProvider, useI18n, type Locale } from "./i18n";
import { TopBar } from "./components/TopBar";
import { MasterChat } from "./components/MasterChat";
import { SettingsModal } from "./components/SettingsModal";
import {
  OnboardingQuickstart,
  OnboardingTour,
  useOnboarding,
} from "./components/onboarding";
import type { ArtifactTab } from "./components/TaskArtifactDrawer";
import type { DirectDiffTarget } from "./components/DirectDiffDrawer";
import type { WidgetContext } from "./components/widgets/WidgetRegistry";
import { AlertTriangle, X } from "lucide-react";

const LazyTaskArtifactDrawer = lazy(() =>
  import("./components/TaskArtifactDrawer").then((m) => ({
    default: m.TaskArtifactDrawer,
  }))
);

const LazyDirectDiffDrawer = lazy(() =>
  import("./components/DirectDiffDrawer").then((m) => ({
    default: m.DirectDiffDrawer,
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
  const [projects, setProjects] = useState<Project[]>([]);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [messages, setMessages] = useState<MasterMessage[]>([]);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [providers, setProviders] = useState<ProviderBinaryStatus[]>([]);
  const [settings, setSettings] = useState<AppSettings>({
    masterConversationId: null,
    stallTimeoutMinutes: 8,
    notificationsEnabled: true,
    ideCommand: "code",
    agyPath: "agy",
    defaultWorkerMode: "turbo",
    masterModel: "gemini-4-hydrogen-low",
    workerModel: "",
    language: "zh-CN",
    defaultWorkerProvider: "agy",
    masterProvider: "agy",
    providerPaths: {},
  });
  const [masterBusy, setMasterBusy] = useState<MasterBusyEvent>({
    busy: false,
    statusText: "",
  });
  const [masterStream, setMasterStream] = useState<MasterStreamEvent>({
    active: false,
    role: "assistant",
    text: "",
  });
  const [masterTrace, setMasterTrace] = useState<MasterTraceEvent>({
    active: false,
    steps: [],
  });
  const [taskStreams, setTaskStreams] = useState<Record<string, string>>({});

  // Extreme Single-Canvas UI State: Master Console + Optional Read-Only Artifact Drawer + Settings Overview
  const [compact, setCompact] = useState(false);
  const [inspectedTask, setInspectedTask] = useState<{
    id: string;
    tab?: ArtifactTab;
  } | null>(null);
  const [inspectedTaskEvents, setInspectedTaskEvents] = useState<TaskEvent[]>([]);
  const [directDiffTarget, setDirectDiffTarget] =
    useState<DirectDiffTarget | null>(null);
  const [health, setHealth] = useState<HealthStatus | null>(null);
  const [healthDismissed, setHealthDismissed] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [chatPrefill, setChatPrefill] = useState<string | undefined>(undefined);
  const [toast, setToast] = useState<{
    type: "info" | "success" | "error";
    text: string;
  } | null>(null);

  const inspectedTaskIdRef = useRef<string | null>(null);
  useEffect(() => {
    inspectedTaskIdRef.current = inspectedTask?.id ?? null;
  }, [inspectedTask]);

  const modelsRef = useRef(models);
  modelsRef.current = models;
  const projectsRef = useRef(projects);
  projectsRef.current = projects;
  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const compactRef = useRef(compact);
  compactRef.current = compact;
  const tRef = useRef(t);
  tRef.current = t;

  const onboarding = useOnboarding({
    projects,
    tasks,
    health,
    messages,
    settings,
  });
  const markOpenedDiffRef = useRef(onboarding.markOpenedDiff);
  markOpenedDiffRef.current = onboarding.markOpenedDiff;

  const showToast = useCallback(
    (type: "info" | "success" | "error", text: string) => {
      setToast({ type, text });
      setTimeout(() => {
        setToast((cur) => (cur?.text === text ? null : cur));
      }, 4200);
    },
    []
  );

  // Persist instant UI language switches to backend SQLite settings.
  useEffect(() => {
    persistLocaleRef.current = (nextLocale: Locale) => {
      const current = settingsRef.current;
      if (current.language === nextLocale) return;
      const nextSettings: AppSettings = { ...current, language: nextLocale };
      setSettings(nextSettings);
      api
        .saveSettings(nextSettings)
        .then((saved) => setSettings(saved))
        .catch((e) => showToast("error", String(e)));
    };
    return () => {
      persistLocaleRef.current = null;
    };
  }, [persistLocaleRef, showToast]);

  const loadAll = useCallback(async () => {
    try {
      const [p, tList, m, s] = await Promise.all([
        api.listProjects(),
        api.listTasks(true),
        api.listMasterMessages(),
        api.getSettings(),
      ]);
      setProjects(p);
      setTasks(tList);
      setMessages(m);
      setSettings(s);
      if (s.language) {
        onSyncBackendLocale(s.language);
      }
      api.listAvailableModels(false).then(setModels).catch(() => {});
      api.detectProviders().then(setProviders).catch(() => {});
      api.checkHealth().then(setHealth).catch(() => {});
    } catch (e) {
      showToast(
        "error",
        tRef.current("common.toast.initFailed", { error: String(e) })
      );
    }
  }, [showToast, onSyncBackendLocale]);

  const loadTaskEvents = useCallback(async (taskId: string) => {
    setInspectedTaskEvents((prev) =>
      prev.length > 0 && prev[0].taskId === taskId ? prev : []
    );
    try {
      const evs = await api.getTaskEvents(taskId);
      if (inspectedTaskIdRef.current === taskId) {
        setInspectedTaskEvents(evs);
      }
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    loadAll();

    let cancelled = false;
    const unsubs: Array<() => void> = [];
    const register = (p: Promise<() => void>) => {
      p.then((u) => {
        if (cancelled) {
          u();
        } else {
          unsubs.push(u);
        }
      });
    };

    register(api.onTasksUpdated(setTasks));
    register(
      api.onTaskUpdated((updatedTask) => {
        setTasks((prev) => {
          const idx = prev.findIndex((t) => t.id === updatedTask.id);
          if (idx === -1) return [updatedTask, ...prev];
          const next = prev.slice();
          next[idx] = updatedTask;
          return next;
        });
      })
    );
    register(api.onProjectsUpdated(setProjects));
    register(
      api.onMasterMessagesUpdated((msgs) => {
        setMessages(msgs);
        setMasterStream((cur) =>
          cur.active ? { active: false, role: "assistant", text: "" } : cur
        );
        setMasterTrace((cur) =>
          cur.active ? { active: false, steps: [] } : cur
        );
      })
    );
    register(api.onMasterBusy(setMasterBusy));
    register(api.onMasterStream(setMasterStream));
    register(api.onMasterTrace(setMasterTrace));
    register(api.onHealthUpdated(setHealth));
    register(
      api.onSettingsUpdated((s) => {
        setSettings(s);
        if (s.language) {
          onSyncBackendLocale(s.language);
        }
      })
    );
    register(
      api.onTaskStream((ev) => {
        setTaskStreams((prev) => {
          if (!ev.active) {
            if (!(ev.taskId in prev)) return prev;
            const next = { ...prev };
            delete next[ev.taskId];
            return next;
          }
          return { ...prev, [ev.taskId]: ev.text };
        });
      })
    );
    register(
      api.onTaskEvent((ev) => {
        if (inspectedTaskIdRef.current !== ev.taskId) return;
        setInspectedTaskEvents((prev) => {
          if (prev.length > 0 && prev[0].taskId !== ev.taskId) return [ev];
          if (prev.some((x) => x.id === ev.id)) return prev;
          return [...prev, ev];
        });
      })
    );
    register(
      api.onUiAction((evt) => {
        const p = evt.payload || {};
        switch (evt.kind) {
          case "open_diff": {
            const projectId =
              typeof p.projectId === "string" ? p.projectId : "";
            const taskId = typeof p.taskId === "string" ? p.taskId : "";
            if (projectId && p.diff) {
              const preloaded = p as unknown as ProjectDiffResponse;
              if (compactRef.current) {
                setCompact(false);
                void api.setCompactMode(false);
              }
              setInspectedTask(null);
              markOpenedDiffRef.current();
              setDirectDiffTarget({
                projectId,
                projectName: preloaded.projectName,
                projectPath: preloaded.projectPath,
                scope: preloaded.scope || "auto",
                commitRef: preloaded.commitRef ?? null,
                preloaded,
              });
            } else if (projectId) {
              if (compactRef.current) {
                setCompact(false);
                void api.setCompactMode(false);
              }
              setInspectedTask(null);
              markOpenedDiffRef.current();
              const proj = projectsRef.current.find((x) => x.id === projectId);
              setDirectDiffTarget({
                projectId,
                projectName: proj?.name,
                projectPath: proj?.path,
                scope: typeof p.scope === "string" ? p.scope : "auto",
                commitRef:
                  typeof p.commitRef === "string" ? p.commitRef : null,
                preloaded: null,
              });
            } else if (taskId) {
              if (compactRef.current) {
                setCompact(false);
                void api.setCompactMode(false);
              }
              setDirectDiffTarget(null);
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
              setDirectDiffTarget(null);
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
      })
    );

    return () => {
      cancelled = true;
      unsubs.forEach((u) => u());
    };
  }, [loadAll, showToast, onSyncBackendLocale]);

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
    async (text: string, attachmentIds: string[]) => {
      try {
        await api.sendMasterMessage(text, attachmentIds);
      } catch (e) {
        showToast(
          "error",
          tRef.current("common.toast.sendFailed", { error: String(e) })
        );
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

  const handleChangeMasterModel = useCallback(
    async (model: string) => {
      try {
        const updated = await api.setMasterModel(model);
        setSettings(updated);
        const label =
          modelsRef.current.find((m) => m.id === model)?.label ||
          model ||
          tRef.current("common.toast.defaultModel");
        showToast(
          "success",
          tRef.current("common.toast.masterModelSwitched", { model: label })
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
      showToast("info", tRef.current("common.toast.masterReset"));
    } catch (e) {
      showToast("error", String(e));
    }
  }, [showToast]);

  const handleInspectTask = useCallback((taskId: string, tab?: ArtifactTab) => {
    if (compactRef.current) {
      setCompact(false);
      void api.setCompactMode(false);
    }
    setDirectDiffTarget(null);
    setInspectedTask({ id: taskId, tab });
  }, []);

  const handleOpenProjectDiff = useCallback(
    (
      projectId: string,
      scope = "auto",
      commitRef?: string | null,
      preloaded?: ProjectDiffResponse | null
    ) => {
      if (compactRef.current) {
        setCompact(false);
        void api.setCompactMode(false);
      }
      setInspectedTask(null);
      markOpenedDiffRef.current();
      const proj = projectsRef.current.find((p) => p.id === projectId);
      setDirectDiffTarget({
        projectId,
        projectName: preloaded?.projectName ?? proj?.name,
        projectPath: preloaded?.projectPath ?? proj?.path,
        scope: preloaded?.scope ?? scope,
        commitRef: preloaded?.commitRef ?? commitRef ?? null,
        preloaded: preloaded ?? null,
      });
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

  const handleResumeTask = useCallback(
    async (task: Task) => {
      try {
        const msg = task.agyConversationId
          ? "上次执行被中断，请从中断处继续完成剩余任务。"
          : task.prompt;
        await api.sendToTask(
          task.id,
          msg,
          task.mode,
          task.mode === "turbo",
          task.model || undefined
        );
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

  const handleQuickApprove = useCallback(
    async (taskId: string) => {
      try {
        await api.sendToTask(
          taskId,
          "我已确认批准，请切 Turbo 模式继续完成剩余工作。",
          "turbo",
          true
        );
        showToast("success", tRef.current("common.toast.taskApproved"));
      } catch (e) {
        showToast("error", String(e));
      }
    },
    [showToast]
  );

  const handleQuoteTaskToMaster = useCallback((task: Task, hint?: string) => {
    const prefix = `针对 [${task.projectName}] 任务「${task.title}」(${task.id.slice(0, 8)}) `;
    setChatPrefill(hint ? `${prefix}${hint}` : `${prefix}：`);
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

  const handleSaveInlineSettings = useCallback(
    async (next: AppSettings) => {
      try {
        const modeChanged =
          next.defaultWorkerMode !== settingsRef.current.defaultWorkerMode;
        const saved = await api.saveSettings(next);
        if (modeChanged) {
          await api.setDefaultWorkerMode(saved.defaultWorkerMode, true);
        }
        setSettings(saved);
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

  const handleUpdatePartialSettings = useCallback(
    async (patch: Partial<AppSettings>) => {
      await handleSaveInlineSettings({ ...settingsRef.current, ...patch });
    },
    [handleSaveInlineSettings]
  );

  const handleRefreshProviders = useCallback(async () => {
    try {
      const detected = await api.detectProviders();
      setProviders(detected);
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

  const handleQuoteTextToMaster = useCallback((text: string) => {
    setChatPrefill(text);
  }, []);

  const handleClearPrefill = useCallback(() => {
    setChatPrefill(undefined);
  }, []);

  const widgetContext = useMemo<WidgetContext>(
    () => ({
      tasks,
      projects,
      settings,
      models,
      providers,
      onInspectTask: handleInspectTask,
      onStopTask: handleStopTask,
      onResumeTask: handleResumeTask,
      onQuickApprove: handleQuickApprove,
      onQuickMerge: handleQuickMerge,
      onArchiveTask: handleArchiveTask,
      onArchiveAllDone: handleArchiveAllDone,
      onQuoteTaskToMaster: handleQuoteTaskToMaster,
      onOpenProjectDiff: handleOpenProjectDiff,
      onDeleteProject: handleDeleteProject,
      onPromptMaster: handlePromptMaster,
      onSaveSettings: handleSaveInlineSettings,
      onRegisterRepo: handleRegisterRepo,
    }),
    [
      tasks,
      projects,
      settings,
      models,
      providers,
      handleInspectTask,
      handleStopTask,
      handleResumeTask,
      handleQuickApprove,
      handleQuickMerge,
      handleArchiveTask,
      handleArchiveAllDone,
      handleQuoteTaskToMaster,
      handleOpenProjectDiff,
      handleDeleteProject,
      handlePromptMaster,
      handleSaveInlineSettings,
      handleRegisterRepo,
    ]
  );

  const { runningCount, attentionCount } = useMemo(() => {
    let running = 0;
    let attention = 0;
    for (const t of tasks) {
      if (t.status === "running" || t.status === "queued") running++;
      else if (t.status === "waiting_input" || t.status === "error") attention++;
    }
    return { runningCount: running, attentionCount: attention };
  }, [tasks]);

  const activeArtifactTask = inspectedTask
    ? tasks.find((t) => t.id === inspectedTask.id) ?? null
    : null;

  const nativeDropEnabled =
    !activeArtifactTask && !directDiffTarget && !settingsOpen;

  const onboardingSlot = onboarding.shouldShowQuickstart ? (
    <OnboardingQuickstart
      projects={projects}
      tasks={tasks}
      health={health}
      messages={messages}
      settings={settings}
      progress={onboarding.progress}
      collapsed={onboarding.collapsed}
      busy={masterBusy.busy}
      onToggleCollapse={onboarding.toggleCollapsed}
      onDismiss={onboarding.dismiss}
      onStartTour={onboarding.startTour}
      onSendPrompt={(prompt) => handleSendMaster(prompt, [])}
      onFillPrompt={(prompt) => setChatPrefill(prompt)}
      onPickFolder={handlePickFolderForOnboarding}
      onUpdateSettings={handleUpdatePartialSettings}
      onOpenSettings={handleOpenSettings}
      onMarkFirstCommandSent={onboarding.markFirstCommandSent}
    />
  ) : null;

  return (
    <div className="h-screen w-screen flex flex-col overflow-hidden bg-[#090b10] text-slate-100">
      <TopBar
        tasks={tasks}
        projects={projects}
        runningCount={runningCount}
        attentionCount={attentionCount}
        compact={compact}
        onToggleCompact={handleToggleCompact}
        onOpenSettings={handleOpenSettings}
        onOpenOnboarding={onboarding.reopenQuickstart}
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
        onOpenProjectDiff={handleOpenProjectDiff}
        onDeleteProject={handleDeleteProject}
        onPromptMaster={handlePromptMaster}
      />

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
              className="p-0.5 rounded hover:bg-white/[0.1] cursor-pointer"
              title={t("common.health.dismiss")}
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      )}

      {/* Single-Canvas Master Console */}
      <main className="flex-1 min-h-0 overflow-hidden">
        <MasterChat
          messages={messages}
          tasks={tasks}
          projects={projects}
          busy={masterBusy}
          stream={masterStream}
          trace={masterTrace}
          models={models}
          masterModel={settings.masterModel}
          widgetContext={widgetContext}
          nativeDropEnabled={nativeDropEnabled}
          onChangeMasterModel={handleChangeMasterModel}
          onSend={handleSendMaster}
          onCancelMaster={handleCancelMaster}
          onReset={handleResetMaster}
          onInspectTask={handleInspectTask}
          onStopTask={handleStopTask}
          onResumeTask={handleResumeTask}
          onQuickApprove={handleQuickApprove}
          onQuickMerge={handleQuickMerge}
          onArchiveTask={handleArchiveTask}
          onQuoteTaskToMaster={handleQuoteTaskToMaster}
          prefillInput={chatPrefill}
          onClearPrefill={handleClearPrefill}
          onboardingSlot={onboardingSlot}
          onOpenOnboarding={onboarding.reopenQuickstart}
        />
      </main>

      {/* Lazy Read-Only Output & Diff Drawer (Zero Sub-Agent Chat Box!) */}
      {activeArtifactTask && (
        <Suspense fallback={null}>
          <LazyTaskArtifactDrawer
            key={`${activeArtifactTask.id}-${inspectedTask?.tab ?? "auto"}`}
            task={activeArtifactTask}
            events={inspectedTaskEvents}
            liveStreamText={taskStreams[activeArtifactTask.id] || ""}
            initialTab={inspectedTask?.tab}
            onClose={() => setInspectedTask(null)}
            onRefreshEvents={loadTaskEvents}
            onStopTask={handleStopTask}
            onResumeTask={handleResumeTask}
            onQuickApprove={handleQuickApprove}
            onQuickMerge={handleQuickMerge}
            onArchiveTask={handleArchiveTask}
            onUnarchiveTask={handleUnarchiveTask}
            onDeleteTask={handleDeleteTask}
            onQuoteToMaster={handleQuoteTaskToMaster}
          />
        </Suspense>
      )}

      {/* Lazy Direct Project Diff Drawer (0ms Preloaded Dual-Column Diff) */}
      {directDiffTarget && (
        <Suspense fallback={null}>
          <LazyDirectDiffDrawer
            key={`${directDiffTarget.projectId}-${directDiffTarget.scope}-${directDiffTarget.commitRef ?? ""}`}
            target={directDiffTarget}
            onClose={() => setDirectDiffTarget(null)}
            onQuoteToMaster={handleQuoteTextToMaster}
          />
        </Suspense>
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
            setModels(refreshed);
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
            setSettings(s);
            if (s.language) {
              onSyncBackendLocale(s.language);
            }
            api.checkHealth().then(setHealth).catch(() => {});
            api.detectProviders().then(setProviders).catch(() => {});
            showToast("success", tRef.current("common.toast.settingsSaved"));
          }}
          onResetMaster={handleResetMaster}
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
        <div
          className={`fixed bottom-5 right-5 z-50 px-4 py-2.5 rounded-xl text-[12.5px] font-medium shadow-xl border transition-all ${
            toast.type === "success"
              ? "bg-emerald-950/95 text-emerald-200 border-emerald-500/35"
              : toast.type === "error"
              ? "bg-rose-950/95 text-rose-200 border-rose-500/35"
              : "bg-[#151a28] text-slate-200 border-indigo-400/30"
          }`}
        >
          {toast.text}
        </div>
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
