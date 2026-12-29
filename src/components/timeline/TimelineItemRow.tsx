import React from "react";
import {
  AlertTriangle,
  Bot,
  CheckCircle2,
  Info,
  User,
  Users,
  XCircle,
} from "lucide-react";
import { formatClock } from "../../lib/format";
import { useAppStore } from "../../store/appStore";
import { MarkdownBlock } from "../MarkdownBlock";
import { CollapsibleMarkdown } from "../CollapsibleMarkdown";
import { CopyButton } from "../CopyButton";
import { AttachmentGallery } from "../AttachmentStrip";
import { ToolGroupCard } from "./ToolGroupCard";
import type { TimelineItem } from "./timelineParser";

export interface TimelineItemRowProps {
  item: TimelineItem;
  workdir: string;
  isLast: boolean;
  isLatestAssistant: boolean;
  isRunning: boolean;
  hasLiveStream: boolean;
  liveStepText?: string;
  liveStepKind?: string;
  quietElapsedText: string | null;
}

export const TimelineItemRow: React.FC<TimelineItemRowProps> = React.memo(
  ({
    item,
    workdir,
    isLast,
    isLatestAssistant,
    isRunning,
    hasLiveStream,
    liveStepText,
    liveStepKind,
    quietElapsedText,
  }) => {
    if (item.kind === "team_handoff") {
      return (
        <div className="cv-auto flex items-start gap-2.5">
          <div className="w-7 h-7 rounded-full bg-violet-500/20 border border-violet-400/35 flex items-center justify-center shrink-0 mt-5">
            <Users className="w-3.5 h-3.5 text-violet-300" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2 mb-1 text-[11px] text-violet-300/90">
              <span className="font-medium">收到团队留言板唤醒</span>
              <span className="text-slate-500 font-mono">
                {formatClock(item.createdAt)}
              </span>
            </div>
            <div className="rounded-2xl rounded-tl-sm px-4 py-3 bg-violet-500/[0.07] border border-violet-400/25 text-[13px] text-slate-200">
              <MarkdownBlock content={item.text} baseDir={workdir} />
              <AttachmentGallery attachments={item.attachments} />
            </div>
          </div>
        </div>
      );
    }

    if (item.kind === "user") {
      return (
        <div className="cv-auto flex items-start justify-end gap-2.5">
          <div className="flex flex-col items-end max-w-[84%] min-w-0">
            <span className="text-[11px] text-slate-500 font-mono mb-1">
              任务指令 · {formatClock(item.createdAt)}
            </span>
            <div className="rounded-2xl rounded-tr-sm px-4 py-2.5 text-[13.5px] leading-[1.65] text-slate-100 bg-indigo-500/15 border border-indigo-400/25 break-words max-w-full">
              <CollapsibleMarkdown
                content={item.text}
                tone="inherit"
                baseDir={workdir}
                preserveLineBreaks
                className="leading-[1.65]"
              />
              <AttachmentGallery attachments={item.attachments} />
            </div>
            <div className="mt-1">
              <CopyButton text={item.text} />
            </div>
          </div>
          <div className="w-7 h-7 rounded-full bg-indigo-500/25 border border-indigo-400/35 flex items-center justify-center shrink-0 mt-5">
            <User className="w-3.5 h-3.5 text-indigo-200" />
          </div>
        </div>
      );
    }

    if (item.kind === "tool_group") {
      const isActiveGroup = isRunning && isLast;
      return (
        <ToolGroupCard
          tools={item.tools}
          isActiveGroup={isActiveGroup}
          liveStepText={isActiveGroup ? liveStepText : undefined}
          liveStepKind={isActiveGroup ? liveStepKind : undefined}
          showLiveFooter={isActiveGroup && !hasLiveStream}
          quietElapsedText={isActiveGroup ? quietElapsedText : null}
        />
      );
    }

    if (item.kind === "assistant") {
      return (
        <div
          data-latest-assistant={isLatestAssistant ? "true" : undefined}
          className="cv-auto scroll-mt-4 flex items-start gap-2.5"
        >
          <div className="w-7 h-7 rounded-full bg-emerald-500/15 border border-emerald-400/25 flex items-center justify-center shrink-0 mt-0.5">
            <Bot className="w-3.5 h-3.5 text-emerald-300" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2 mb-1 text-[11.5px]">
              <span className="font-medium text-emerald-300">
                子 Agent 输出
              </span>
              {item.isFinal && (
                <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10px] bg-emerald-500/15 text-emerald-300">
                  <CheckCircle2 className="w-2.5 h-2.5" />
                  本轮完成
                </span>
              )}
              <span className="text-[10.5px] font-mono text-slate-500">
                {formatClock(item.createdAt)}
              </span>
            </div>
            <div className="rounded-2xl px-4 py-3 bg-card border border-line-subtle">
              <MarkdownBlock content={item.text.trim()} baseDir={workdir} />
            </div>
            <div className="mt-1">
              <CopyButton text={item.text.trim()} label="复制输出" />
            </div>
          </div>
        </div>
      );
    }

    if (item.kind === "alert") {
      const isErr = item.level === "error";
      return (
        <div className="cv-auto pl-9">
          <div
            className={`rounded-xl px-4 py-3 border flex items-start gap-2.5 text-[13px] ${
              isErr
                ? "bg-rose-500/10 border-rose-500/25 text-rose-200"
                : "bg-amber-500/10 border-amber-400/25 text-amber-200"
            }`}
          >
            {isErr ? (
              <XCircle className="w-4 h-4 text-rose-400 shrink-0 mt-0.5" />
            ) : (
              <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0 mt-0.5" />
            )}
            <div className="flex-1 min-w-0">
              <MarkdownBlock
                content={item.text}
                tone="inherit"
                baseDir={workdir}
              />
            </div>
            <CopyButton text={item.text} iconOnly className="shrink-0" />
          </div>
        </div>
      );
    }

    return (
      <div className="cv-auto flex items-center gap-3 py-1 text-[11px] text-slate-500">
        <div className="flex-1 h-px bg-tint" />
        <span className="inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full bg-tint-subtle border border-line-subtle font-mono">
          <Info className="w-3 h-3 text-slate-500" />
          {item.text}
          <span className="text-slate-600">· {formatClock(item.createdAt)}</span>
        </span>
        <div className="flex-1 h-px bg-tint" />
      </div>
    );
  },
  (prev, next) => {
    if (prev.workdir !== next.workdir) return false;
    const a = prev.item;
    const b = next.item;
    if (a.kind !== b.kind || a.id !== b.id || a.createdAt !== b.createdAt) {
      return false;
    }
    if (a.kind === "tool_group" && b.kind === "tool_group") {
      const prevActive = prev.isRunning && prev.isLast;
      const nextActive = next.isRunning && next.isLast;
      if (prevActive !== nextActive) return false;
      if (nextActive) {
        if (
          prev.hasLiveStream !== next.hasLiveStream ||
          prev.liveStepText !== next.liveStepText ||
          prev.liveStepKind !== next.liveStepKind ||
          prev.quietElapsedText !== next.quietElapsedText
        ) {
          return false;
        }
      }
      if (a.tools.length !== b.tools.length) return false;
      for (let i = 0; i < a.tools.length; i++) {
        const ta = a.tools[i];
        const tb = b.tools[i];
        if (
          ta.id !== tb.id ||
          ta.status !== tb.status ||
          ta.severity !== tb.severity ||
          ta.detail !== tb.detail ||
          ta.label !== tb.label ||
          ta.isImplicitActive !== tb.isImplicitActive ||
          ta.agentName !== tb.agentName
        ) {
          return false;
        }
      }
      return true;
    }
    if (a.kind === "assistant" && b.kind === "assistant") {
      return (
        a.text === b.text &&
        a.isFinal === b.isFinal &&
        prev.isLatestAssistant === next.isLatestAssistant
      );
    }
    if (a.kind === "user" && b.kind === "user") {
      return a.text === b.text && a.attachments === b.attachments;
    }
    if (a.kind === "team_handoff" && b.kind === "team_handoff") {
      return a.text === b.text && a.attachments === b.attachments;
    }
    if (a.kind === "alert" && b.kind === "alert") {
      return a.text === b.text && a.level === b.level;
    }
    if (a.kind === "milestone" && b.kind === "milestone") {
      return a.text === b.text;
    }
    return false;
  }
);

