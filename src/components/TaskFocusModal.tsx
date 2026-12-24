import React, { Suspense, lazy, useEffect, useMemo, useRef, useState } from "react";
import { Popconfirm, Select } from "antd";
import { Sender } from "@ant-design/x";
import {
  X,
  GitBranch,
  Terminal,
  Code2,
  GitMerge,
  Trash2,
  Square,
  RefreshCw,
  FileDiff,
  MessageSquareText,
  Archive,
  ArchiveRestore,
  ShieldCheck,
  CheckCircle2,
  AlertTriangle,
  Loader2,
  Cpu,
  Play,
  ArrowUp,
  ArrowDown,
  Sparkles,
  ImagePlus,
} from "lucide-react";
import type { DiffResult, MergeResult, ModelInfo, Task, TaskEvent } from "../types";
import { api } from "../lib/api";
import { formatDuration, formatTokens } from "../lib/format";
import { AgentTimeline } from "./AgentTimeline";
import { CopyButton } from "./CopyButton";
import { ErrorBoundary } from "./ErrorBoundary";
import {
  PendingAttachmentBar,
  pickAndUploadImages,
  uploadImageFiles,
  uploadImagePaths,
  useNativeImageDrop,
  type PendingAttachment,
} from "./AttachmentStrip";

const LazyDiffViewer = lazy(() =>
  import("./DiffViewer").then((m) => ({ default: m.DiffViewer }))
);

