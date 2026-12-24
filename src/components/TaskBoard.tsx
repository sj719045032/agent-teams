import React, { useEffect, useMemo, useState } from "react";
import { Popconfirm, Select } from "antd";
import {
  GitBranch,
  Square,
  CheckCircle2,
  AlertTriangle,
  XCircle,
  Clock,
  FolderGit2,
  Plus,
  ChevronDown,
  ChevronRight,
  GitMerge,
  Archive,
  ArchiveRestore,
  FileDiff,
  Eye,
  Pencil,
  Trash2,
  Play,
  Layers,
  ShieldCheck,
  Cpu,
  PauseCircle,
  Search,
  X,
  PanelRightOpen,
  ChevronUp,
} from "lucide-react";
import type { ModelInfo, Project, Task } from "../types";
import { formatDuration, formatRelativeTime, formatTokens } from "../lib/format";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";

/** Isolated 1-second timer leaf so ticking never re-renders the entire TaskBoard */
const LiveElapsedTimer: React.FC<{ startMs: number }> = React.memo(({ startMs }) => {
  const [text, setText] = useState(() => formatDuration(startMs));
  useEffect(() => {
    setText(formatDuration(startMs));
    const id = setInterval(() => setText(formatDuration(startMs)), 1000);
    return () => clearInterval(id);
  }, [startMs]);
  return (
    <span className="inline-flex items-center justify-end gap-1.5 text-sky-300 tabular-nums min-w-[56px]">
      <span className="w-1.5 h-1.5 rounded-full bg-sky-400 status-pulse shrink-0" />
      <span>{text}</span>
    </span>
  );
});

const stableCreatedSort = (a: Task, b: Task) =>
  b.createdAt - a.createdAt || a.id.localeCompare(b.id);

