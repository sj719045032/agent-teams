import React, { useEffect, useRef, useState } from "react";
import { Sender } from "@ant-design/x";
import {
  X,
  Maximize2,
  GitBranch,
  Square,
  Play,
  Terminal,
  Code2,
  CheckCircle2,
  AlertTriangle,
  XCircle,
  Loader2,
  ImagePlus,
  MessageSquareText,
  Sparkles,
} from "lucide-react";
import type { Task, TaskEvent } from "../types";
import { api } from "../lib/api";
import { formatClock, formatTokens } from "../lib/format";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
import { ErrorBoundary } from "./ErrorBoundary";
import {
  PendingAttachmentBar,
  pickAndUploadImages,
  uploadImageFiles,
  type PendingAttachment,
} from "./AttachmentStrip";

interface QuickOutputDrawerProps {
  task: Task;
  events: TaskEvent[];
  liveStreamText?: string;
  onClose: () => void;
  onOpenFullModal: (taskId: string) => void;
  onRefreshEvents: (taskId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
}

export const QuickOutputDrawer: React.FC<QuickOutputDrawerProps> = ({
  task,
  events,
  liveStreamText = "",
  onClose,
  onOpenFullModal,
  onRefreshEvents,
  onStopTask,
  onResumeTask,
}) => {
  const [view, setView] = useState<"output" | "logs">("output");
  const [followup, setFollowup] = useState("");
  const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
  const [uploading, setUploading] = useState(false);
  const [sending, setSending] = useState(false);
  const [errMsg, setErrMsg] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const stickBottomRef = useRef(true);

  const isRunning = task.status === "running" || task.status === "queued";

  useEffect(() => {
    onRefreshEvents(task.id);
  }, [task.id, onRefreshEvents]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el || !stickBottomRef.current) return;
    const raf = requestAnimationFrame(() => {
      el.scrollTop = el.scrollHeight;
    });
    return () => cancelAnimationFrame(raf);
  }, [liveStreamText, events.length, view]);

  const handleScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    stickBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 90;
  };

  // Extract the richest latest output text (live stream > latest assistant event > finalSummary > error/waiting)
  const latestOutputText = (() => {
    if (isRunning && liveStreamText.trim()) return liveStreamText;
    const assistantEvents = events.filter(
      (e) =>
        e.taskId === task.id &&
        (e.eventType === "done" || e.stepType === "agent_response") &&
        e.content.trim().length > 0
    );
    if (assistantEvents.length > 0) {
      return assistantEvents[assistantEvents.length - 1].content.trim();
    }
    if (task.finalSummary?.trim()) return task.finalSummary.trim();
    if (task.errorMessage?.trim()) return `**执行出错**\n\n${task.errorMessage.trim()}`;
    if (task.waitingReason?.trim()) return `**等待确认**\n\n${task.waitingReason.trim()}`;
    return "";
  })();

  const taskEvents = events.filter((e) => e.taskId === task.id);

  const handlePickImages = async () => {
    setUploading(true);
    setErrMsg(null);
    try {
      const { added, error } = await pickAndUploadImages(attachments.length);
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (error) setErrMsg(error);
    } finally {
      setUploading(false);
    }
  };

  const handlePasteFiles = async (files: FileList) => {
    setUploading(true);
    setErrMsg(null);
    try {
      const { added, error } = await uploadImageFiles(files, attachments.length);
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (error) setErrMsg(error);
    } finally {
      setUploading(false);
    }
  };

  const handleSendFollowup = async (val?: string) => {
    const msg = (val ?? followup).trim();
    if ((!msg && attachments.length === 0) || sending) return;
    setSending(true);
    setErrMsg(null);
    try {
      await api.sendToTask(
        task.id,
        msg,
        task.mode,
        task.mode === "turbo",
        task.model || undefined,
        attachments.map((a) => a.meta.id)
      );
      setFollowup("");
      setAttachments([]);
    } catch (e) {
      setErrMsg(String(e));
    } finally {
      setSending(false);
    }
  };

  return (
    <aside
      className="fixed top-11 right-0 bottom-0 z-40 w-[46vw] min-w-[400px] max-w-[680px] bg-[#0d1018]/98 border-l border-indigo-400/20 shadow-[-16px_0_48px_rgba(0,0,0,0.65)] backdrop-blur-xl flex flex-col"
      aria-label="子 Agent 快捷输出预览"
    >
      {/* Drawer Header */}
      <div className="px-4 py-3 border-b border-white/[0.07] bg-[#101420] flex items-start justify-between gap-3 shrink-0">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5 flex-wrap text-[11px]">
            <span className="px-1.5 py-0.5 rounded bg-indigo-500/20 text-indigo-200 font-semibold">
              {task.projectName}
            </span>
            <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-white/[0.05] text-slate-300 font-mono">
              <GitBranch className="w-3 h-3 text-violet-400" />
              <span className="max-w-[140px] truncate">
                {task.branchName || task.isolationType}
              </span>
            </span>
            {isRunning && (
              <span className="inline-flex items-center gap-1 text-sky-300 font-medium">
                <Loader2 className="w-3 h-3 animate-spin" />
                实时输出中
              </span>
            )}
            {task.status === "done" && (
              <span className="inline-flex items-center gap-1 text-emerald-300">
                <CheckCircle2 className="w-3 h-3" />
                已完成
              </span>
            )}
            {task.status === "waiting_input" && (
              <span className="inline-flex items-center gap-1 text-amber-300">
                <AlertTriangle className="w-3 h-3" />
                待确认
              </span>
            )}
            {task.status === "error" && (
              <span className="inline-flex items-center gap-1 text-rose-300">
                <XCircle className="w-3 h-3" />
                出错
              </span>
            )}
          </div>
          <h3 className="text-[14.5px] font-semibold text-white mt-1 truncate">
            {task.title}
          </h3>
        </div>

        <div className="flex items-center gap-1 shrink-0">
          <button
            onClick={() => api.openInTerminal(task.workdir)}
            title="终端打开"
            className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
          >
            <Terminal className="w-3.5 h-3.5" />
          </button>
          <button
            onClick={() => api.openInIde(task.workdir)}
            title="IDE 打开"
            className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
          >
            <Code2 className="w-3.5 h-3.5" />
          </button>
          <button
            onClick={() => {
              onClose();
              onOpenFullModal(task.id);
            }}
            className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/20 hover:bg-indigo-500/30 border border-indigo-400/30 cursor-pointer"
            title="打开完整验收视图（含 Diff 与合并）"
          >
            <Maximize2 className="w-3 h-3" />
            完整验收
          </button>
          <button
            onClick={onClose}
            className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.1] cursor-pointer"
            title="关闭快捷预览 (Esc)"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      </div>

      {/* Mode Switch + Stats Bar */}
      <div className="px-4 h-9 border-b border-white/[0.06] bg-[#0b0e15] flex items-center justify-between gap-2 shrink-0">
        <div className="inline-flex p-0.5 rounded-lg bg-white/[0.04] border border-white/[0.06]">
          <button
            onClick={() => setView("output")}
            className={`inline-flex items-center gap-1 px-2.5 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
              view === "output"
                ? "bg-indigo-500/25 text-indigo-200"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            <Sparkles className="w-3 h-3" />
            结果输出
          </button>
          <button
            onClick={() => setView("logs")}
            className={`inline-flex items-center gap-1 px-2.5 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer tabular-nums ${
              view === "logs"
                ? "bg-indigo-500/25 text-indigo-200"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            <MessageSquareText className="w-3 h-3" />
            实时日志 ({taskEvents.length})
          </button>
        </div>

        <div className="flex items-center gap-2 text-[11px] font-mono tabular-nums text-slate-400">
          {task.diffFilesCount > 0 && (
            <span>
              {task.diffFilesCount} 文件{" "}
              <span className="text-emerald-400">+{task.diffAdditions}</span>{" "}
              <span className="text-rose-400">-{task.diffDeletions}</span>
            </span>
          )}
          {task.totalTokens > 0 && <span>· {formatTokens(task.totalTokens)} tok</span>}
          {latestOutputText && <CopyButton text={latestOutputText} label="复制输出" />}
          {isRunning && (
            <button
              onClick={() => onStopTask(task.id)}
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded text-[11px] text-rose-300 bg-rose-500/15 hover:bg-rose-500/25 cursor-pointer font-sans"
            >
              <Square className="w-2.5 h-2.5 fill-current" />
              停止
            </button>
          )}
          {(task.status === "stopped" || task.status === "error") && (
            <button
              onClick={() => onResumeTask(task)}
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded text-[11px] text-sky-200 bg-sky-500/20 hover:bg-sky-500/30 cursor-pointer font-sans"
            >
              <Play className="w-2.5 h-2.5 fill-current" />
              续跑
            </button>
          )}
        </div>
      </div>

      {/* Scrollable Content */}
      <div
        ref={scrollRef}
        onScroll={handleScroll}
        className="flex-1 overflow-y-auto px-4 py-4 min-h-0 scroll-stable no-scroll-anchor"
      >
        <ErrorBoundary fallbackTitle="快捷预览内容渲染异常">
          {view === "output" ? (
            latestOutputText ? (
              <div className="rounded-xl bg-[#121623] border border-white/[0.07] p-4">
                <MarkdownBlock
                  content={latestOutputText}
                  isStreaming={isRunning && Boolean(liveStreamText.trim())}
                />
              </div>
            ) : (
              <div className="rounded-xl border border-dashed border-white/[0.08] bg-white/[0.015] p-6 text-center space-y-1.5">
                <p className="text-[13px] text-slate-300">
                  {isRunning ? "子 Agent 正在执行工具或思考中..." : "暂无最终文本输出"}
                </p>
                <p className="text-[11.5px] text-slate-500 truncate">
                  当前状态：{task.latestStepText}
                </p>
              </div>
            )
          ) : (
            <div className="space-y-2">
              {taskEvents.map((ev) => (
                <div
                  key={ev.id}
                  className="rounded-lg bg-[#111522] border border-white/[0.06] px-3 py-2 text-[12px]"
                >
                  <div className="flex items-center justify-between text-[10.5px] font-mono text-slate-500 mb-1">
                    <span className="text-indigo-300/90">
                      {ev.stepType || ev.eventType}
                    </span>
                    <span className="tabular-nums">{formatClock(ev.createdAt)}</span>
                  </div>
                  <div className="text-slate-300 whitespace-pre-wrap break-words text-[12px] leading-relaxed max-h-48 overflow-y-auto">
                    {ev.content}
                  </div>
                </div>
              ))}
              {isRunning && liveStreamText.trim() && (
                <div className="rounded-lg bg-sky-500/[0.06] border border-sky-400/25 px-3 py-2.5">
                  <div className="text-[10.5px] text-sky-300 font-medium mb-1">
                    实时输出流
                  </div>
                  <MarkdownBlock content={liveStreamText} isStreaming />
                </div>
              )}
            </div>
          )}
        </ErrorBoundary>
      </div>

      {/* Quick Follow-up Composer */}
      <div className="p-3 border-t border-white/[0.07] bg-[#101420] shrink-0 space-y-1.5">
        {errMsg && (
          <p className="text-[11.5px] text-rose-300 px-1">{errMsg}</p>
        )}
        <Sender
          value={followup}
          onChange={setFollowup}
          onSubmit={(val) => handleSendFollowup(val)}
          onPasteFile={handlePasteFiles}
          loading={sending}
          placeholder="快捷追问当前子 Agent（支持粘贴截图 / 选图）…"
          autoSize={{ minRows: 1, maxRows: 3 }}
          header={
            <PendingAttachmentBar
              items={attachments}
              onRemove={(id) =>
                setAttachments((prev) => prev.filter((x) => x.meta.id !== id))
              }
              onAddClick={handlePickImages}
              uploading={uploading}
            />
          }
          prefix={
            <button
              type="button"
              onClick={handlePickImages}
              disabled={uploading || sending}
              title="添加图片附件"
              className="p-1.5 rounded-lg text-slate-400 hover:text-indigo-300 hover:bg-white/[0.08] transition-colors cursor-pointer disabled:opacity-40"
            >
              <ImagePlus className="w-4 h-4" />
            </button>
          }
        />
      </div>
    </aside>
  );
};