/**
 * Isolated leaf subscriber for worker streaming text so token-by-token updates
 * never re-render `TaskArtifactDrawer` or historical `AgentTimeline` items.
 */
export const AgentLiveStreamBubble: React.FC<{
  taskId: string;
  workdir: string;
  isRunning: boolean;
  overrideStreamText?: string;
}> = React.memo(({ taskId, workdir, isRunning, overrideStreamText }) => {
  const storeStreamText = useAppStore((s) =>
    overrideStreamText !== undefined ? "" : s.taskStreams[taskId] ?? ""
  );
  const streamText =
    overrideStreamText !== undefined ? overrideStreamText : storeStreamText;

  if (!isRunning || !streamText.trim()) return null;

  return (
    <div className="flex items-start gap-2.5">
      <div className="w-7 h-7 rounded-full bg-sky-500/20 border border-sky-400/35 flex items-center justify-center shrink-0 mt-0.5">
        <Bot className="w-3.5 h-3.5 text-sky-300" />
      </div>
      <div className="flex-1 min-w-0">
        <div className="mb-1 text-[11.5px] font-medium text-sky-300">
          子 Agent 实时输出中…
        </div>
        <div className="rounded-2xl px-4 py-3 bg-card-header border border-sky-400/28">
          <MarkdownBlock content={streamText} isStreaming baseDir={workdir} />
        </div>
      </div>
    </div>
  );
});