interface TaskBoardProps {
  projects: Project[];
  tasks: Task[];
  models: ModelInfo[];
  taskStreams: Record<string, string>;
  onSelectTask: (taskId: string) => void;
  onQuickPreviewTask: (taskId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onResumeAllStopped: (tasks: Task[]) => void;
  onArchiveTask: (taskId: string) => void;
  onArchiveAllDone: (tasks: Task[]) => void;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuickMerge: (taskId: string) => void;
  onQuickApprove: (taskId: string) => void;
  onReplyViaMaster: (task: Task) => void;
  onAddProject: () => void;
  onEditProject: (project: Project) => void;
  onDeleteProject: (projectId: string) => void;
  onQuickDispatch: (projectId?: string) => void;
}

export const TaskBoard: React.FC<TaskBoardProps> = ({
  projects,
  tasks,
  models,
  taskStreams,
  onSelectTask,
  onQuickPreviewTask,
  onStopTask,
  onResumeTask,
  onResumeAllStopped,
  onArchiveTask,
  onArchiveAllDone,
  onUnarchiveTask,
  onDeleteTask,
  onQuickMerge,
  onQuickApprove,
  onReplyViaMaster,
  onAddProject,
  onEditProject,
  onDeleteProject,
  onQuickDispatch,
}) => {
  const [groupBy, setGroupBy] = useState<"status" | "project">("status");
  const [projectFilter, setProjectFilter] = useState<string>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [showIdleProjects, setShowIdleProjects] = useState(false);
  const [showArchived, setShowArchived] = useState(false);
  const [expandedCardIds, setExpandedCardIds] = useState<Record<string, boolean>>({});

  const toggleInlineExpand = (taskId: string) => {
    setExpandedCardIds((prev) => ({ ...prev, [taskId]: !prev[taskId] }));
  };

  const filteredTasks = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return tasks.filter((t) => {
      if (projectFilter !== "all" && t.projectId !== projectFilter) return false;
      if (q) {
        const hay = `${t.title} ${t.projectName} ${t.branchName || ""} ${t.latestStepText}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [tasks, projectFilter, searchQuery]);

  const activeTasks = filteredTasks.filter((t) => t.status !== "archived");
  const archivedTasks = filteredTasks.filter((t) => t.status === "archived");

  // Stable sort for active/running groups so 550ms progress ticks NEVER make cards jump around!
  const attentionTasks = useMemo(
    () =>
      activeTasks
        .filter((t) => t.status === "waiting_input" || t.status === "error")
        .sort(stableCreatedSort),
    [activeTasks]
  );
  const runningTasks = useMemo(
    () =>
      activeTasks
        .filter((t) => t.status === "running" || t.status === "queued")
        .sort(stableCreatedSort),
    [activeTasks]
  );
  const stoppedTasks = useMemo(
    () =>
      activeTasks
        .filter((t) => t.status === "stopped")
        .sort(stableCreatedSort),
    [activeTasks]
  );
  const doneTasks = useMemo(
    () => activeTasks.filter((t) => t.status === "done"),
    [activeTasks]
  );

  const activeProjectIds = new Set(activeTasks.map((t) => t.projectId));
  const idleProjects = projects.filter((p) => !activeProjectIds.has(p.id));

  const projectOptions = useMemo(
    () => [
      { value: "all", label: `全部项目 (${projects.length})` },
      ...projects.map((p) => ({ value: p.id, label: p.name })),
    ],
    [projects]
  );

  const modelLabel = (id: string) => {
    if (!id) return "默认模型";
    return models.find((m) => m.id === id)?.label ?? id;
  };

  const compactSummary = (text: string | null) => {
    if (!text) return "";
    return text
      .replace(/```[\s\S]*?```/g, " ")
      .replace(/[#*`>_~]/g, "")
      .replace(/\s+/g, " ")
      .trim();
  };

  const renderTaskCard = (task: Task) => {
    const isRunning = task.status === "running" || task.status === "queued";
    const isWaiting = task.status === "waiting_input";
    const isError = task.status === "error";
    const isDone = task.status === "done";
    const isStopped = task.status === "stopped";
    const hasDiff =
      task.diffFilesCount > 0 || task.diffAdditions > 0 || task.diffDeletions > 0;

    const accentBorder = isWaiting
      ? "border-l-amber-400"
      : isError
      ? "border-l-rose-500"
      : isRunning
      ? "border-l-sky-400"
      : isDone
      ? "border-l-emerald-400"
      : "border-l-slate-500";

    return (
      <div
        key={task.id}
        onClick={() => onSelectTask(task.id)}
        className={`card-surface rounded-xl px-4 py-3.5 border-l-[3px] ${accentBorder} transition-all cursor-pointer group`}
      >
        {/* Row 1: Title as Hero + Live Time */}
        <div className="flex items-start justify-between gap-3">
          <h3 className="text-[14px] font-semibold text-slate-100 group-hover:text-white leading-snug line-clamp-1">
            {task.title}
          </h3>
          <div className="flex items-center gap-1.5 text-[11px] text-slate-400 shrink-0 font-mono tabular-nums pt-0.5">
            {isRunning ? (
              <LiveElapsedTimer startMs={task.createdAt} />
            ) : (
              <span className="inline-flex items-center justify-end gap-1 min-w-[56px]">
                <Clock className="w-3 h-3 text-slate-500 shrink-0" />
                {formatRelativeTime(task.updatedAt)}
              </span>
            )}
          </div>
        </div>

        {/* Row 2: Single-line fixed-height Metadata Line (prevents height wrap jitter) */}
        <div className="mt-1.5 h-5 flex items-center gap-1.5 flex-nowrap overflow-hidden text-[11px]">
          <span className="inline-flex items-center px-1.5 py-0.2 rounded bg-indigo-500/15 text-indigo-300 font-medium shrink-0">
            {task.projectName}
          </span>
          <span className="text-slate-600 shrink-0">·</span>
          <span
            className={`inline-flex items-center gap-1 font-mono min-w-0 shrink ${
              task.isolationType === "worktree"
                ? "text-violet-300"
                : "text-slate-400"
            }`}
          >
            <GitBranch className="w-2.5 h-2.5 shrink-0" />
            <span className="max-w-[140px] truncate">
              {task.branchName || (task.isolationType === "worktree" ? "worktree" : "direct")}
            </span>
          </span>
          <span className="text-slate-600 shrink-0">·</span>
          <span
            className={`shrink-0 ${
              task.mode === "turbo"
                ? "text-amber-300 font-medium"
                : "text-slate-400"
            }`}
          >
            {task.mode === "turbo" ? "⚡ turbo" : task.mode}
          </span>
          <span className="text-slate-600 shrink-0">·</span>
          <span
            className="inline-flex items-center gap-1 text-sky-300/90 min-w-0 truncate"
            title={`当前模型: ${modelLabel(task.model)}`}
          >
            <Cpu className="w-2.5 h-2.5 shrink-0" />
            <span className="truncate">{modelLabel(task.model)}</span>
          </span>
        </div>

        {/* Row 3: Fixed-height Live Status / Latest Step */}
        <div className="mt-2 h-5 flex items-center gap-2 text-[12px] leading-5">
          {isWaiting && <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0" />}
          {isError && <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />}
          {isDone && <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />}
          {isStopped && <PauseCircle className="w-3.5 h-3.5 text-slate-400 shrink-0" />}
          <p
            className={`truncate flex-1 ${
              isError
                ? "text-rose-300"
                : isWaiting
                ? "text-amber-200"
                : isRunning
                ? "text-slate-300"
                : "text-slate-400"
            }`}
          >
            {isError
              ? task.errorMessage || task.latestStepText
              : isWaiting
              ? task.waitingReason || task.latestStepText
              : isDone && task.finalSummary
              ? compactSummary(task.finalSummary) || task.latestStepText
              : task.latestStepText}
          </p>
        </div>

        {/* Inline Expandable Output Preview (zero page switch!) */}
        {expandedCardIds[task.id] && (() => {
          const liveText = taskStreams[task.id] || "";
          const previewContent =
            (isRunning && liveText.trim()) ||
            task.finalSummary?.trim() ||
            task.errorMessage?.trim() ||
            task.waitingReason?.trim() ||
            task.latestStepText;
          return (
            <div
              onClick={(e) => e.stopPropagation()}
              className="mt-2.5 rounded-lg bg-[#0b0e16] border border-white/[0.07] p-3 space-y-2"
            >
              <div className="flex items-center justify-between text-[11px] text-slate-400 border-b border-white/[0.05] pb-1.5">
                <span className="font-medium text-indigo-300">
                  {isRunning && liveText.trim() ? "实时输出预览" : "子 Agent 结果预览"}
                </span>
                <div className="flex items-center gap-1.5">
                  <CopyButton text={previewContent} label="复制" />
                  <button
                    onClick={() => onQuickPreviewTask(task.id)}
                    className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[11px] text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 cursor-pointer"
                  >
                    <PanelRightOpen className="w-3 h-3" />
                    侧栏看日志
                  </button>
                </div>
              </div>
              <div className="max-h-60 overflow-y-auto pr-1 scroll-stable">
                <MarkdownBlock
                  content={previewContent}
                  isStreaming={isRunning && Boolean(liveText.trim())}
                  className="text-[12.5px]"
                />
              </div>
            </div>
          );
        })()}

        {/* Row 4: Footer Stats + Contextual Actions */}
        <div
          className="mt-2.5 pt-2 border-t border-white/[0.05] flex items-center justify-between gap-2"
          onClick={(e) => e.stopPropagation()}
        >
          <div className="flex items-center gap-2 text-[11px] font-mono tabular-nums text-slate-400 min-w-0">
            {hasDiff ? (
              <span className="inline-flex items-center gap-1.5 shrink-0">
                <span className="text-slate-300">{task.diffFilesCount} 文件</span>
                <span className="text-emerald-400">+{task.diffAdditions}</span>
                <span className="text-rose-400">-{task.diffDeletions}</span>
              </span>
            ) : (
              <span className="text-slate-500 shrink-0">无代码改动</span>
            )}
            {task.totalTokens > 0 && (
              <span className="text-slate-500 shrink-0">
                · {formatTokens(task.totalTokens)} tok
              </span>
            )}
          </div>

          <div className="flex items-center gap-1 shrink-0">
            {(Boolean(task.finalSummary) ||
              Boolean(task.errorMessage) ||
              Boolean(task.waitingReason) ||
              Boolean(taskStreams[task.id])) && (
              <button
                onClick={() => toggleInlineExpand(task.id)}
                title={expandedCardIds[task.id] ? "收起内联结果" : "在卡片内直接展开结果"}
                className={`inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] transition-colors cursor-pointer ${
                  expandedCardIds[task.id]
                    ? "bg-indigo-500/20 text-indigo-200 border border-indigo-400/30"
                    : "text-slate-300 bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.07]"
                }`}
              >
                {expandedCardIds[task.id] ? (
                  <>
                    <ChevronUp className="w-3 h-3" />
                    收起
                  </>
                ) : (
                  <>
                    <ChevronDown className="w-3 h-3" />
                    展开结果
                  </>
                )}
              </button>
            )}

            <button
              onClick={() => onQuickPreviewTask(task.id)}
              title="右侧抽屉快捷预览完整输出与实时日志（不遮挡总控对话）"
              className="p-1 rounded-md text-slate-400 hover:text-indigo-200 hover:bg-indigo-500/15 transition-colors cursor-pointer"
            >
              <PanelRightOpen className="w-3.5 h-3.5" />
            </button>
            {isRunning && (
              <button
                onClick={() => onStopTask(task.id)}
                className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium text-rose-300 bg-rose-500/12 hover:bg-rose-500/22 border border-rose-500/20 transition-colors cursor-pointer"
              >
                <Square className="w-2.5 h-2.5 fill-current" />
                停止
              </button>
            )}

            {isWaiting && (
              <>
                <button
                  onClick={() => onQuickApprove(task.id)}
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium text-amber-200 bg-amber-500/20 hover:bg-amber-500/30 border border-amber-400/30 transition-colors cursor-pointer"
                >
                  <ShieldCheck className="w-3 h-3" />
                  切 Turbo 继续
                </button>
                <button
                  onClick={() => onReplyViaMaster(task)}
                  className="px-2 py-1 rounded-md text-[11px] text-slate-200 bg-white/[0.06] hover:bg-white/[0.12] transition-colors cursor-pointer"
                >
                  总控回复
                </button>
              </>
            )}

            {(isStopped || isError) && (
              <button
                onClick={() => onResumeTask(task)}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-[11px] font-medium text-sky-100 bg-sky-500/25 hover:bg-sky-500/35 border border-sky-400/35 transition-colors cursor-pointer"
              >
                <Play className="w-3 h-3 fill-current" />
                {isError ? "重试续跑" : "恢复续跑"}
              </button>
            )}

            {task.status === "archived" && (
              <>
                <button
                  onClick={() => onUnarchiveTask(task.id)}
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 transition-colors cursor-pointer"
                >
                  <ArchiveRestore className="w-3 h-3" />
                  取消归档
                </button>
                <Popconfirm
                  title="彻底删除这条任务记录？"
                  okText="删除"
                  cancelText="取消"
                  okButtonProps={{ danger: true }}
                  onConfirm={() => onDeleteTask(task.id)}
                >
                  <button
                    title="彻底删除"
                    className="p-1 rounded-md text-slate-500 hover:text-rose-400 hover:bg-rose-500/10 transition-colors cursor-pointer"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                </Popconfirm>
              </>
            )}

            {(isDone || isStopped || isError) && (
              <>
                <button
                  onClick={() => onSelectTask(task.id)}
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 transition-colors cursor-pointer"
                >
                  {hasDiff ? (
                    <>
                      <FileDiff className="w-3 h-3" />
                      验收 / Diff
                    </>
                  ) : (
                    <>
                      <Eye className="w-3 h-3" />
                      查看详情
                    </>
                  )}
                </button>
                {isDone && task.isolationType === "worktree" && (
                  <button
                    onClick={() => onQuickMerge(task.id)}
                    className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium text-emerald-200 bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/25 transition-colors cursor-pointer"
                  >
                    <GitMerge className="w-3 h-3" />
                    合并
                  </button>
                )}
                <button
                  onClick={() => onArchiveTask(task.id)}
                  title="归档任务（收入底部已归档）"
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.08] transition-colors cursor-pointer"
                >
                  <Archive className="w-3 h-3" />
                  归档
                </button>
              </>
            )}
          </div>
        </div>
      </div>
    );
  };

  return (
    <section className="flex flex-col h-full min-h-0 bg-[#090b10]">
      {/* Toolbar */}
      <div className="h-11 px-4 flex items-center justify-between gap-2 border-b border-white/[0.06] shrink-0 bg-[#0b0e15]">
        <div className="flex items-center gap-2 min-w-0">
          <div className="inline-flex p-0.5 rounded-lg bg-white/[0.04] border border-white/[0.06] shrink-0">
            <button
              onClick={() => setGroupBy("status")}
              className={`px-2.5 py-0.5 rounded-md text-[11.5px] font-medium transition-all cursor-pointer ${
                groupBy === "status"
                  ? "bg-indigo-500/25 text-indigo-200 shadow-sm"
                  : "text-slate-400 hover:text-slate-200"
              }`}
            >
              按状态
            </button>
            <button
              onClick={() => setGroupBy("project")}
              className={`px-2.5 py-0.5 rounded-md text-[11.5px] font-medium transition-all cursor-pointer ${
                groupBy === "project"
                  ? "bg-indigo-500/25 text-indigo-200 shadow-sm"
                  : "text-slate-400 hover:text-slate-200"
              }`}
            >
              按项目
            </button>
          </div>

          {projects.length > 0 && (
            <Select
              size="small"
              value={projectFilter}
              onChange={setProjectFilter}
              options={projectOptions}
              variant="filled"
              popupMatchSelectWidth={180}
              className="min-w-[120px] max-w-[165px]"
            />
          )}

          {/* Compact Search Box */}
          <div className="relative hidden md:flex items-center">
            <Search className="w-3 h-3 text-slate-500 absolute left-2.5 pointer-events-none" />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="搜索任务..."
              className="w-32 focus:w-44 transition-all bg-white/[0.04] text-[11.5px] text-slate-200 placeholder:text-slate-500 pl-7 pr-6 py-1 rounded-lg border border-white/[0.06] focus:outline-none focus:border-indigo-400/50"
            />
            {searchQuery && (
              <button
                onClick={() => setSearchQuery("")}
                className="absolute right-1.5 text-slate-500 hover:text-slate-200 cursor-pointer"
              >
                <X className="w-3 h-3" />
              </button>
            )}
          </div>
        </div>

        <button
          onClick={() =>
            onQuickDispatch(projectFilter !== "all" ? projectFilter : undefined)
          }
          disabled={projects.length === 0}
          className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-slate-200 bg-white/[0.05] hover:bg-indigo-500/20 hover:text-indigo-200 border border-white/[0.07] hover:border-indigo-400/30 disabled:opacity-35 transition-colors cursor-pointer shrink-0"
        >
          <Plus className="w-3.5 h-3.5" />
          直接派活
        </button>
      </div>

      {/* Main Scrollable Board */}
      <div className="flex-1 overflow-y-auto px-4 py-4 space-y-5 min-h-0 scroll-stable">
        {projects.length === 0 ? (
          <div className="h-full flex flex-col items-center justify-center text-center py-12">
            <div className="w-12 h-12 rounded-2xl bg-white/[0.04] border border-white/[0.07] flex items-center justify-center mb-3">
              <FolderGit2 className="w-5 h-5 text-slate-400" />
            </div>
            <p className="text-[14px] font-medium text-slate-200 mb-1">
              还没有登记任何代码项目
            </p>
            <p className="text-[12px] text-slate-500 max-w-xs mb-4">
              把平时在维护的几个本地仓库目录添加进来，总控大管家就能跨项目帮你分派任务。
            </p>
            <button
              onClick={onAddProject}
              className="inline-flex items-center gap-1.5 px-3.5 py-2 rounded-xl text-[12.5px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/30 transition-colors cursor-pointer"
            >
              <Plus className="w-3.5 h-3.5" />
              添加项目
            </button>
          </div>
        ) : groupBy === "status" ? (
          <>
            {/* 1. Needs Attention */}
            {attentionTasks.length > 0 && (
              <div className="space-y-2.5">
                <div className="flex items-center gap-2 text-[11.5px] font-semibold uppercase tracking-wider text-amber-300">
                  <AlertTriangle className="w-3.5 h-3.5" />
                  <span>待你处理 ({attentionTasks.length})</span>
                </div>
                <div className="space-y-2.5">{attentionTasks.map(renderTaskCard)}</div>
              </div>
            )}

            {/* 2. Running */}
            {runningTasks.length > 0 && (
              <div className="space-y-2.5">
                <div className="flex items-center gap-2 text-[11.5px] font-semibold uppercase tracking-wider text-sky-300">
                  <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse" />
                  <span>运行中 ({runningTasks.length})</span>
                </div>
                <div className="space-y-2.5">{runningTasks.map(renderTaskCard)}</div>
              </div>
            )}

            {/* 3. Stopped / Resumable (with one-click Resume All!) */}
            {stoppedTasks.length > 0 && (
              <div className="space-y-2.5">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2 text-[11.5px] font-semibold uppercase tracking-wider text-slate-300">
                    <PauseCircle className="w-3.5 h-3.5 text-slate-400" />
                    <span>已暂停 · 可续跑 ({stoppedTasks.length})</span>
                  </div>
                  {stoppedTasks.length >= 2 && (
                    <button
                      onClick={() => onResumeAllStopped(stoppedTasks)}
                      className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-sky-200 bg-sky-500/20 hover:bg-sky-500/30 border border-sky-400/30 transition-colors cursor-pointer"
                    >
                      <Play className="w-2.5 h-2.5 fill-current" />
                      全部恢复 ({stoppedTasks.length})
                    </button>
                  )}
                </div>
                <div className="space-y-2.5">{stoppedTasks.map(renderTaskCard)}</div>
              </div>
            )}

            {/* 4. Completed / Ready to Review (with one-click Archive All!) */}
            {doneTasks.length > 0 && (
              <div className="space-y-2.5">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2 text-[11.5px] font-semibold uppercase tracking-wider text-emerald-300">
                    <CheckCircle2 className="w-3.5 h-3.5" />
                    <span>已完成 · 待验收 ({doneTasks.length})</span>
                  </div>
                  {doneTasks.length >= 2 && (
                    <button
                      onClick={() => onArchiveAllDone(doneTasks)}
                      className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.08] transition-colors cursor-pointer"
                    >
                      <Archive className="w-3 h-3" />
                      全部归档
                    </button>
                  )}
                </div>
                <div className="space-y-2.5">{doneTasks.map(renderTaskCard)}</div>
              </div>
            )}

            {activeTasks.length === 0 && (
              <div className="rounded-2xl border border-dashed border-white/[0.08] bg-white/[0.015] p-8 text-center">
                <Layers className="w-6 h-6 text-slate-500 mx-auto mb-2" />
                <p className="text-[13px] text-slate-300 font-medium">
                  {searchQuery ? "没有匹配的任务" : "当前没有活跃任务"}
                </p>
                <p className="text-[12px] text-slate-500 mt-1">
                  {searchQuery
                    ? "换个关键词试试，或清空搜索框。"
                    : "在左侧直接对总控大管家派活，或点击右上角“直接派活”。"}
                </p>
              </div>
            )}

            {/* Collapsed Idle Projects */}
            {idleProjects.length > 0 && (
              <div className="pt-2 border-t border-white/[0.05]">
                <button
                  onClick={() => setShowIdleProjects((v) => !v)}
                  className="flex items-center gap-1.5 text-[12px] text-slate-400 hover:text-slate-200 transition-colors cursor-pointer"
                >
                  {showIdleProjects ? (
                    <ChevronDown className="w-3.5 h-3.5" />
                  ) : (
                    <ChevronRight className="w-3.5 h-3.5" />
                  )}
                  <span>空闲项目 ({idleProjects.length})</span>
                </button>
                {showIdleProjects && (
                  <div className="mt-2.5 grid grid-cols-1 gap-2">
                    {idleProjects.map((p) => (
                      <div
                        key={p.id}
                        className="flex items-center justify-between gap-2 px-3 py-2 rounded-xl bg-white/[0.025] border border-white/[0.05] hover:border-white/[0.1] transition-colors"
                      >
                        <div className="min-w-0">
                          <div className="flex items-center gap-2">
                            <span className="text-[12.5px] font-medium text-slate-200">
                              {p.name}
                            </span>
                            <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-white/[0.05] text-amber-300">
                              {p.defaultMode === "turbo" ? "⚡ turbo" : p.defaultMode}
                            </span>
                          </div>
                          <p className="text-[11px] text-slate-500 font-mono truncate">
                            {p.path}
                          </p>
                        </div>
                        <div className="flex items-center gap-1 shrink-0">
                          <button
                            onClick={() => onQuickDispatch(p.id)}
                            className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] text-indigo-300 hover:bg-indigo-500/20 transition-colors cursor-pointer"
                          >
                            <Play className="w-3 h-3" />
                            派活
                          </button>
                          <button
                            onClick={() => onEditProject(p)}
                            className="p-1 rounded-md text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                            title="编辑项目"
                          >
                            <Pencil className="w-3 h-3" />
                          </button>
                          <Popconfirm
                            title={`移除项目「${p.name}」？`}
                            description="仅从列表中移除并清理任务记录，绝不会删除本地代码目录。"
                            okText="确认移除"
                            cancelText="取消"
                            okButtonProps={{ danger: true }}
                            onConfirm={() => onDeleteProject(p.id)}
                          >
                            <button
                              className="p-1 rounded-md text-slate-500 hover:text-rose-400 hover:bg-rose-500/10 cursor-pointer"
                              title="移除项目"
                            >
                              <Trash2 className="w-3 h-3" />
                            </button>
                          </Popconfirm>
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            )}
          </>
        ) : (
          /* Group By Project View */
          <div className="space-y-4">
            {projects
              .filter((p) => projectFilter === "all" || p.id === projectFilter)
              .map((p) => {
                const pTasks = activeTasks.filter((t) => t.projectId === p.id);
                return (
                  <div
                    key={p.id}
                    className="rounded-2xl bg-white/[0.02] border border-white/[0.06] p-3.5 space-y-2.5"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <FolderGit2 className="w-4 h-4 text-indigo-400 shrink-0" />
                          <span className="text-[13.5px] font-semibold text-white truncate">
                            {p.name}
                          </span>
                          <span className="text-[10.5px] px-1.5 py-0.5 rounded-md bg-white/[0.05] text-slate-400">
                            {pTasks.length} 个活跃
                          </span>
                        </div>
                        <p className="text-[11px] text-slate-500 font-mono truncate mt-0.5">
                          {p.path}
                        </p>
                      </div>
                      <div className="flex items-center gap-1 shrink-0">
                        <button
                          onClick={() => onQuickDispatch(p.id)}
                          className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 cursor-pointer"
                        >
                          <Plus className="w-3 h-3" />
                          派活
                        </button>
                        <button
                          onClick={() => onEditProject(p)}
                          className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                          title="编辑项目"
                        >
                          <Pencil className="w-3.5 h-3.5" />
                        </button>
                        <Popconfirm
                          title={`移除项目「${p.name}」？`}
                          description="仅移除配置和任务记录，不会删除本地代码目录。"
                          okText="确认移除"
                          cancelText="取消"
                          okButtonProps={{ danger: true }}
                          onConfirm={() => onDeleteProject(p.id)}
                        >
                          <button
                            className="p-1.5 rounded-lg text-slate-500 hover:text-rose-400 hover:bg-rose-500/10 cursor-pointer"
                            title="移除项目"
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                          </button>
                        </Popconfirm>
                      </div>
                    </div>

                    {pTasks.length > 0 ? (
                      <div className="space-y-2">{pTasks.map(renderTaskCard)}</div>
                    ) : (
                      <p className="text-[12px] text-slate-500 px-1 py-1">
                        空闲中 {p.description ? `· ${p.description}` : ""}
                      </p>
                    )}
                  </div>
                );
              })}
          </div>
        )}

        {/* Archived Drawer */}
        {archivedTasks.length > 0 && (
          <div className="pt-2 border-t border-white/[0.05]">
            <button
              onClick={() => setShowArchived((v) => !v)}
              className="flex items-center gap-1.5 text-[12px] text-slate-500 hover:text-slate-300 transition-colors cursor-pointer"
            >
              {showArchived ? (
                <ChevronDown className="w-3.5 h-3.5" />
              ) : (
                <ChevronRight className="w-3.5 h-3.5" />
              )}
              <span>已归档任务 ({archivedTasks.length})</span>
            </button>
            {showArchived && (
              <div className="mt-2.5 space-y-2 opacity-75">
                {archivedTasks.map(renderTaskCard)}
              </div>
            )}
          </div>
        )}
      </div>
    </section>
  );
};