interface TaskFocusModalProps {
  task: Task;
  events: TaskEvent[];
  liveStreamText?: string;
  models: ModelInfo[];
  onClose: () => void;
  onRefreshEvents: (taskId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onArchiveTask: (taskId: string) => void;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
}

const MODE_OPTIONS = [
  { value: "turbo", label: "⚡ Turbo（全自动无阻断）" },
  { value: "auto", label: "Auto（标准自动）" },
  { value: "accept-edits", label: "Accept-Edits" },
  { value: "plan", label: "Plan 仅方案" },
];

export const TaskFocusModal: React.FC<TaskFocusModalProps> = ({
  task,
  events,
  liveStreamText = "",
  models,
  onClose,
  onRefreshEvents,
  onStopTask,
  onResumeTask,
  onArchiveTask,
  onUnarchiveTask,
  onDeleteTask,
}) => {
  const [tab, setTab] = useState<"logs" | "diff">(
    task.status === "done" && task.diffFilesCount > 0 ? "diff" : "logs"
  );
  const [diff, setDiff] = useState<DiffResult | null>(null);
  const [loadingDiff, setLoadingDiff] = useState(false);
  const [followup, setFollowup] = useState("");
  const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
  const [uploadingImage, setUploadingImage] = useState(false);
  const [followupMode, setFollowupMode] = useState<string>(task.mode);
  const [followupModel, setFollowupModel] = useState<string>(task.model);
  const [sending, setSending] = useState(false);
  const [actionBanner, setActionBanner] = useState<{
    type: "success" | "error" | "warn";
    text: string;
  } | null>(null);
  const [merging, setMerging] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const logContainerRef = useRef<HTMLDivElement>(null);
  const logEndRef = useRef<HTMLDivElement>(null);
  const didInitialScrollRef = useRef<string | null>(null);

  useEffect(() => {
    setFollowupMode(task.mode);
  }, [task.mode]);

  useEffect(() => {
    setFollowupModel(task.model);
  }, [task.model]);

  const modelOptions = useMemo(
    () => [
      { value: "", label: "跟随默认模型" },
      ...models.map((m) => ({ value: m.id, label: m.label })),
    ],
    [models]
  );

  const resolvedModelLabel =
    models.find((m) => m.id === (followupModel || task.model))?.label ||
    followupModel ||
    task.model ||
    "跟随 agy 默认模型";

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const loadDiff = async () => {
    setLoadingDiff(true);
    try {
      const res = await api.getTaskDiff(task.id);
      setDiff(res);
    } catch (e) {
      setActionBanner({ type: "error", text: `加载 Diff 失败: ${String(e)}` });
    } finally {
      setLoadingDiff(false);
    }
  };

  useEffect(() => {
    didInitialScrollRef.current = null;
    onRefreshEvents(task.id);
    loadDiff();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [task.id]);

  // Smart scroll positioning
  useEffect(() => {
    if (tab !== "logs" || events.length === 0) return;
    if (events[0]?.taskId !== task.id) return;
    const container = logContainerRef.current;
    if (!container) return;

    const isTaskRunning = task.status === "running" || task.status === "queued";

    if (didInitialScrollRef.current !== task.id) {
      didInitialScrollRef.current = task.id;
      requestAnimationFrame(() => {
        if (!isTaskRunning) {
          const latestOut = container.querySelector<HTMLElement>(
            '[data-latest-assistant="true"]'
          );
          if (latestOut) {
            latestOut.scrollIntoView({ behavior: "auto", block: "start" });
            return;
          }
        }
        logEndRef.current?.scrollIntoView({ behavior: "auto", block: "end" });
      });
      return;
    }

    if (isTaskRunning) {
      const distFromBottom =
        container.scrollHeight - container.scrollTop - container.clientHeight;
      if (distFromBottom < 140) {
        // Instant rAF scroll avoids 120ms smooth-scroll animation fighting / bouncy jitter
        const raf = requestAnimationFrame(() => {
          container.scrollTop = container.scrollHeight;
        });
        return () => cancelAnimationFrame(raf);
      }
    }
  }, [events.length, liveStreamText, tab, task.id, task.status]);

  const jumpTo = (where: "top" | "latest" | "bottom") => {
    const container = logContainerRef.current;
    if (!container) return;
    if (where === "top") {
      container.scrollTo({ top: 0, behavior: "smooth" });
    } else if (where === "bottom") {
      container.scrollTo({ top: container.scrollHeight, behavior: "smooth" });
    } else {
      const latestOut = container.querySelector<HTMLElement>(
        '[data-latest-assistant="true"]'
      );
      if (latestOut) {
        latestOut.scrollIntoView({ behavior: "smooth", block: "start" });
      } else {
        container.scrollTo({ top: container.scrollHeight, behavior: "smooth" });
      }
    }
  };

  const handlePickImages = async () => {
    setUploadingImage(true);
    try {
      const { added, error } = await pickAndUploadImages(attachments.length);
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (error) setActionBanner({ type: "error", text: error });
    } finally {
      setUploadingImage(false);
    }
  };

  const handlePasteFiles = async (files: FileList) => {
    setUploadingImage(true);
    try {
      const { added, error } = await uploadImageFiles(files, attachments.length);
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (error) setActionBanner({ type: "error", text: error });
    } finally {
      setUploadingImage(false);
    }
  };

  useNativeImageDrop(true, async (paths) => {
    setUploadingImage(true);
    try {
      const { added, error } = await uploadImagePaths(paths, attachments.length);
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (error) setActionBanner({ type: "error", text: error });
    } finally {
      setUploadingImage(false);
    }
  });

  const handleSendFollowup = async (forceApprove = false, val?: string) => {
    const raw = val ?? followup;
    const attIds = attachments.map((a) => a.meta.id);
    const msg = forceApprove
      ? raw.trim() || "我已确认授权，请切 Turbo 模式继续完成剩余任务。"
      : raw.trim();
    if ((!msg && attIds.length === 0) || sending) return;
    setSending(true);
    setActionBanner(null);
    try {
      const modeToSend = forceApprove ? "turbo" : followupMode;
      await api.sendToTask(
        task.id,
        msg,
        modeToSend,
        forceApprove || modeToSend === "turbo",
        followupModel,
        attIds
      );
      setFollowup("");
      setAttachments([]);
      setTab("logs");
    } catch (e) {
      setActionBanner({ type: "error", text: String(e) });
    } finally {
      setSending(false);
    }
  };

  const handleMerge = async () => {
    setMerging(true);
    setActionBanner(null);
    try {
      const res: MergeResult = await api.mergeTaskWorktree(task.id);
      if (res.success) {
        setActionBanner({ type: "success", text: res.message });
      } else {
        setActionBanner({
          type: res.hasConflicts ? "warn" : "error",
          text:
            res.message +
            (res.conflictedFiles.length > 0
              ? ` 冲突文件：${res.conflictedFiles.join(", ")}`
              : ""),
        });
      }
    } catch (e) {
      setActionBanner({ type: "error", text: String(e) });
    } finally {
      setMerging(false);
    }
  };

  const handleCleanup = async () => {
    setCleaning(true);
    setActionBanner(null);
    try {
      const msg = await api.cleanupTaskWorktree(task.id, true);
      setActionBanner({ type: "success", text: msg });
    } catch (e) {
      setActionBanner({ type: "error", text: String(e) });
    } finally {
      setCleaning(false);
    }
  };

  const isRunning = task.status === "running" || task.status === "queued";
  const isWaiting = task.status === "waiting_input";

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/72 backdrop-blur-md p-4 sm:p-6"
      onClick={onClose}
    >
      <div
        className="w-[92vw] max-w-[1380px] h-[88vh] rounded-2xl bg-[#0d1018] border border-white/[0.1] shadow-[0_24px_80px_rgba(0,0,0,0.75)] flex flex-col overflow-hidden"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="px-5 py-3.5 border-b border-white/[0.07] bg-[#101420] flex items-center justify-between gap-4 shrink-0">
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2 flex-wrap">
              <span className="px-2 py-0.5 rounded-md text-[11px] font-semibold bg-indigo-500/20 text-indigo-200 border border-indigo-400/25">
                {task.projectName}
              </span>
              <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-mono bg-white/[0.05] text-slate-300 border border-white/[0.07]">
                <GitBranch className="w-3 h-3 text-violet-400" />
                {task.isolationType === "worktree"
                  ? `worktree · ${task.branchName}`
                  : task.branchName || "direct"}
                {task.branchName && (
                  <CopyButton
                    text={task.branchName}
                    iconOnly
                    title="复制分支名"
                    className="!px-0.5 !py-0 ml-0.5"
                  />
                )}
              </span>
              <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium bg-sky-500/12 text-sky-300 border border-sky-400/20">
                <Cpu className="w-3 h-3" />
                {resolvedModelLabel}
              </span>
              <span className="text-[11px] font-mono text-slate-400">
                耗时{" "}
                {formatDuration(
                  task.createdAt,
                  isRunning ? undefined : task.updatedAt
                )}
                {task.totalTokens > 0
                  ? ` · ${formatTokens(task.totalTokens)} tok`
                  : ""}
              </span>
            </div>
            <h2 className="text-[16px] font-semibold text-white mt-1 truncate">
              {task.title}
            </h2>
          </div>

          {/* Right Action Bar */}
          <div className="flex items-center gap-1.5 shrink-0 flex-wrap justify-end">
            <div className="inline-flex rounded-lg border border-white/[0.08] bg-white/[0.04] overflow-hidden">
              <button
                onClick={() => api.openInTerminal(task.workdir)}
                className="inline-flex items-center gap-1.5 px-2.5 py-1.5 text-[12px] text-slate-200 hover:bg-white/[0.08] cursor-pointer"
                title={`在终端打开 ${task.workdir}`}
              >
                <Terminal className="w-3.5 h-3.5 text-slate-400" />
                终端
              </button>
              <div className="w-px bg-white/[0.08]" />
              <button
                onClick={() => api.openInIde(task.workdir)}
                className="inline-flex items-center gap-1.5 px-2.5 py-1.5 text-[12px] text-slate-200 hover:bg-white/[0.08] cursor-pointer"
                title="在外部 IDE 打开"
              >
                <Code2 className="w-3.5 h-3.5 text-sky-400" />
                IDE
              </button>
            </div>

            {task.isolationType === "worktree" && (
              <>
                <button
                  onClick={handleMerge}
                  disabled={merging || isRunning}
                  className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-emerald-100 bg-emerald-600/80 hover:bg-emerald-500 disabled:opacity-40 transition-colors cursor-pointer"
                >
                  {merging ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  ) : (
                    <GitMerge className="w-3.5 h-3.5" />
                  )}
                  合并回 {task.baseBranch || "main"}
                </button>
                <Popconfirm
                  title="清理 Worktree 并归档？"
                  description="将删除该隔离目录与临时分支，请确认改动已合并或无需保留。"
                  okText="确认清理"
                  cancelText="取消"
                  onConfirm={handleCleanup}
                  disabled={cleaning || isRunning}
                >
                  <button
                    disabled={cleaning || isRunning}
                    className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] text-slate-300 bg-white/[0.05] hover:bg-amber-500/20 hover:text-amber-200 border border-white/[0.08] disabled:opacity-40 cursor-pointer"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                    清理 Worktree
                  </button>
                </Popconfirm>
              </>
            )}

