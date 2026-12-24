import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  CheckCircle2,
  ChevronDown,
  Code2,
  CornerDownLeft,
  FileDiff,
  FolderGit2,
  FolderPlus,
  GitMerge,
  Maximize2,
  Minimize2,
  PauseCircle,
  Play,
  Radar,
  Search,
  Settings,
  ShieldCheck,
  Sparkles,
  Square,
  Terminal,
  Trash2,
  XCircle,
} from "lucide-react";
import type { Project, Task } from "../types";
import { api } from "../lib/api";
import { formatDuration, formatRelativeTime } from "../lib/format";
import { ConfirmPopover } from "./ConfirmPopover";
import type { ArtifactTab } from "./TaskArtifactDrawer";

interface TopBarProps {
  tasks: Task[];
  projects: Project[];
  runningCount: number;
  attentionCount: number;
  compact: boolean;
  onToggleCompact: () => void;
  onOpenSettings: () => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onArchiveAllDone: (doneTasks: Task[]) => void;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onOpenProjectDiff: (
    projectId: string,
    scope?: string,
    commitRef?: string | null
  ) => void;
  onDeleteProject: (projectId: string) => void;
  onPromptMaster: (text: string, autoSend?: boolean) => void;
}

export const TopBar: React.FC<TopBarProps> = React.memo(
  ({
    tasks,
    projects,
    runningCount,
    attentionCount,
    compact,
    onToggleCompact,
    onOpenSettings,
    onInspectTask,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onQuickMerge,
    onArchiveTask,
    onArchiveAllDone,
    onUnarchiveTask,
    onDeleteTask,
    onQuoteTaskToMaster,
    onOpenProjectDiff,
    onDeleteProject,
    onPromptMaster,
  }) => {
    const [openMenu, setOpenMenu] = useState<"tasks" | "projects" | null>(null);
    const [taskFilter, setTaskFilter] = useState<"active" | "archived">("active");
    const [taskSearch, setTaskSearch] = useState("");
    const [nowTs, setNowTs] = useState(() => Date.now());
    const menuAreaRef = useRef<HTMLDivElement>(null);

    useEffect(() => {
      if (openMenu !== "tasks" || runningCount === 0) return;
      const t = setInterval(() => setNowTs(Date.now()), 5000);
      return () => clearInterval(t);
    }, [openMenu, runningCount]);

    useEffect(() => {
      if (!openMenu) return;
      const onMouseDown = (e: MouseEvent) => {
        if (
          menuAreaRef.current &&
          !menuAreaRef.current.contains(e.target as Node)
        ) {
          setOpenMenu(null);
        }
      };
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") setOpenMenu(null);
      };
      document.addEventListener("mousedown", onMouseDown);
      document.addEventListener("keydown", onKey);
      return () => {
        document.removeEventListener("mousedown", onMouseDown);
        document.removeEventListener("keydown", onKey);
      };
    }, [openMenu]);

    const activeTasks = useMemo(
      () => tasks.filter((t) => t.status !== "archived"),
      [tasks]
    );
    const archivedTasks = useMemo(
      () => tasks.filter((t) => t.status === "archived"),
      [tasks]
    );
    const doneTasks = useMemo(
      () => activeTasks.filter((t) => t.status === "done"),
      [activeTasks]
    );

    const visibleTasks = useMemo(() => {
      const base = taskFilter === "active" ? activeTasks : archivedTasks;
      const q = taskSearch.trim().toLowerCase();
      const filtered = q
        ? base.filter(
            (t) =>
              t.title.toLowerCase().includes(q) ||
              t.projectName.toLowerCase().includes(q) ||
              t.latestStepText.toLowerCase().includes(q)
          )
        : base;
      const rank = (s: string) =>
        s === "waiting_input"
          ? 0
          : s === "error"
          ? 1
          : s === "running" || s === "queued"
          ? 2
          : s === "stopped"
          ? 3
          : 4;
      return [...filtered].sort((a, b) => {
        const d = rank(a.status) - rank(b.status);
        return d !== 0 ? d : b.lastActivityAt - a.lastActivityAt;
      });
    }, [activeTasks, archivedTasks, taskFilter, taskSearch]);

    const activeCountByProject = useMemo(() => {
      const m = new Map<string, number>();
      for (const t of activeTasks) {
        if (t.status === "running" || t.status === "waiting_input") {
          m.set(t.projectId, (m.get(t.projectId) ?? 0) + 1);
        }
      }
      return m;
    }, [activeTasks]);

    const handlePickFolderToMaster = async () => {
      const dir = await api.pickDirectory();
      if (!dir) return;
      setOpenMenu(null);
      onPromptMaster(`请把本地目录 \`${dir}\` 接入项目列表。`, true);
    };

    return (
      <header
        data-tauri-drag-region
        className="h-11 shrink-0 flex items-center justify-between pl-[80px] pr-3.5 border-b border-white/[0.06] bg-[#0b0e15] select-none relative z-30"
      >
        {/* Left: Brand + 2 Transparent AI-Native Capsules */}
        <div
          ref={menuAreaRef}
          data-tauri-drag-region
          className="flex items-center gap-2 min-w-0"
        >
          <div className="flex items-center gap-2 mr-1 shrink-0">
            <div className="w-5 h-5 rounded-md bg-gradient-to-br from-indigo-500 via-violet-500 to-sky-400 flex items-center justify-center shadow-[0_0_12px_rgba(99,102,241,0.4)]">
              <Sparkles className="w-3 h-3 text-white" />
            </div>
            <span className="text-[13px] font-semibold tracking-tight text-white">
              Agent Teams
            </span>
          </div>

          {/* Capsule 1: Background Task Radar Popover (always available, compact-friendly) */}
          <div className="relative">
                <button
                  type="button"
                  onClick={() =>
                    setOpenMenu((cur) => (cur === "tasks" ? null : "tasks"))
                  }
                  className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer ${
                    openMenu === "tasks"
                      ? "bg-indigo-500/20 text-indigo-100 border-indigo-400/40"
                      : attentionCount > 0
                      ? "bg-amber-500/12 text-amber-200 border-amber-400/35 hover:bg-amber-500/20"
                      : runningCount > 0
                      ? "bg-sky-500/10 text-sky-200 border-sky-400/30 hover:bg-sky-500/18"
                      : "bg-white/[0.04] text-slate-300 border-white/[0.08] hover:bg-white/[0.08]"
                  }`}
                >
                  {attentionCount > 0 ? (
                    <AlertTriangle className="w-3 h-3 text-amber-400 shrink-0" />
                  ) : runningCount > 0 ? (
                    <span className="w-1.5 h-1.5 rounded-full bg-sky-400 status-pulse shrink-0" />
                  ) : (
                    <Radar className="w-3 h-3 text-slate-400 shrink-0" />
                  )}

                  <span className="tabular-nums">
                    {compact
                      ? attentionCount > 0
                        ? `${attentionCount} 待处理`
                        : runningCount > 0
                        ? `${runningCount} 运行`
                        : `${activeTasks.length}`
                      : attentionCount > 0 && runningCount > 0
                      ? `${runningCount} 运行中 · ${attentionCount} 待处理`
                      : attentionCount > 0
                      ? `${attentionCount} 待处理`
                      : runningCount > 0
                      ? `${runningCount} 运行中`
                      : activeTasks.length > 0
                      ? `任务 (${activeTasks.length})`
                      : "后台空闲"}
                  </span>
                  <ChevronDown
                    className={`w-3 h-3 opacity-70 transition-transform ${
                      openMenu === "tasks" ? "rotate-180" : ""
                    }`}
                  />
                </button>

                {openMenu === "tasks" && (
                  <div className="absolute left-0 top-full mt-2 w-[450px] max-w-[92vw] rounded-2xl bg-[#111522] border border-white/[0.11] shadow-[0_20px_60px_rgba(0,0,0,0.75)] overflow-hidden z-50">
                    {/* Popover Header */}
                    <div className="px-3.5 py-2.5 border-b border-white/[0.07] flex items-center justify-between gap-2 bg-[#141928]">
                      <div className="flex items-center gap-1">
                        <button
                          type="button"
                          onClick={() => setTaskFilter("active")}
                          className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                            taskFilter === "active"
                              ? "bg-indigo-500/25 text-indigo-200"
                              : "text-slate-400 hover:text-slate-200"
                          }`}
                        >
                          活跃 ({activeTasks.length})
                        </button>
                        <button
                          type="button"
                          onClick={() => setTaskFilter("archived")}
                          className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                            taskFilter === "archived"
                              ? "bg-indigo-500/25 text-indigo-200"
                              : "text-slate-400 hover:text-slate-200"
                          }`}
                        >
                          已归档 ({archivedTasks.length})
                        </button>
                      </div>

                      <div className="flex items-center gap-1.5">
                        {taskFilter === "active" && doneTasks.length > 0 && (
                          <button
                            type="button"
                            onClick={() => onArchiveAllDone(doneTasks)}
                            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.07] cursor-pointer"
                          >
                            <Archive className="w-3 h-3" />
                            归档已完成
                          </button>
                        )}
                      </div>
                    </div>

                    {/* Optional Search */}
                    {(activeTasks.length > 5 || archivedTasks.length > 5) && (
                      <div className="px-3 py-2 border-b border-white/[0.05] bg-[#0e121d]">
                        <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-white/[0.04] border border-white/[0.07]">
                          <Search className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                          <input
                            value={taskSearch}
                            onChange={(e) => setTaskSearch(e.target.value)}
                            placeholder="筛选任务标题或项目..."
                            className="w-full bg-transparent text-[12px] text-slate-200 placeholder:text-slate-500 focus:outline-none"
                          />
                        </div>
                      </div>
                    )}

                    {/* Task List */}
                    <div className="max-h-[420px] overflow-y-auto p-2 space-y-1">
                      {visibleTasks.length === 0 ? (
                        <div className="py-10 text-center text-[12px] text-slate-500">
                          {taskFilter === "active"
                            ? "当前没有活跃的后台任务，直接在总控台一句话派发即可。"
                            : "暂无已归档任务。"}
                        </div>
                      ) : (
                        visibleTasks.map((t) => {
                          const isRun =
                            t.status === "running" || t.status === "queued";
                          const isWait = t.status === "waiting_input";
                          const isErr = t.status === "error";
                          const isDone = t.status === "done";
                          const isStop = t.status === "stopped";
                          const isArch = t.status === "archived";
                          const hasDiff =
                            t.diffFilesCount > 0 ||
                            t.diffAdditions > 0 ||
                            t.diffDeletions > 0;

                          return (
                            <div
                              key={t.id}
                              onClick={() => {
                                setOpenMenu(null);
                                onInspectTask(t.id);
                              }}
                              className={`group rounded-xl px-3 py-2 border transition-colors cursor-pointer ${
                                isWait
                                  ? "bg-amber-500/[0.07] border-amber-400/30 hover:border-amber-400/50"
                                  : isErr
                                  ? "bg-rose-500/[0.06] border-rose-500/25 hover:border-rose-400/45"
                                  : isRun
                                  ? "bg-sky-500/[0.05] border-sky-400/25 hover:border-sky-400/45"
                                  : "bg-white/[0.02] border-white/[0.05] hover:bg-white/[0.05] hover:border-white/[0.12]"
                              }`}
                            >
                              <div className="flex items-center justify-between gap-2">
                                <div className="flex items-center gap-1.5 min-w-0 flex-1">
                                  {isRun && (
                                    <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0" />
                                  )}
                                  {isWait && (
                                    <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0" />
                                  )}
                                  {isErr && (
                                    <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
                                  )}
                                  {isDone && (
                                    <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                                  )}
                                  {isStop && (
                                    <PauseCircle className="w-3.5 h-3.5 text-slate-400 shrink-0" />
                                  )}
                                  {isArch && (
                                    <Archive className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                                  )}
                                  <span className="text-[12.5px] font-medium text-slate-100 truncate">
                                    {t.title}
                                  </span>
                                </div>

                                <span className="text-[10.5px] text-slate-500 tabular-nums shrink-0">
                                  {isRun
                                    ? formatDuration(t.createdAt, nowTs)
                                    : formatRelativeTime(t.lastActivityAt)}
                                </span>
                              </div>

                              <div className="mt-1 flex items-center justify-between gap-2">
                                <div className="flex items-center gap-1.5 min-w-0 text-[11px]">
                                  <span className="text-indigo-300/90 font-medium shrink-0">
                                    {t.projectName}
                                  </span>
                                  {hasDiff && (
                                    <span className="font-mono text-[10.5px] shrink-0">
                                      <span className="text-emerald-400">
                                        +{t.diffAdditions}
                                      </span>{" "}
                                      <span className="text-rose-400">
                                        -{t.diffDeletions}
                                      </span>
                                    </span>
                                  )}
                                  {(isRun || isWait || isErr) && (
                                    <span className="text-slate-400 truncate">
                                      ·{" "}
                                      {isErr
                                        ? t.errorMessage || t.latestStepText
                                        : isWait
                                        ? t.waitingReason || t.latestStepText
                                        : t.latestStepText}
                                    </span>
                                  )}
                                </div>

                                {/* Compact 1-click actions */}
                                <div
                                  className="flex items-center gap-1 shrink-0"
                                  onClick={(e) => e.stopPropagation()}
                                >
                                  {isWait && (
                                    <button
                                      onClick={() => onQuickApprove(t.id)}
                                      className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded bg-amber-500/25 text-amber-100 hover:bg-amber-500/35 text-[10.5px] font-medium cursor-pointer"
                                    >
                                      <ShieldCheck className="w-3 h-3" />
                                      放行
                                    </button>
                                  )}
                                  {isRun && (
                                    <button
                                      onClick={() => onStopTask(t.id)}
                                      title="停止任务"
                                      className="p-1 rounded text-rose-300 hover:bg-rose-500/20 cursor-pointer"
                                    >
                                      <Square className="w-3 h-3 fill-current" />
                                    </button>
                                  )}
                                  {(isStop || isErr) && (
                                    <button
                                      onClick={() => onResumeTask(t)}
                                      title={isErr ? "重试" : "续跑"}
                                      className="p-1 rounded text-sky-300 hover:bg-sky-500/20 cursor-pointer"
                                    >
                                      <Play className="w-3 h-3 fill-current" />
                                    </button>
                                  )}
                                  {isDone && hasDiff && (
                                    <button
                                      onClick={() => {
                                        setOpenMenu(null);
                                        onInspectTask(t.id, "diff");
                                      }}
                                      title="查看代码 Diff"
                                      className="p-1 rounded text-indigo-300 hover:bg-indigo-500/20 cursor-pointer"
                                    >
                                      <FileDiff className="w-3.5 h-3.5" />
                                    </button>
                                  )}
                                  {isDone && t.isolationType === "worktree" && (
                                    <button
                                      onClick={() => onQuickMerge(t.id)}
                                      title="合回主分支"
                                      className="p-1 rounded text-emerald-300 hover:bg-emerald-500/20 cursor-pointer"
                                    >
                                      <GitMerge className="w-3.5 h-3.5" />
                                    </button>
                                  )}
                                  <button
                                    onClick={() => {
                                      setOpenMenu(null);
                                      onQuoteTaskToMaster(t);
                                    }}
                                    title="引用给总控继续指挥"
                                    className="p-1 rounded text-slate-400 hover:text-indigo-200 hover:bg-white/[0.08] cursor-pointer"
                                  >
                                    <CornerDownLeft className="w-3.5 h-3.5" />
                                  </button>
                                  {isArch ? (
                                    <button
                                      onClick={() => onUnarchiveTask(t.id)}
                                      title="取消归档"
                                      className="p-1 rounded text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                                    >
                                      <ArchiveRestore className="w-3.5 h-3.5" />
                                    </button>
                                  ) : !isRun ? (
                                    <button
                                      onClick={() => onArchiveTask(t.id)}
                                      title="归档"
                                      className="p-1 rounded text-slate-500 hover:text-slate-200 hover:bg-white/[0.08] cursor-pointer"
                                    >
                                      <Archive className="w-3.5 h-3.5" />
                                    </button>
                                  ) : null}
                                  {isArch && (
                                    <ConfirmPopover
                                      title="永久删除？"
                                      okText="删除"
                                      danger
                                      onConfirm={() => onDeleteTask(t.id)}
                                    >
                                      <button
                                        title="永久删除"
                                        className="p-1 rounded text-slate-500 hover:text-rose-300 hover:bg-rose-500/15 cursor-pointer"
                                      >
                                        <Trash2 className="w-3.5 h-3.5" />
                                      </button>
                                    </ConfirmPopover>
                                  )}
                                </div>
                              </div>
                            </div>
                          );
                        })
                      )}
                    </div>
                  </div>
                )}
              </div>

              {/* Capsule 2: Transparent Projects Popover */}
              {!compact && (
              <div className="relative">
                <button
                  type="button"
                  onClick={() =>
                    setOpenMenu((cur) =>
                      cur === "projects" ? null : "projects"
                    )
                  }
                  className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer ${
                    openMenu === "projects"
                      ? "bg-indigo-500/20 text-indigo-100 border-indigo-400/40"
                      : "bg-white/[0.04] text-slate-300 border-white/[0.08] hover:bg-white/[0.08]"
                  }`}
                >
                  <FolderGit2 className="w-3 h-3 text-indigo-400 shrink-0" />
                  <span className="tabular-nums">
                    {projects.length > 0
                      ? `${projects.length} 项目`
                      : "接入项目"}
                  </span>
                  <ChevronDown
                    className={`w-3 h-3 opacity-70 transition-transform ${
                      openMenu === "projects" ? "rotate-180" : ""
                    }`}
                  />
                </button>

                {openMenu === "projects" && (
                  <div className="absolute left-0 top-full mt-2 w-[390px] max-w-[90vw] rounded-2xl bg-[#111522] border border-white/[0.11] shadow-[0_20px_60px_rgba(0,0,0,0.75)] overflow-hidden z-50">
                    <div className="px-3.5 py-2.5 border-b border-white/[0.07] bg-[#141928] flex items-center justify-between">
                      <span className="text-[12px] font-medium text-slate-200">
                        已接入项目 ({projects.length})
                      </span>
                      <span className="text-[10.5px] text-slate-500">
                        支持拖入文件夹或对话管理
                      </span>
                    </div>

                    <div className="max-h-[340px] overflow-y-auto p-2 space-y-1">
                      {projects.length === 0 ? (
                        <div className="py-8 px-4 text-center text-[12px] text-slate-400 space-y-2">
                          <p>还没有接入本地项目。</p>
                          <p className="text-[11px] text-slate-500">
                            直接把文件夹拖进总控台，或让总控帮你扫描本地 git 仓库。
                          </p>
                        </div>
                      ) : (
                        projects.map((p) => {
                          const activeCnt = activeCountByProject.get(p.id) ?? 0;
                          return (
                            <div
                              key={p.id}
                              onClick={() => {
                                setOpenMenu(null);
                                onPromptMaster(`@${p.name} `);
                              }}
                              className="group rounded-xl px-3 py-2 bg-white/[0.02] hover:bg-white/[0.05] border border-white/[0.05] hover:border-indigo-400/30 transition-colors cursor-pointer"
                            >
                              <div className="flex items-center justify-between gap-2">
                                <div className="flex items-center gap-1.5 min-w-0">
                                  <span className="text-[12.5px] font-medium text-slate-100 truncate">
                                    {p.name}
                                  </span>
                                  {activeCnt > 0 && (
                                    <span className="text-[10px] px-1.5 py-0.2 rounded bg-sky-500/18 text-sky-300 shrink-0">
                                      {activeCnt} 活跃
                                    </span>
                                  )}
                                </div>

                                <div
                                  className="flex items-center gap-0.5 opacity-85 group-hover:opacity-100 shrink-0"
                                  onClick={(e) => e.stopPropagation()}
                                >
                                  <button
                                    onClick={() => {
                                      setOpenMenu(null);
                                      onOpenProjectDiff(p.id, "auto");
                                    }}
                                    title="查看最新代码 Diff"
                                    className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[11px] font-medium text-indigo-300 hover:text-indigo-100 hover:bg-indigo-500/20 cursor-pointer"
                                  >
                                    <FileDiff className="w-3.5 h-3.5" />
                                    <span>看 Diff</span>
                                  </button>
                                  <button
                                    onClick={() => api.openInIde(p.path)}
                                    title="在 IDE 中打开"
                                    className="p-1 rounded text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                                  >
                                    <Code2 className="w-3.5 h-3.5" />
                                  </button>
                                  <button
                                    onClick={() => api.openInTerminal(p.path)}
                                    title="在终端中打开"
                                    className="p-1 rounded text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                                  >
                                    <Terminal className="w-3.5 h-3.5" />
                                  </button>
                                  <ConfirmPopover
                                    title={`移除项目「${p.name}」？`}
                                    description="仅从 Agent Teams 移除，不会删除本地代码文件。"
                                    okText="移除"
                                    danger
                                    onConfirm={() => onDeleteProject(p.id)}
                                  >
                                    <button
                                      title="移除项目"
                                      className="p-1 rounded text-slate-500 hover:text-rose-300 hover:bg-rose-500/15 cursor-pointer"
                                    >
                                      <Trash2 className="w-3.5 h-3.5" />
                                    </button>
                                  </ConfirmPopover>
                                </div>
                              </div>

                              <p
                                className="mt-0.5 text-[11px] font-mono text-slate-500 truncate"
                                title={p.path}
                              >
                                {p.path}
                              </p>
                              {p.description && (
                                <p className="mt-0.5 text-[11px] text-slate-400 truncate">
                                  {p.description}
                                </p>
                              )}
                            </div>
                          );
                        })
                      )}
                    </div>

                    {/* AI-Native Project Actions Footer */}
                    <div className="px-3 py-2 border-t border-white/[0.07] bg-[#0e121d] flex items-center justify-between gap-2">
                      <button
                        type="button"
                        onClick={() => {
                          setOpenMenu(null);
                          onPromptMaster(
                            "请帮我扫描本地常用目录（如 ~/work 和 ~/learn）下的 git 仓库，列出哪些还没接入项目。",
                            true
                          );
                        }}
                        className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/18 hover:bg-indigo-500/28 border border-indigo-400/30 cursor-pointer"
                      >
                        <Sparkles className="w-3 h-3" />
                        AI 扫描本地仓库
                      </button>

                      <button
                        type="button"
                        onClick={() => void handlePickFolderToMaster()}
                        className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] text-slate-300 hover:text-white bg-white/[0.04] hover:bg-white/[0.09] border border-white/[0.08] cursor-pointer"
                      >
                        <FolderPlus className="w-3.5 h-3.5 text-slate-400" />
                        选文件夹接入
                      </button>
                    </div>
                  </div>
                )}
              </div>
              )}
        </div>

        {/* Right: Minimal Utility Icons Only */}
        <div className="flex items-center gap-1.5 shrink-0">
          <button
            onClick={onToggleCompact}
            title={compact ? "展开完整视图 (⌘M)" : "切换迷你置顶浮窗 (⌘M)"}
            className={`inline-flex items-center gap-1.5 px-2 py-1 rounded-lg text-[12px] font-medium border transition-colors cursor-pointer ${
              compact
                ? "bg-indigo-500/20 text-indigo-200 border-indigo-400/35 hover:bg-indigo-500/30"
                : "text-slate-400 hover:text-slate-200 bg-white/[0.03] hover:bg-white/[0.08] border-white/[0.06]"
            }`}
          >
            {compact ? (
              <>
                <Maximize2 className="w-3.5 h-3.5" />
                展开
              </>
            ) : (
              <Minimize2 className="w-3.5 h-3.5" />
            )}
          </button>

          <button
            onClick={onOpenSettings}
            title="全局配置总览（也可直接跟总控对话修改）"
            className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] border border-transparent hover:border-white/[0.07] transition-colors cursor-pointer"
          >
            <Settings className="w-4 h-4" />
          </button>
        </div>
      </header>
    );
  }
);
