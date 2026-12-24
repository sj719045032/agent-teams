import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  CheckCircle2,
  Code2,
  CornerDownLeft,
  FileDiff,
  FileText,
  GitBranch,
  GitMerge,
  Loader2,
  Maximize2,
  Minimize2,
  PauseCircle,
  Play,
  RefreshCw,
  ScrollText,
  ShieldCheck,
  Sparkles,
  Square,
  Terminal,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import type { DiffResult, Task, TaskEvent } from "../types";
import { api } from "../lib/api";
import { formatDuration, formatRelativeTime } from "../lib/format";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
import { AgentTimeline } from "./AgentTimeline";
import { DiffViewer } from "./DiffViewer";
import { ConfirmPopover } from "./ConfirmPopover";

export type ArtifactTab = "summary" | "timeline" | "diff";

interface TaskArtifactDrawerProps {
  task: Task;
  events: TaskEvent[];
  liveStreamText: string;
  initialTab?: ArtifactTab;
  onClose: () => void;
  onRefreshEvents: (taskId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onArchiveTask: (taskId: string) => void;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteToMaster: (task: Task, hint?: string) => void;
}

export const TaskArtifactDrawer: React.FC<TaskArtifactDrawerProps> = ({
  task,
  events,
  liveStreamText,
  initialTab,
  onClose,
  onRefreshEvents,
  onStopTask,
  onResumeTask,
  onQuickApprove,
  onQuickMerge,
  onArchiveTask,
  onUnarchiveTask,
  onDeleteTask,
  onQuoteToMaster,
}) => {
  const isRunning = task.status === "running" || task.status === "queued";
  const isWaiting = task.status === "waiting_input";
  const isError = task.status === "error";
  const isDone = task.status === "done";
  const isStopped = task.status === "stopped";
  const isArchived = task.status === "archived";
  const hasDiff =
    task.diffFilesCount > 0 || task.diffAdditions > 0 || task.diffDeletions > 0;

  const [tab, setTab] = useState<ArtifactTab>(() => {
    if (initialTab) return initialTab;
    if (isRunning) return "timeline";
    return "summary";
  });
  const [expanded, setExpanded] = useState<boolean>(initialTab === "diff");
  const [diff, setDiff] = useState<DiffResult | null>(null);
  const [diffLoading, setDiffLoading] = useState(false);
  const [merging, setMerging] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const [feedback, setFeedback] = useState<{
    type: "ok" | "err";
    text: string;
  } | null>(null);
  const [nowTs, setNowTs] = useState(() => Date.now());
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    onRefreshEvents(task.id);
  }, [task.id, onRefreshEvents]);

  useEffect(() => {
    if (!isRunning) return;
    const t = setInterval(() => setNowTs(Date.now()), 5000);
    return () => clearInterval(t);
  }, [isRunning]);

  const loadDiff = useCallback(async () => {
    setDiffLoading(true);
    try {
      const res = await api.getTaskDiff(task.id);
      setDiff(res);
    } catch {
      setDiff(null);
    } finally {
      setDiffLoading(false);
    }
  }, [task.id]);

  useEffect(() => {
    if (tab === "diff") {
      void loadDiff();
    }
  }, [tab, loadDiff]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const latestOutputText = useMemo(() => {
    if (liveStreamText.trim()) return liveStreamText;
    if (task.finalSummary?.trim()) return task.finalSummary;
    for (let i = events.length - 1; i >= 0; i--) {
      if (events[i].eventType === "assistant" && events[i].content.trim()) {
        return events[i].content;
      }
    }
    return "";
  }, [liveStreamText, task.finalSummary, events]);

  const elapsed = formatDuration(
    task.createdAt,
    isRunning ? nowTs : task.updatedAt ?? task.lastActivityAt
  );

  const handleSwitchTab = (next: ArtifactTab) => {
    setTab(next);
    if (next === "diff") setExpanded(true);
  };

  const handleMerge = async () => {
    setMerging(true);
    setFeedback(null);
    try {
      await onQuickMerge(task.id);
      void loadDiff();
    } finally {
      setMerging(false);
    }
  };

  const handleCleanupWorktree = async () => {
    setCleaning(true);
    setFeedback(null);
    try {
      const msg = await api.cleanupTaskWorktree(task.id, true);
      setFeedback({ type: "ok", text: msg });
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setCleaning(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-40 flex justify-end bg-black/45"
      onClick={onClose}
    >
      <aside
        onClick={(e) => e.stopPropagation()}
        style={{
          width: expanded ? "min(1280px, 94vw)" : "min(720px, 56vw)",
        }}
        className="h-full max-w-full bg-[#0d111b] border-l border-white/[0.09] shadow-[-20px_0_60px_rgba(0,0,0,0.7)] flex flex-col transition-[width] duration-200"
      >
        {/* Crisp 1-Row Header */}
        <div className="px-4 py-3 border-b border-white/[0.07] bg-[#101421] flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-2 min-w-0 flex-1">
            {isRunning && (
              <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0" />
            )}
            {isWaiting && (
              <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0" />
            )}
            {isError && <XCircle className="w-4 h-4 text-rose-400 shrink-0" />}
            {isDone && (
              <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0" />
            )}
            {isStopped && (
              <PauseCircle className="w-4 h-4 text-slate-400 shrink-0" />
            )}
            {isArchived && (
              <Archive className="w-4 h-4 text-slate-500 shrink-0" />
            )}

            <span className="px-1.5 py-0.5 rounded bg-indigo-500/18 text-indigo-300 text-[11px] font-medium shrink-0">
              {task.projectName}
            </span>

            <h3 className="text-[13.5px] font-semibold text-white truncate">
              {task.title}
            </h3>

            {task.isolationType === "worktree" && task.branchName && (
              <span className="hidden lg:inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-violet-500/15 text-violet-300 text-[10.5px] font-mono shrink-0">
                <GitBranch className="w-3 h-3" />
                <span className="max-w-[130px] truncate">{task.branchName}</span>
              </span>
            )}

            <span className="hidden sm:inline text-[11px] text-slate-500 font-mono tabular-nums shrink-0">
              {elapsed}
            </span>
          </div>

          <div className="flex items-center gap-1 shrink-0">
            {isRunning && (
              <button
                onClick={() => onStopTask(task.id)}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-rose-300 bg-rose-500/12 hover:bg-rose-500/25 border border-rose-500/25 cursor-pointer"
              >
                <Square className="w-3 h-3 fill-current" />
                停止
              </button>
            )}

            {isWaiting && (
              <button
                onClick={() => onQuickApprove(task.id)}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-amber-100 bg-amber-500/25 hover:bg-amber-500/35 border border-amber-400/35 cursor-pointer"
              >
                <ShieldCheck className="w-3.5 h-3.5" />
                一键放行
              </button>
            )}

            {(isStopped || isError) && (
              <button
                onClick={() => onResumeTask(task)}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-sky-100 bg-sky-500/20 hover:bg-sky-500/30 border border-sky-400/30 cursor-pointer"
              >
                <Play className="w-3 h-3 fill-current" />
                {isError ? "重试" : "续跑"}
              </button>
            )}

            {task.isolationType === "worktree" && !isRunning && (
              <button
                disabled={merging}
                onClick={() => void handleMerge()}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-emerald-100 bg-emerald-600/80 hover:bg-emerald-500 disabled:opacity-40 cursor-pointer"
              >
                {merging ? (
                  <Loader2 className="w-3 h-3 animate-spin" />
                ) : (
                  <GitMerge className="w-3.5 h-3.5" />
                )}
                合回主分支
              </button>
            )}

            <button
              onClick={() => api.openInIde(task.workdir)}
              title="在外部 IDE 中打开目录"
              className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
            >
              <Code2 className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => api.openInTerminal(task.workdir)}
              title="在终端中打开目录"
              className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
            >
              <Terminal className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() => setExpanded((v) => !v)}
              title={expanded ? "恢复侧栏宽度" : "宽屏展开"}
              className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
            >
              {expanded ? (
                <Minimize2 className="w-3.5 h-3.5" />
              ) : (
                <Maximize2 className="w-3.5 h-3.5" />
              )}
            </button>
            <button
              onClick={onClose}
              title="关闭 (Esc)"
              className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Clean Tab Bar */}
        <div className="px-4 h-9 border-b border-white/[0.06] bg-[#0b0e16] flex items-center justify-between gap-2 shrink-0">
          <div className="flex items-center gap-1">
            <button
              onClick={() => handleSwitchTab("summary")}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                tab === "summary"
                  ? "bg-indigo-500/20 text-indigo-200"
                  : "text-slate-400 hover:text-slate-200 hover:bg-white/[0.05]"
              }`}
            >
              <FileText className="w-3.5 h-3.5" />
              产出结论
            </button>

            <button
              onClick={() => handleSwitchTab("timeline")}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                tab === "timeline"
                  ? "bg-indigo-500/20 text-indigo-200"
                  : "text-slate-400 hover:text-slate-200 hover:bg-white/[0.05]"
              }`}
            >
              <ScrollText className="w-3.5 h-3.5" />
              执行轨迹
              {events.length > 0 && (
                <span className="text-[10.5px] font-mono text-slate-500">
                  ({events.length})
                </span>
              )}
            </button>

            <button
              onClick={() => handleSwitchTab("diff")}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                tab === "diff"
                  ? "bg-indigo-500/20 text-indigo-200"
                  : "text-slate-400 hover:text-slate-200 hover:bg-white/[0.05]"
              }`}
            >
              <FileDiff className="w-3.5 h-3.5" />
              代码 Diff
              {hasDiff && (
                <span className="text-[10.5px] font-mono">
                  <span className="text-emerald-400">+{task.diffAdditions}</span>{" "}
                  <span className="text-rose-400">-{task.diffDeletions}</span>
                </span>
              )}
            </button>
          </div>

          <div className="flex items-center gap-2 text-[11px] text-slate-500">
            {tab === "diff" ? (
              <button
                onClick={() => void loadDiff()}
                disabled={diffLoading}
                className="inline-flex items-center gap-1 text-slate-400 hover:text-slate-200 cursor-pointer"
              >
                <RefreshCw
                  className={`w-3 h-3 ${diffLoading ? "animate-spin" : ""}`}
                />
                刷新 Diff
              </button>
            ) : latestOutputText ? (
              <CopyButton text={latestOutputText} label="复制全文" />
            ) : null}
          </div>
        </div>

        {/* Optional Status Feedback Banner */}
        {(feedback || task.errorMessage || task.waitingReason) && (
          <div className="px-4 py-2 border-b border-white/[0.06] bg-[#121623] text-[12px] shrink-0">
            {feedback && (
              <p
                className={
                  feedback.type === "ok" ? "text-emerald-300" : "text-rose-300"
                }
              >
                {feedback.text}
              </p>
            )}
            {isError && task.errorMessage && (
              <p className="text-rose-300">报错：{task.errorMessage}</p>
            )}
            {isWaiting && task.waitingReason && (
              <p className="text-amber-200">等待确认：{task.waitingReason}</p>
            )}
          </div>
        )}

        {/* Main Pure Read-Only Content Area */}
        {tab === "diff" ? (
          <DiffViewer diff={diff} loading={diffLoading} />
        ) : tab === "timeline" ? (
          <div className="flex-1 overflow-y-auto px-5 py-4 min-h-0">
            <AgentTimeline
              task={task}
              events={events}
              liveStreamText={liveStreamText}
            />
          </div>
        ) : (
          <div
            ref={scrollRef}
            className="flex-1 overflow-y-auto px-6 py-5 min-h-0"
          >
            {latestOutputText ? (
              <div className="max-w-[760px] mx-auto">
                <div className="flex items-center justify-between mb-3 text-[11px] text-slate-500">
                  <span className="inline-flex items-center gap-1.5">
                    <Sparkles className="w-3.5 h-3.5 text-indigo-400" />
                    {isRunning ? "实时输出预览" : "子 Agent 最终产出"}
                  </span>
                  <span>更新于 {formatRelativeTime(task.lastActivityAt)}</span>
                </div>
                <div className="rounded-2xl border border-white/[0.07] bg-[#121624] p-5">
                  <MarkdownBlock
                    content={latestOutputText}
                    isStreaming={Boolean(liveStreamText && isRunning)}
                  />
                </div>
              </div>
            ) : (
              <div className="h-full flex flex-col items-center justify-center text-center text-slate-500 py-16 space-y-2">
                {isRunning ? (
                  <>
                    <Loader2 className="w-5 h-5 animate-spin text-indigo-400" />
                    <p className="text-[13px] text-slate-300">
                      {task.latestStepText || "正在执行中，尚无文字结论..."}
                    </p>
                    <button
                      onClick={() => handleSwitchTab("timeline")}
                      className="text-[12px] text-indigo-300 hover:underline cursor-pointer"
                    >
                      切换到执行轨迹查看实时工具调用 →
                    </button>
                  </>
                ) : (
                  <p className="text-[13px]">该任务暂无文字输出摘要。</p>
                )}
              </div>
            )}
          </div>
        )}

        {/* Slim Read-Only Footer: Route ALL follow-up back to Master Console */}
        <div className="px-4 h-12 border-t border-white/[0.07] bg-[#0a0d14] flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-2 min-w-0">
            <span
              className="text-[11px] font-mono text-slate-500 truncate max-w-[260px]"
              title={task.workdir}
            >
              {task.workdir}
            </span>
            <CopyButton text={task.workdir} title="复制工作目录" />
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            {task.isolationType === "worktree" && !isRunning && (
              <ConfirmPopover
                title="清理 Worktree 并归档？"
                description="将删除隔离目录与临时分支，请确认代码已合并或无需保留。"
                okText="确认清理"
                danger
                onConfirm={handleCleanupWorktree}
              >
                <button
                  disabled={cleaning}
                  className="px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-400 hover:text-amber-200 hover:bg-white/[0.06] cursor-pointer"
                >
                  清理 Worktree
                </button>
              </ConfirmPopover>
            )}

            {isArchived ? (
              <button
                onClick={() => onUnarchiveTask(task.id)}
                className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-300 hover:bg-white/[0.07] cursor-pointer"
              >
                <ArchiveRestore className="w-3.5 h-3.5" />
                取消归档
              </button>
            ) : !isRunning ? (
              <button
                onClick={() => {
                  onArchiveTask(task.id);
                  onClose();
                }}
                className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.07] cursor-pointer"
              >
                <Archive className="w-3.5 h-3.5" />
                归档
              </button>
            ) : null}

            <ConfirmPopover
              title="永久删除该任务？"
              description="删除后任务记录与日志不可恢复。"
              okText="删除"
              danger
              onConfirm={() => {
                onDeleteTask(task.id);
                onClose();
              }}
            >
              <button
                title="删除任务"
                className="p-1.5 rounded-lg text-slate-500 hover:text-rose-300 hover:bg-rose-500/10 cursor-pointer"
              >
                <Trash2 className="w-3.5 h-3.5" />
              </button>
            </ConfirmPopover>

            <button
              onClick={() => {
                onQuoteToMaster(
                  task,
                  tab === "diff"
                    ? "请基于最新代码 Diff："
                    : undefined
                );
                onClose();
              }}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer"
            >
              <CornerDownLeft className="w-3.5 h-3.5" />
              引用给总控继续指挥
            </button>
          </div>
        </div>
      </aside>
    </div>
  );
};