            {isRunning && (
              <button
                onClick={() => onStopTask(task.id)}
                className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-rose-200 bg-rose-600/75 hover:bg-rose-500 cursor-pointer"
              >
                <Square className="w-3 h-3 fill-current" />
                停止
              </button>
            )}

            {(task.status === "stopped" || task.status === "error") && (
              <button
                onClick={() => onResumeTask(task)}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-sky-100 bg-sky-600/85 hover:bg-sky-500 transition-colors cursor-pointer"
              >
                <Play className="w-3 h-3 fill-current" />
                {task.status === "error" ? "重试续跑" : "恢复续跑"}
              </button>
            )}

            {task.status === "archived" ? (
              <button
                onClick={() => onUnarchiveTask(task.id)}
                className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 cursor-pointer"
                title="取消归档，还原回主看板"
              >
                <ArchiveRestore className="w-3.5 h-3.5" />
                取消归档
              </button>
            ) : (
              <button
                onClick={() => {
                  onArchiveTask(task.id);
                  onClose();
                }}
                className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] text-slate-300 bg-white/[0.04] hover:text-white hover:bg-white/[0.09] border border-white/[0.07] cursor-pointer"
                title="归档任务（收进底部已归档列表，随时可还原）"
              >
                <Archive className="w-3.5 h-3.5" />
                归档
              </button>
            )}

            <Popconfirm
              title="彻底删除此任务记录？"
              description={
                task.isolationType === "worktree"
                  ? "同时会删除关联的隔离 Worktree 目录和临时分支，无法恢复。"
                  : "仅删除本 App 内的任务记录，不会改动主仓库代码。"
              }
              okText="确认删除"
              cancelText="取消"
              okButtonProps={{ danger: true }}
              onConfirm={() => {
                onDeleteTask(task.id);
                onClose();
              }}
            >
              <button
                className="p-1.5 rounded-lg text-slate-500 hover:text-rose-400 hover:bg-rose-500/10 cursor-pointer"
                title="彻底删除任务"
              >
                <Trash2 className="w-4 h-4" />
              </button>
            </Popconfirm>

            <div className="w-px h-5 bg-white/[0.08] mx-0.5" />

            <button
              onClick={onClose}
              className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.1] cursor-pointer"
              title="关闭 (Esc)"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Action Feedback Banner */}
        {actionBanner && (
          <div
            className={`px-5 py-2.5 text-[12.5px] flex items-center justify-between border-b shrink-0 ${
              actionBanner.type === "success"
                ? "bg-emerald-500/12 text-emerald-200 border-emerald-500/25"
                : actionBanner.type === "warn"
                ? "bg-amber-500/12 text-amber-200 border-amber-500/25"
                : "bg-rose-500/12 text-rose-200 border-rose-500/25"
            }`}
          >
            <div className="flex items-center gap-2">
              {actionBanner.type === "success" ? (
                <CheckCircle2 className="w-4 h-4 shrink-0" />
              ) : (
                <AlertTriangle className="w-4 h-4 shrink-0" />
              )}
              <span>{actionBanner.text}</span>
            </div>
            <button
              onClick={() => setActionBanner(null)}
              className="text-xs opacity-70 hover:opacity-100 cursor-pointer"
            >
              关闭
            </button>
          </div>
        )}

        {/* Waiting Action Strip */}
        {isWaiting && (
          <div className="px-5 py-2.5 bg-amber-500/[0.08] border-b border-amber-500/20 flex items-center justify-between gap-3 shrink-0">
            <div className="flex items-center gap-2 text-[12.5px] text-amber-200 min-w-0">
              <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0" />
              <span className="truncate">
                {task.waitingReason || "子 Agent 正在等待你的确认或补充指示"}
              </span>
            </div>
            <button
              onClick={() => handleSendFollowup(true)}
              disabled={sending}
              className="inline-flex items-center gap-1.5 px-3 py-1 rounded-lg text-[12px] font-medium bg-amber-500/25 hover:bg-amber-500/35 text-amber-100 border border-amber-400/35 shrink-0 cursor-pointer"
            >
              <ShieldCheck className="w-3.5 h-3.5" />
              切 Turbo 模式并继续
            </button>
          </div>
        )}

        {/* Tabs Bar */}
        <div className="px-5 h-10 border-b border-white/[0.06] flex items-center justify-between bg-[#0b0e15] shrink-0">
          <div className="flex items-center gap-1">
            <button
              onClick={() => setTab("logs")}
              className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12.5px] font-medium transition-colors cursor-pointer ${
                tab === "logs"
                  ? "bg-indigo-500/20 text-indigo-200"
                  : "text-slate-400 hover:text-slate-200"
              }`}
            >
              <MessageSquareText className="w-3.5 h-3.5" />
              对话与执行过程
            </button>
            <button
              onClick={() => {
                setTab("diff");
                loadDiff();
              }}
              className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12.5px] font-medium transition-colors cursor-pointer ${
                tab === "diff"
                  ? "bg-indigo-500/20 text-indigo-200"
                  : "text-slate-400 hover:text-slate-200"
              }`}
            >
              <FileDiff className="w-3.5 h-3.5" />
              代码 Diff
              {diff && diff.files.length > 0 && (
                <span className="ml-1 font-mono text-[11px] text-emerald-300">
                  +{diff.totalAdditions} / -{diff.totalDeletions}
                </span>
              )}
            </button>
          </div>

          <div className="flex items-center gap-2 text-[11px] text-slate-500 font-mono">
            {tab === "logs" && events.length > 3 && (
              <div className="inline-flex items-center gap-0.5 rounded-lg bg-white/[0.04] border border-white/[0.06] p-0.5 font-sans mr-1">
                <button
                  onClick={() => jumpTo("top")}
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[11px] text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                  title="回到最顶部"
                >
                  <ArrowUp className="w-3 h-3" />
                  顶部
                </button>
                <button
                  onClick={() => jumpTo("latest")}
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[11px] text-indigo-300 hover:text-white hover:bg-indigo-500/25 cursor-pointer"
                  title="跳到最新输出开头"
                >
                  <Sparkles className="w-3 h-3" />
                  最新输出
                </button>
                <button
                  onClick={() => jumpTo("bottom")}
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[11px] text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                  title="跳到底部"
                >
                  <ArrowDown className="w-3 h-3" />
                  底部
                </button>
              </div>
            )}

            <span className="truncate max-w-[300px] hidden md:inline">
              {task.workdir}
            </span>
            <CopyButton
              text={task.workdir}
              iconOnly
              title="复制工作目录路径"
            />
            {tab === "diff" && (
              <button
                onClick={loadDiff}
                disabled={loadingDiff}
                className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-slate-300 hover:text-white bg-white/[0.05] hover:bg-white/[0.1] cursor-pointer font-sans"
              >
                <RefreshCw
                  className={`w-3 h-3 ${loadingDiff ? "animate-spin" : ""}`}
                />
                刷新
              </button>
            )}
          </div>
        </div>

        {/* Body */}
        <div className="flex-1 min-h-0 overflow-hidden flex">
          {tab === "logs" ? (
            <div
              ref={logContainerRef}
              className="flex-1 overflow-y-auto px-6 py-5 bg-[#0a0d14] scroll-stable no-scroll-anchor"
            >
              <ErrorBoundary fallbackTitle="执行日志渲染异常">
                <AgentTimeline
                  task={task}
                  events={events}
                  liveStreamText={liveStreamText}
                />
              </ErrorBoundary>
              <div ref={logEndRef} />
            </div>
          ) : (
            <ErrorBoundary fallbackTitle="代码 Diff 视图渲染异常">
              <Suspense
                fallback={
                  <div className="flex-1 flex items-center justify-center text-slate-400 text-[13px] gap-2">
                    <Loader2 className="w-4 h-4 animate-spin text-indigo-400" />
                    正在加载代码 Diff 视图...
                  </div>
                }
              >
                <LazyDiffViewer diff={diff} loading={loadingDiff} />
              </Suspense>
            </ErrorBoundary>
          )}
        </div>

        {/* Bottom Direct Takeover Composer */}
        <div className="px-5 py-3 border-t border-white/[0.07] bg-[#101420] space-y-2 shrink-0">
          <div className="flex items-center justify-between gap-2 flex-wrap">
            <div className="flex items-center gap-2">
              <Select
                size="small"
                value={followupMode}
                onChange={(m) => {
                  setFollowupMode(m);
                  api.updateTaskMode(task.id, m).catch(() => {});
                }}
                options={MODE_OPTIONS}
                variant="filled"
                popupMatchSelectWidth={200}
                className="min-w-[165px]"
              />

              <Select
                size="small"
                showSearch
                optionFilterProp="label"
                value={followupModel}
                onChange={(mdl) => {
                  setFollowupModel(mdl);
                  api.updateTaskModel(task.id, mdl).catch(() => {});
                }}
                options={modelOptions}
                variant="filled"
                popupMatchSelectWidth={230}
                prefix={<Cpu className="w-3 h-3 text-sky-400 mr-0.5" />}
                className="min-w-[185px] max-w-[230px]"
              />
            </div>

            <span className="text-[11px] text-slate-500">
              直接向当前子 Agent 追问（延续原会话上下文 · Shift+Enter 换行）
            </span>
          </div>

          <Sender
            value={followup}
            onChange={setFollowup}
            onSubmit={(val) => handleSendFollowup(false, val)}
            onPasteFile={handlePasteFiles}
            loading={sending}
            placeholder="输入追问或补充指令，直接发给当前子 Agent（支持粘贴截图 / 选图）…"
            autoSize={{ minRows: 1, maxRows: 4 }}
            header={
              <PendingAttachmentBar
                items={attachments}
                onRemove={(id) =>
                  setAttachments((prev) => prev.filter((x) => x.meta.id !== id))
                }
                onAddClick={handlePickImages}
                uploading={uploadingImage}
              />
            }
            prefix={
              <button
                type="button"
                onClick={handlePickImages}
                disabled={uploadingImage || sending}
                title="添加图片附件（或直接 Cmd+V 粘贴截图）"
                className="p-1.5 rounded-lg text-slate-400 hover:text-indigo-300 hover:bg-white/[0.08] transition-colors cursor-pointer disabled:opacity-40"
              >
                <ImagePlus className="w-4 h-4" />
              </button>
            }
          />
        </div>
      </div>
    </div>
  );
};
