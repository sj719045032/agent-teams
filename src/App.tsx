import React, { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./lib/api";
import type {
  AppSettings,
  HealthStatus,
  MasterBusyEvent,
  MasterMessage,
  MasterStreamEvent,
  ModelInfo,
  Project,
  Task,
  TaskEvent,
} from "./types";
import { TopBar } from "./components/TopBar";
import { MasterChat } from "./components/MasterChat";
import { TaskBoard } from "./components/TaskBoard";
import { TaskFocusModal } from "./components/TaskFocusModal";
import { QuickOutputDrawer } from "./components/QuickOutputDrawer";
import { ProjectModal } from "./components/ProjectModal";
import { SettingsModal } from "./components/SettingsModal";
import { QuickDispatchModal } from "./components/QuickDispatchModal";
import { AlertTriangle, X } from "lucide-react";

export function App() {
  const [projects, setProjects] = useState<Project[]>([]);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [messages, setMessages] = useState<MasterMessage[]>([]);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [settings, setSettings] = useState<AppSettings>({
    masterConversationId: null,
    stallTimeoutMinutes: 8,
    notificationsEnabled: true,
    ideCommand: "code",
    agyPath: "agy",
    defaultWorkerMode: "turbo",
    masterModel: "gemini-4-hydrogen-low",
    workerModel: "",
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
  const [taskStreams, setTaskStreams] = useState<Record<string, string>>({});

  // UI state
  const [compact, setCompact] = useState(false);
  const [leftWidthPct, setLeftWidthPct] = useState<number>(() => {
    const saved = Number(localStorage.getItem("agent-teams:split-pct"));
    return saved >= 28 && saved <= 65 ? saved : 44;
  });
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [quickPreviewTaskId, setQuickPreviewTaskId] = useState<string | null>(null);
  const [selectedTaskEvents, setSelectedTaskEvents] = useState<TaskEvent[]>([]);
  const [health, setHealth] = useState<HealthStatus | null>(null);
  const [healthDismissed, setHealthDismissed] = useState(false);
  const inspectedTaskIdRef = useRef<string | null>(null);

  useEffect(() => {
    inspectedTaskIdRef.current = selectedTaskId ?? quickPreviewTaskId;
  }, [selectedTaskId, quickPreviewTaskId]);
  const [projectModal, setProjectModal] = useState<{
    open: boolean;
    editing: Project | null;
  }>({ open: false, editing: null });
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [quickDispatch, setQuickDispatch] = useState<{
    open: boolean;
    projectId?: string;
  }>({ open: false });
  const [chatPrefill, setChatPrefill] = useState<string | undefined>(undefined);
  const [toast, setToast] = useState<{
    type: "info" | "success" | "error";
    text: string;
  } | null>(null);

  const draggingRef = useRef(false);
  const containerRef = useRef<HTMLDivElement>(null);

  const showToast = useCallback(
    (type: "info" | "success" | "error", text: string) => {
      setToast({ type, text });
      setTimeout(() => {
        setToast((cur) => (cur?.text === text ? null : cur));
      }, 4200);
    },
    []
  );

  const loadAll = useCallback(async () => {
    try {
      const [p, t, m, s] = await Promise.all([
        api.listProjects(),
        api.listTasks(true),
        api.listMasterMessages(),
        api.getSettings(),
      ]);
      setProjects(p);
      setTasks(t);
      setMessages(m);
      setSettings(s);
      api.listAvailableModels(false).then(setModels).catch(() => {});
      api.checkHealth().then(setHealth).catch(() => {});
    } catch (e) {
      showToast("error", `初始化数据失败: ${String(e)}`);
    }
  }, [showToast]);

  const loadTaskEvents = useCallback(async (taskId: string) => {
    setSelectedTaskEvents((prev) =>
      prev.length > 0 && prev[0].taskId === taskId ? prev : []
    );
    try {
      const evs = await api.getTaskEvents(taskId);
      if (inspectedTaskIdRef.current === taskId) {
        setSelectedTaskEvents(evs);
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
        // Atomically swap messages + clear live stream bubble in one batched React commit (zero flash/jump!)
        setMessages(msgs);
        setMasterStream((cur) =>
          cur.active ? { active: false, role: "assistant", text: "" } : cur
        );
      })
    );
    register(api.onMasterBusy(setMasterBusy));
    register(api.onMasterStream(setMasterStream));
    register(api.onSettingsUpdated(setSettings));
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
        // Strictly match currently inspected task (FocusModal or QuickOutputDrawer) to avoid cross-task pollution!
        if (inspectedTaskIdRef.current !== ev.taskId) return;
        setSelectedTaskEvents((prev) => {
          if (prev.length > 0 && prev[0].taskId !== ev.taskId) return [ev];
          if (prev.some((x) => x.id === ev.id)) return prev;
          return [...prev, ev];
        });
      })
    );

    return () => {
      cancelled = true;
      unsubs.forEach((u) => u());
    };
  }, [loadAll]);

  // Resizable split drag handlers
  useEffect(() => {
    const onMove = (e: MouseEvent) => {
      if (!draggingRef.current || !containerRef.current) return;
      const rect = containerRef.current.getBoundingClientRect();
      const pct = ((e.clientX - rect.left) / rect.width) * 100;
      const clamped = Math.min(62, Math.max(30, pct));
      setLeftWidthPct(clamped);
    };
    const onUp = () => {
      if (draggingRef.current) {
        draggingRef.current = false;
        document.body.style.cursor = "";
        localStorage.setItem(
          "agent-teams:split-pct",
          String(Math.round(leftWidthPct))
        );
      }
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
  }, [leftWidthPct]);

  // Global shortcuts: Cmd+N (Quick Dispatch), Cmd+M (Toggle Compact Mode)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey)) return;
      const k = e.key.toLowerCase();
      if (k === "n" && projects.length > 0) {
        e.preventDefault();
        setQuickDispatch({ open: true });
      } else if (k === "m") {
        e.preventDefault();
        setCompact((cur) => {
          const next = !cur;
          api.setCompactMode(next);
          return next;
        });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [projects.length]);

  const handleToggleCompact = async () => {
    const next = !compact;
    setCompact(next);
    await api.setCompactMode(next);
  };

  const handleSendMaster = async (text: string, attachmentIds: string[]) => {
    try {
      await api.sendMasterMessage(text, attachmentIds);
    } catch (e) {
      showToast("error", `发送失败: ${String(e)}`);
    }
  };

  const handleCancelMaster = async () => {
    try {
      const cancelled = await api.cancelMasterTurn();
      if (cancelled) {
        showToast("info", "已中止当前总控推理轮次。");
      }
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleChangeMasterModel = async (model: string) => {
    try {
      const updated = await api.setMasterModel(model);
      setSettings(updated);
      const label = models.find((m) => m.id === model)?.label || model || "默认模型";
      showToast("success", `总控大管家已切换为 ${label}`);
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleResetMaster = async () => {
    try {
      await api.resetMasterContext();
      showToast("info", "总控对话已重置，项目与任务进度均保留。");
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleStopTask = async (taskId: string) => {
    try {
      await api.stopTask(taskId);
      showToast("info", "已请求停止该任务。");
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleResumeTask = async (task: Task) => {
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
      showToast("success", `已恢复任务「${task.title}」继续执行`);
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleResumeAllStopped = async (stopped: Task[]) => {
    let ok = 0;
    for (const t of stopped) {
      try {
        const msg = t.agyConversationId
          ? "上次执行被中断，请从中断处继续完成剩余任务。"
          : t.prompt;
        await api.sendToTask(
          t.id,
          msg,
          t.mode,
          t.mode === "turbo",
          t.model || undefined
        );
        ok++;
      } catch {
        // continue resuming remaining tasks
      }
    }
    showToast("success", `已恢复 ${ok} 个中断任务继续执行`);
  };

  const handleArchiveAllDone = async (done: Task[]) => {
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
        ? `已批量归档 ${ok} 个已完成任务`
        : `已归档 ${ok}/${done.length} 个任务，部分归档失败`
    );
  };

  const handleArchiveTask = async (taskId: string) => {
    try {
      await api.archiveTask(taskId);
      showToast("info", "已归档到看板底部，可随时取消归档。");
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleUnarchiveTask = async (taskId: string) => {
    try {
      await api.unarchiveTask(taskId);
      showToast("success", "已取消归档，任务已还原到主看板。");
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleDeleteTask = async (taskId: string) => {
    try {
      await api.deleteTask(taskId);
      showToast("info", "已删除任务记录。");
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleQuickMerge = async (taskId: string) => {
    try {
      const res = await api.mergeTaskWorktree(taskId);
      showToast(res.success ? "success" : "error", res.message);
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleQuickApprove = async (taskId: string) => {
    try {
      await api.sendToTask(
        taskId,
        "我已确认批准，请切 Turbo 模式继续完成剩余工作。",
        "turbo",
        true
      );
      showToast("success", "已切换为 Turbo 权限并恢复执行。");
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const handleDeleteProject = async (projectId: string) => {
    try {
      await api.deleteProject(projectId);
      showToast("info", "已移除项目。");
    } catch (e) {
      showToast("error", String(e));
    }
  };

  const activeTasks = tasks.filter((t) => t.status !== "archived");
  const runningCount = activeTasks.filter(
    (t) => t.status === "running" || t.status === "queued"
  ).length;
  const attentionCount = activeTasks.filter(
    (t) => t.status === "waiting_input" || t.status === "error"
  ).length;

  const selectedTask = selectedTaskId
    ? tasks.find((t) => t.id === selectedTaskId) ?? null
    : null;
  const quickPreviewTask =
    !selectedTask && quickPreviewTaskId
      ? tasks.find((t) => t.id === quickPreviewTaskId) ?? null
      : null;

  return (
    <div className="h-screen w-screen flex flex-col overflow-hidden bg-[#090b10] text-slate-100">
      <TopBar
        runningCount={runningCount}
        attentionCount={attentionCount}
        compact={compact}
        onToggleCompact={handleToggleCompact}
        onAddProject={() => setProjectModal({ open: true, editing: null })}
        onOpenSettings={() => setSettingsOpen(true)}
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
              onClick={() => setSettingsOpen(true)}
              className="px-2 py-0.5 rounded bg-amber-500/20 hover:bg-amber-500/30 text-[11px] font-medium cursor-pointer"
            >
              前往设置
            </button>
            <button
              onClick={() => setHealthDismissed(true)}
              className="p-0.5 rounded hover:bg-white/[0.1] cursor-pointer"
              title="忽略"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      )}

      {/* Main Split Body */}
      <main ref={containerRef} className="flex-1 flex min-h-0 overflow-hidden">
        {/* Left: Single Master Chat */}
        <div
          style={{ width: compact ? "100%" : `${leftWidthPct}%` }}
          className="h-full min-w-0 shrink-0"
        >
          <MasterChat
            messages={messages}
            tasks={activeTasks}
            projects={projects}
            busy={masterBusy}
            stream={masterStream}
            models={models}
            masterModel={settings.masterModel}
            compact={compact}
            nativeDropEnabled={
              !selectedTask &&
              !quickPreviewTask &&
              !quickDispatch.open &&
              !projectModal.open &&
              !settingsOpen
            }
            onChangeMasterModel={handleChangeMasterModel}
            onSend={handleSendMaster}
            onCancelMaster={handleCancelMaster}
            onReset={handleResetMaster}
            onSelectTask={(tid) => {
              if (compact) {
                setCompact(false);
                api.setCompactMode(false);
              }
              setQuickPreviewTaskId(null);
              setSelectedTaskId(tid);
            }}
            onQuickPreviewTask={(tid) => {
              if (compact) {
                setCompact(false);
                api.setCompactMode(false);
              }
              setSelectedTaskId(null);
              setQuickPreviewTaskId(tid);
            }}
            onAddProject={() => setProjectModal({ open: true, editing: null })}
            prefillInput={chatPrefill}
            onClearPrefill={() => setChatPrefill(undefined)}
          />
        </div>

        {/* Drag Handle + Right Board (Hidden in Compact Mode) */}
        {!compact && (
          <>
            <div
              onMouseDown={() => {
                draggingRef.current = true;
                document.body.style.cursor = "col-resize";
              }}
              className="w-1 shrink-0 bg-white/[0.05] hover:bg-indigo-500/50 active:bg-indigo-500/70 transition-colors cursor-col-resize"
              title="拖拽调整分栏宽度"
            />

            <div className="flex-1 h-full min-w-0">
              <TaskBoard
                projects={projects}
                tasks={tasks}
                models={models}
                taskStreams={taskStreams}
                onSelectTask={(tid) => {
                  setQuickPreviewTaskId(null);
                  setSelectedTaskId(tid);
                }}
                onQuickPreviewTask={(tid) => {
                  setSelectedTaskId(null);
                  setQuickPreviewTaskId(tid);
                }}
                onStopTask={handleStopTask}
                onResumeTask={handleResumeTask}
                onResumeAllStopped={handleResumeAllStopped}
                onArchiveTask={handleArchiveTask}
                onArchiveAllDone={handleArchiveAllDone}
                onUnarchiveTask={handleUnarchiveTask}
                onDeleteTask={handleDeleteTask}
                onQuickMerge={handleQuickMerge}
                onQuickApprove={handleQuickApprove}
                onReplyViaMaster={(t) =>
                  setChatPrefill(`针对 [${t.projectName}] 任务「${t.title}」：`)
                }
                onAddProject={() =>
                  setProjectModal({ open: true, editing: null })
                }
                onEditProject={(p) =>
                  setProjectModal({ open: true, editing: p })
                }
                onDeleteProject={handleDeleteProject}
                onQuickDispatch={(pid) =>
                  setQuickDispatch({ open: true, projectId: pid })
                }
              />
            </div>
          </>
        )}
      </main>

      {/* Non-blocking Quick Output Drawer on Right Side */}
      {quickPreviewTask && (
        <QuickOutputDrawer
          task={quickPreviewTask}
          events={selectedTaskEvents}
          liveStreamText={taskStreams[quickPreviewTask.id] || ""}
          onClose={() => setQuickPreviewTaskId(null)}
          onOpenFullModal={(tid) => {
            setQuickPreviewTaskId(null);
            setSelectedTaskId(tid);
          }}
          onRefreshEvents={loadTaskEvents}
          onStopTask={handleStopTask}
          onResumeTask={handleResumeTask}
        />
      )}

      {/* Focus Review Modal (90% width) */}
      {selectedTask && (
        <TaskFocusModal
          task={selectedTask}
          events={selectedTaskEvents}
          liveStreamText={taskStreams[selectedTask.id] || ""}
          models={models}
          onClose={() => setSelectedTaskId(null)}
          onRefreshEvents={loadTaskEvents}
          onStopTask={handleStopTask}
          onResumeTask={handleResumeTask}
          onArchiveTask={handleArchiveTask}
          onUnarchiveTask={handleUnarchiveTask}
          onDeleteTask={handleDeleteTask}
        />
      )}

      {/* Project Modal */}
      {projectModal.open && (
        <ProjectModal
          initial={projectModal.editing}
          onClose={() => setProjectModal({ open: false, editing: null })}
          onSaved={loadAll}
        />
      )}

      {/* Settings Modal */}
      {settingsOpen && (
        <SettingsModal
          settings={settings}
          models={models}
          logFile={health?.logFile}
          onRefreshModels={async () => {
            const refreshed = await api.listAvailableModels(true);
            setModels(refreshed);
            showToast("success", `已刷新 ${refreshed.length} 个可用模型`);
          }}
          onClose={() => setSettingsOpen(false)}
          onSaved={(s) => {
            setSettings(s);
            api.checkHealth().then(setHealth).catch(() => {});
            showToast("success", "设置已保存。");
          }}
          onResetMaster={handleResetMaster}
        />
      )}

      {/* Quick Direct Dispatch Modal */}
      {quickDispatch.open && (
        <QuickDispatchModal
          projects={projects}
          models={models}
          defaultModel={settings.workerModel}
          defaultProjectId={quickDispatch.projectId}
          onClose={() => setQuickDispatch({ open: false })}
        />
      )}

      {/* Subtle Floating Toast */}
      {toast && (
        <div
          className={`fixed bottom-5 right-5 z-50 px-4 py-2.5 rounded-xl text-[12.5px] font-medium shadow-xl border backdrop-blur-md transition-all ${
            toast.type === "success"
              ? "bg-emerald-950/90 text-emerald-200 border-emerald-500/35"
              : toast.type === "error"
              ? "bg-rose-950/90 text-rose-200 border-rose-500/35"
              : "bg-[#151a28]/95 text-slate-200 border-indigo-400/30"
          }`}
        >
          {toast.text}
        </div>
      )}
    </div>
  );
}

export default App;
