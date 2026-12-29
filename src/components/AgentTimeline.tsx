import React, { useMemo, useState } from "react";
import {
  User,
  Bot,
  AlertTriangle,
  XCircle,
  CheckCircle2,
  Terminal,
  FileText,
  FilePen,
  Search,
  Wrench,
  Info,
  ChevronDown,
  ChevronRight,
  Loader2,
  Users,
} from "lucide-react";
import type { Attachment, Task, TaskEvent } from "../types";
import { formatClock, formatDuration } from "../lib/format";
import { useI18n } from "../i18n";
import { useAppStore } from "../store/appStore";
import { isTaskRunning } from "../utils/status";
import { MarkdownBlock } from "./MarkdownBlock";
import { CollapsibleMarkdown } from "./CollapsibleMarkdown";
import { CopyButton } from "./CopyButton";
import { AttachmentGallery } from "./AttachmentStrip";
import { StepActivityText, normalizeStepActivity } from "./StepActivityText";

interface AgentTimelineProps {
  task: Task;
  events: TaskEvent[];
  liveStreamText?: string;
  /** Optional current epoch ms (from parent 5s ticker) used to render silent-wait duration while running. */
  nowTs?: number;
}

export type ToolSeverity = "normal" | "warn" | "error";
export const ToolStatus = {
  Running: "running",
  Completed: "completed",
  Warn: "warn",
  Error: "error",
} as const;
export type ToolStatus = (typeof ToolStatus)[keyof typeof ToolStatus];

type ToolEntry = {
  id: number;
  label: string;
  toolName: string;
  detail: string;
  severity: ToolSeverity;
  status: ToolStatus;
  /** True for single-shot ACTIVE states (e.g., Claude `tool_use` without a matching completion event). */
  isImplicitActive?: boolean;
  agentName?: string;
  createdAt: number;
};

type TimelineItem =
  | {
      kind: "user";
      id: string;
      text: string;
      attachments?: Attachment[];
      createdAt: number;
    }
  | {
      kind: "team_handoff";
      id: string;
      text: string;
      attachments?: Attachment[];
      createdAt: number;
    }
  | {
      kind: "assistant";
      id: string;
      text: string;
      createdAt: number;
      isFinal?: boolean;
    }
  | {
      kind: "tool_group";
      id: string;
      tools: ToolEntry[];
      createdAt: number;
    }
  | {
      kind: "alert";
      id: string;
      level: "error" | "warn";
      text: string;
      createdAt: number;
    }
  | {
      kind: "milestone";
      id: string;
      text: string;
      createdAt: number;
    };

function isBenignShellNonZeroExit(toolName: string, detail: string): boolean {
  if (toolName !== "tool_result") return false;
  const hasFatalOrPermissionSignal =
    /\b(permission denied|operation not permitted|access denied|eacces|eperm|unauthorized|forbidden|segmentation fault|sigsegv|sigabrt|sigkill|sigbus|core dumped|fatal|panic|panicked|out of memory|oom|aborted)\b/i.test(
      detail
    );
  if (hasFatalOrPermissionSignal) return false;
  const startsWithExit1or2 = /^exit code [12](?:\b|$)/i.test(detail);
  const hasNoSuchFile = /no such file or directory/i.test(detail);
  return startsWithExit1or2 || hasNoSuchFile;
}

export function parseToolEvent(
  raw: string,
  nonZeroExitLabel = "命令返回非 0"
): {
  toolName: string;
  label: string;
  detail: string;
  severity: ToolSeverity;
  status: ToolStatus;
  isImplicitActive?: boolean;
  agentName?: string;
} {
  let agentName: string | undefined;
  let normalizedRaw = raw;
  const agentMatch = normalizedRaw.match(/^\[@([^\s\]]+)\]\s*(.*)$/s);
  if (agentMatch) {
    agentName = agentMatch[1];
    normalizedRaw = agentMatch[2];
  }

  const m = normalizedRaw.match(/^\[tool:([^\s\]]+)\s+([^\]]+)\]\s*(.*)$/s);
  const toolName = m?.[1] ?? "tool";
  const state = (m?.[2] ?? "").trim();
  const stateUpper = state.toUpperCase();
  const detail = (m?.[3] ?? normalizedRaw).trim();
  const rawError =
    stateUpper === "ERROR" ||
    stateUpper === "FAILED" ||
    stateUpper === "FAIL" ||
    stateUpper === "TIMED_OUT" ||
    stateUpper === "TIMEOUT" ||
    stateUpper === "KILLED";
  const rawCancelled =
    stateUpper === "CANCELLED" ||
    stateUpper === "CANCELED" ||
    stateUpper === "ABORTED";

  if (rawError && isBenignShellNonZeroExit(toolName, detail)) {
    return {
      toolName,
      label: nonZeroExitLabel,
      detail,
      severity: "warn",
      status: ToolStatus.Warn,
      ...(agentName ? { agentName } : {}),
    };
  }

  const severity: ToolSeverity = rawError
    ? "error"
    : rawCancelled
    ? "warn"
    : "normal";
  const isImplicitActive = stateUpper === "ACTIVE";
  const isRunningState =
    isImplicitActive ||
    stateUpper === "RUNNING" ||
    stateUpper === "PENDING" ||
    stateUpper === "IN_PROGRESS" ||
    stateUpper === "INPROGRESS";
  const status: ToolStatus = rawError
    ? ToolStatus.Error
    : rawCancelled
    ? ToolStatus.Warn
    : isRunningState
    ? ToolStatus.Running
    : ToolStatus.Completed;

  const labelMap: Record<string, string> = {
    read_file: "读取文件",
    view_file: "读取文件",
    Read: "读取文件",
    write_file: "写入文件",
    write_to_file: "写入文件",
    Write: "写入文件",
    edit_file: "修改代码",
    replace_file_content: "修改代码",
    Edit: "修改代码",
    file_change: "修改代码",
    multi_replace_file_content: "批量修改",
    MultiEdit: "批量修改",
    run_command: "执行命令",
    Bash: "执行命令",
    command_execution: "执行命令",
    grep_search: "搜索代码",
    Grep: "搜索代码",
    find_by_name: "查找文件",
    Glob: "查找文件",
    list_dir: "查看目录",
    LS: "查看目录",
    team_roster: "查看小队花名册",
    team_read: "读取小队留言板",
    team_post: "小队留言板发言",
  };
  let normalizedLabel = labelMap[toolName];
  if (!normalizedLabel) {
    if (toolName.includes("team_post") || detail.includes("team_post")) {
      normalizedLabel = "小队留言板发言";
    } else if (toolName.includes("team_read") || detail.includes("team_read")) {
      normalizedLabel = "读取小队留言板";
    } else if (toolName.includes("team_roster") || detail.includes("team_roster")) {
      normalizedLabel = "查看小队花名册";
    }
  }
  return {
    toolName,
    label: normalizedLabel || toolName,
    detail,
    severity,
    status,
    ...(isImplicitActive ? { isImplicitActive: true } : {}),
    ...(agentName ? { agentName } : {}),
  };
}

function toolIcon(toolName: string, severity: ToolSeverity) {
  if (severity === "error") {
    return <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />;
  }
  if (severity === "warn") {
    return <AlertTriangle className="w-3.5 h-3.5 text-amber-400/75 shrink-0" />;
  }
  switch (toolName) {
    case "run_command":
    case "Bash":
    case "command_execution":
      return <Terminal className="w-3.5 h-3.5 text-amber-300 shrink-0" />;
    case "read_file":
    case "view_file":
    case "Read":
    case "list_dir":
    case "LS":
      return <FileText className="w-3.5 h-3.5 text-sky-300 shrink-0" />;
    case "write_file":
    case "write_to_file":
    case "Write":
    case "edit_file":
    case "replace_file_content":
    case "Edit":
    case "file_change":
    case "multi_replace_file_content":
    case "MultiEdit":
      return <FilePen className="w-3.5 h-3.5 text-emerald-300 shrink-0" />;
    case "grep_search":
    case "Grep":
    case "find_by_name":
    case "Glob":
      return <Search className="w-3.5 h-3.5 text-violet-300 shrink-0" />;
    default:
      return <Wrench className="w-3.5 h-3.5 text-slate-400 shrink-0" />;
  }
}

const ACTIVE_VISIBLE_TAIL_COUNT = 4;
const QUIET_WAIT_THRESHOLD_MS = 15_000;
const BACKGROUND_TOOL_AGE_DELTA_MS = 30_000;

export interface StandaloneRunningStatus {
  mode: "background_tool" | "thinking" | "step" | "continuation";
  label?: string;
  detail?: string;
  toolName?: string;
  startedAt?: number;
}

function compactSingleLine(raw: string, maxLen = 140): string {
  const collapsed = raw.replace(/\s+/g, " ").trim();
  if (collapsed.length <= maxLen) return collapsed;
  return `${collapsed.slice(0, maxLen).trimEnd()}…`;
}

function isDuplicateOfAssistantText(
  candidate: string,
  assistantText: string
): boolean {
  const normCand = candidate.replace(/…+$/, "").replace(/\s+/g, " ").trim();
  const normAssist = assistantText.replace(/\s+/g, " ").trim();
  if (!normCand || !normAssist) return false;
  if (normAssist === normCand) return true;
  return normCand.length >= 12 && normAssist.startsWith(normCand);
}

function findActiveBackgroundTool(items: TimelineItem[]): ToolEntry | null {
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i];
    if (
      item.kind === "user" ||
      item.kind === "team_handoff" ||
      (item.kind === "assistant" && item.isFinal)
    ) {
      break;
    }
    if (item.kind === "tool_group") {
      for (let j = item.tools.length - 1; j >= 0; j--) {
        const tool = item.tools[j];
        if (tool.status === ToolStatus.Running && !tool.isImplicitActive) {
          return tool;
        }
      }
    }
  }
  return null;
}

/**
 * Derive a clear, non-redundant live running indicator for the bottom of the
 * timeline when the last rendered item is not an active tool group.
 *
 * Priority:
 * 1. Explicit thinking preview (monochrome brain icon).
 * 2. Unfinished explicit background tool call from the current turn (e.g., an
 *    in-progress shell command that emitted an intermediate prose update before parking).
 * 3. Suppress echoing `latestStepText` verbatim when it duplicates the assistant
 *    bubble directly above it; show a clean waiting-for-continuation hint instead.
 * 4. Any other distinct step preview.
 */
export function resolveStandaloneRunningStatus(
  items: TimelineItem[],
  latestStepText?: string | null,
  latestStepKind?: string
): StandaloneRunningStatus {
  const normalized = normalizeStepActivity(latestStepText, latestStepKind);
  if (normalized.isThinking && normalized.text) {
    return { mode: "thinking", detail: normalized.text };
  }

  const activeTool = findActiveBackgroundTool(items);
  if (activeTool) {
    return {
      mode: "background_tool",
      label: activeTool.label,
      detail: compactSingleLine(activeTool.detail || activeTool.toolName),
      toolName: activeTool.toolName,
      startedAt: activeTool.createdAt,
    };
  }

  const lastItem = items.length > 0 ? items[items.length - 1] : null;
  if (
    lastItem &&
    lastItem.kind === "assistant" &&
    normalized.text &&
    isDuplicateOfAssistantText(normalized.text, lastItem.text)
  ) {
    return { mode: "continuation" };
  }

  if (normalized.text) {
    return { mode: "step", detail: normalized.text };
  }

  return { mode: "continuation" };
}

const ToolGroupCard: React.FC<{
  tools: ToolEntry[];
  isActiveGroup: boolean;
  liveStepText?: string;
  liveStepKind?: string;
  showLiveFooter?: boolean;
  quietElapsedText?: string | null;
}> = React.memo(
  ({
    tools,
    isActiveGroup,
    liveStepText,
    liveStepKind,
    showLiveFooter = false,
    quietElapsedText = null,
  }) => {
    const collapsible = tools.length > ACTIVE_VISIBLE_TAIL_COUNT;
    // Historical groups (>4 tools) stay collapsed to 1 line by default;
    // active running groups expose the latest 4 steps live while folding earlier steps behind a 1-click toggle.
    const [userExpanded, setUserExpanded] = useState<boolean | null>(null);
    const hasError = tools.some((t) => t.severity === "error");

    const showAll = !collapsible || userExpanded === true;
    const showActiveTail =
      collapsible && isActiveGroup && userExpanded !== true;
    const visibleTools = showAll
      ? tools
      : showActiveTail
      ? tools.slice(-ACTIVE_VISIBLE_TAIL_COUNT)
      : [];
    const hiddenEarlierCount = tools.length - visibleTools.length;

    const isToolRowSpinning = (t: ToolEntry, idxInVisible: number): boolean => {
      if (!isActiveGroup || t.status !== ToolStatus.Running) return false;
      if (t.isImplicitActive) {
        return (
          idxInVisible === visibleTools.length - 1 &&
          liveStepKind !== "thinking"
        );
      }
      return true;
    };

    const hasSpinningTool = visibleTools.some((t, idx) =>
      isToolRowSpinning(t, idx)
    );
    const shouldRenderFooter =
      isActiveGroup &&
      showLiveFooter &&
      (liveStepKind === "thinking" || !hasSpinningTool);

    const handleToggle = () => {
      setUserExpanded((prev) => {
        if (prev === null) {
          return true;
        }
        return !prev;
      });
    };

    return (
      <div className="cv-auto pl-9">
        <div className="rounded-2xl bg-card border border-line-subtle px-3.5 py-2.5">
          {collapsible && (
            <button
              type="button"
              onClick={handleToggle}
              data-testid="tool-group-toggle"
              className="w-full flex items-center justify-between gap-2 text-left text-[12px] text-slate-300 hover:text-slate-100 cursor-pointer"
            >
              <div className="flex items-center gap-2 min-w-0">
                {showAll ? (
                  <ChevronDown className="w-3.5 h-3.5 text-slate-400 shrink-0" />
                ) : (
                  <ChevronRight className="w-3.5 h-3.5 text-slate-400 shrink-0" />
                )}
                {hasError ? (
                  <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
                ) : isActiveGroup ? (
                  hasSpinningTool || shouldRenderFooter ? (
                    <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0 mx-0.5" />
                  ) : (
                    <Loader2 className="w-3.5 h-3.5 text-sky-400 animate-spin shrink-0" />
                  )
                ) : (
                  <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                )}
                <span className="font-medium">
                  {showActiveTail
                    ? `执行中 · 已折叠前 ${hiddenEarlierCount} 步（共 ${tools.length} 步）`
                    : `执行了 ${tools.length} 步工具调用`}
                </span>
                {!showActiveTail && (
                  <span className="text-[11px] text-slate-500 truncate">
                    {tools[0]?.label} … {tools[tools.length - 1]?.label}
                  </span>
                )}
              </div>
              <span className="text-[10.5px] text-slate-500 shrink-0">
                {showAll ? "收起" : "展开全部"}
              </span>
            </button>
          )}

          {visibleTools.length > 0 && (
            <div
              className={`space-y-1.5 ${
                collapsible ? "mt-2.5 pt-2 border-t border-line-subtle" : ""
              }`}
            >
              {visibleTools.map((t, idx) => {
                const spinning = isToolRowSpinning(t, idx);
                return (
                  <div
                    key={t.id}
                    data-testid="tool-row"
                    data-tool-status={spinning ? "running" : t.status}
                    className="flex items-start gap-2 text-[12px] leading-relaxed"
                  >
                    <div className="mt-0.5">
                      {spinning ? (
                        <Loader2
                          className="w-3.5 h-3.5 text-sky-400 animate-spin shrink-0"
                          data-testid="tool-row-spinner"
                        />
                      ) : (
                        toolIcon(t.toolName, t.severity)
                      )}
                    </div>
                    <div className="min-w-0 flex-1">
                      {t.agentName && (
                        <span className="inline-flex items-center px-1.5 py-0.2 mr-1.5 rounded bg-violet-500/18 border border-violet-400/30 font-mono text-[10.5px] font-medium text-violet-200 align-middle">
                          @{t.agentName}
                        </span>
                      )}
                      <span
                        className={`font-medium mr-2 ${
                          t.severity === "warn"
                            ? "text-amber-200/80"
                            : t.severity === "error"
                            ? "text-rose-200"
                            : "text-slate-200"
                        }`}
                      >
                        {t.label}
                      </span>
                      <span
                        className="font-mono text-[11px] text-slate-400 break-all"
                        title={t.detail || t.toolName}
                      >
                        {(t.detail || t.toolName).slice(0, 180)}
                      </span>
                    </div>
                    {spinning && quietElapsedText && (
                      <span
                        data-testid="running-quiet-elapsed"
                        className="text-[11px] font-mono tabular-nums text-slate-500 shrink-0 mt-0.5"
                      >
                        {quietElapsedText}
                      </span>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          {shouldRenderFooter && (
            <div
              data-testid="tool-group-live-footer"
              className="mt-2.5 pt-2 border-t border-line-subtle flex items-center gap-2 text-[12px] text-slate-300 min-w-0"
            >
              <Loader2 className="w-3.5 h-3.5 text-sky-400 animate-spin shrink-0" />
              <StepActivityText
                text={liveStepText}
                kind={liveStepKind}
                fallback="子 Agent 执行中"
                className="text-slate-300/90 min-w-0 flex-1"
              />
              {quietElapsedText && (
                <span
                  data-testid="running-quiet-elapsed"
                  className="ml-auto text-[11px] font-mono tabular-nums text-slate-500 shrink-0"
                >
                  {quietElapsedText}
                </span>
              )}
            </div>
          )}
        </div>
      </div>
    );
  }
);

interface TimelineItemRowProps {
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

const TimelineItemRow: React.FC<TimelineItemRowProps> = React.memo(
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
const AgentLiveStreamBubble: React.FC<{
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

export const AgentTimeline: React.FC<AgentTimelineProps> = React.memo(
  ({ task, events, liveStreamText, nowTs }) => {
    const { t } = useI18n();
    const nonZeroExitLabel = t("artifactDrawer.timeline.commandNonZeroExit");
    const isRunning = isTaskRunning(task);
    const storeHasLiveStream = useAppStore((s) =>
      liveStreamText !== undefined
        ? false
        : Boolean((s.taskStreams[task.id] ?? "").trim())
    );
    const hasLiveStream =
      liveStreamText !== undefined
        ? Boolean(liveStreamText.trim())
        : storeHasLiveStream;

    const items = useMemo<TimelineItem[]>(() => {
      const result: TimelineItem[] = [];
      let hasDispatchEvent = false;

      for (const ev of events) {
        if (ev.eventType === "team_handoff") {
          result.push({
            kind: "team_handoff",
            id: `th-${ev.id}`,
            text: ev.content.trim(),
            attachments: ev.attachments,
            createdAt: ev.createdAt,
          });
          continue;
        }

        if (ev.eventType === "engine_handoff") {
          result.push({
            kind: "milestone",
            id: `eh-${ev.id}`,
            text: ev.content.trim(),
            createdAt: ev.createdAt,
          });
          continue;
        }

        if (ev.eventType === "dispatch" || ev.eventType === "followup") {
          if (ev.eventType === "dispatch") {
            hasDispatchEvent = true;
          }
          const cleaned = ev.content
            .replace(/^派发任务到 [^\n]+\n指令：/, "")
            .replace(/^追问\/批复：/, "")
            .replace(/^续跑：/, "")
            .trim();
          result.push({
            kind: "user",
            id: `u-${ev.id}`,
            text: cleaned || ev.content,
            attachments: ev.attachments,
            createdAt: ev.createdAt,
          });
          continue;
        }

        const subagentReportMatch = ev.content
          .trim()
          .match(/^\[subagent_report:([^\s\]]+)\]/);
        if (ev.stepType === "subagent_report" || subagentReportMatch) {
          const agentName = subagentReportMatch?.[1] ?? "subagent";
          result.push({
            kind: "milestone",
            id: `sr-${ev.id}`,
            text: t("artifactDrawer.timeline.subagentReported", {
              agent: agentName,
            }),
            createdAt: ev.createdAt,
          });
          continue;
        }

        if (ev.stepType === "tool") {
          const parsed = parseToolEvent(ev.content, nonZeroExitLabel);
          // Defensively ignore internal checklist bookkeeping (`update_steps`) even for
          // historical events persisted before backend filtering was added.
          if (parsed.toolName.toLowerCase() === "update_steps") {
            continue;
          }
          const last = result[result.length - 1];
          if (last && last.kind === "tool_group") {
            let mergedIdx = -1;
            for (let i = last.tools.length - 1; i >= 0; i--) {
              const existing = last.tools[i];
              if (
                existing.toolName === parsed.toolName &&
                existing.detail === parsed.detail &&
                existing.agentName === parsed.agentName
              ) {
                if (existing.status === ToolStatus.Running) {
                  mergedIdx = i;
                  break;
                }
                if (
                  i === last.tools.length - 1 &&
                  existing.status === parsed.status &&
                  existing.severity === parsed.severity
                ) {
                  mergedIdx = i;
                  break;
                }
              }
            }
            if (mergedIdx >= 0) {
              const existing = last.tools[mergedIdx];
              last.tools[mergedIdx] = {
                ...existing,
                label: parsed.label,
                severity: parsed.severity,
                status: parsed.status,
                isImplicitActive: parsed.isImplicitActive,
                createdAt: ev.createdAt,
              };
              continue;
            }
            last.tools.push({ id: ev.id, ...parsed, createdAt: ev.createdAt });
          } else {
            result.push({
              kind: "tool_group",
              id: `tg-${ev.id}`,
              tools: [{ id: ev.id, ...parsed, createdAt: ev.createdAt }],
              createdAt: ev.createdAt,
            });
          }
          continue;
        }

        if (ev.eventType === "error") {
          result.push({
            kind: "alert",
            id: `err-${ev.id}`,
            level: "error",
            text: ev.content,
            createdAt: ev.createdAt,
          });
          continue;
        }

        if (
          ev.eventType === "waiting_input" ||
          ev.eventType === "stall_warning" ||
          ev.stepType === "stall_warning"
        ) {
          if (ev.content.trim()) {
            const prefix =
              ev.eventType === "stall_warning" || ev.stepType === "stall_warning"
                ? "stall"
                : "wait";
            result.push({
              kind: "alert",
              id: `${prefix}-${ev.id}`,
              level: "warn",
              text: ev.content,
              createdAt: ev.createdAt,
            });
          }
          continue;
        }

        if (
          ev.stepType === "milestone" ||
          ev.eventType === "init" ||
          ev.eventType === "stopped" ||
          ev.eventType === "merge" ||
          ev.eventType === "cleanup" ||
          ev.eventType === "mode_upgrade" ||
          ev.eventType === "provider_switch"
        ) {
          if (ev.content.trim()) {
            result.push({
              kind: "milestone",
              id: `ms-${ev.id}`,
              text: ev.content.trim(),
              createdAt: ev.createdAt,
            });
          }
          continue;
        }

        if (ev.stepType === "agent_response" || ev.eventType === "done") {
          const isFinal = ev.eventType === "done";
          const last = result[result.length - 1];
          if (last && last.kind === "assistant" && !last.isFinal) {
            if (isFinal) {
              if (ev.content.trim().length >= last.text.trim().length * 0.7) {
                last.text = ev.content;
              }
              last.isFinal = true;
              last.createdAt = ev.createdAt;
            } else {
              last.text += ev.content;
              last.createdAt = ev.createdAt;
            }
          } else if (ev.content.trim()) {
            result.push({
              kind: "assistant",
              id: `a-${ev.id}`,
              text: ev.content,
              createdAt: ev.createdAt,
              isFinal,
            });
          }
        }
      }

      if (!hasDispatchEvent && task.prompt.trim()) {
        result.unshift({
          kind: "user",
          id: "initial-prompt",
          text: task.prompt,
          createdAt: task.createdAt,
        });
      }

      return result;
    }, [events, task.prompt, task.createdAt, nonZeroExitLabel, t]);

    const lastAssistantIdx = useMemo(() => {
      for (let i = items.length - 1; i >= 0; i--) {
        if (items[i].kind === "assistant") return i;
      }
      return -1;
    }, [items]);

    const lastItemIsToolGroup =
      items.length > 0 && items[items.length - 1].kind === "tool_group";

    const standaloneRunningStatus = useMemo(
      () =>
        resolveStandaloneRunningStatus(
          items,
          task.latestStepText,
          task.latestStepKind
        ),
      [items, task.latestStepText, task.latestStepKind]
    );

    const hasCurrentTurnStallWarning = useMemo(() => {
      for (let i = items.length - 1; i >= 0; i--) {
        const item = items[i];
        if (
          item.kind === "user" ||
          item.kind === "team_handoff" ||
          (item.kind === "assistant" && item.isFinal)
        ) {
          break;
        }
        if (item.kind === "alert" && item.id.startsWith("stall-")) {
          return true;
        }
      }
      return false;
    }, [items]);

    const lastActivityTs = useMemo(() => {
      const lastNonStallEvTs = (() => {
        for (let i = events.length - 1; i >= 0; i--) {
          const ev = events[i];
          if (
            ev.eventType !== "stall_warning" &&
            ev.stepType !== "stall_warning"
          ) {
            return ev.createdAt;
          }
        }
        return 0;
      })();
      return Math.max(task.lastActivityAt || 0, lastNonStallEvTs);
    }, [task.lastActivityAt, events]);

    const quietElapsedText = useMemo(() => {
      if (!isRunning || nowTs === undefined || lastActivityTs <= 0) return null;
      const diffMs = nowTs - lastActivityTs;
      if (diffMs < QUIET_WAIT_THRESHOLD_MS) return null;
      if (
        standaloneRunningStatus.mode === "background_tool" &&
        standaloneRunningStatus.startedAt &&
        standaloneRunningStatus.startedAt > 0 &&
        lastActivityTs - standaloneRunningStatus.startedAt >=
          BACKGROUND_TOOL_AGE_DELTA_MS
      ) {
        return t("artifactDrawer.timeline.backgroundToolElapsed", {
          toolDuration: formatDuration(
            standaloneRunningStatus.startedAt,
            nowTs
          ),
          quietDuration: formatDuration(lastActivityTs, nowTs),
        });
      }
      return t("artifactDrawer.timeline.quietElapsed", {
        duration: formatDuration(lastActivityTs, nowTs),
      });
    }, [isRunning, nowTs, lastActivityTs, standaloneRunningStatus, t]);

    return (
      <div className="w-full max-w-[1360px] mx-auto space-y-5 pb-6">
        {items.map((item, idx) => (
          <TimelineItemRow
            key={item.id}
            item={item}
            workdir={task.workdir}
            isLast={idx === items.length - 1}
            isLatestAssistant={idx === lastAssistantIdx}
            isRunning={isRunning}
            hasLiveStream={hasLiveStream}
            liveStepText={task.latestStepText}
            liveStepKind={task.latestStepKind}
            quietElapsedText={quietElapsedText}
          />
        ))}

        {/* Isolated live streaming Markdown output while worker is actively generating */}
        <AgentLiveStreamBubble
          taskId={task.id}
          workdir={task.workdir}
          isRunning={isRunning}
          overrideStreamText={liveStreamText}
        />

        {/* Live running indicator at bottom (only when not already embedded in an active ToolGroupCard) */}
        {isRunning && !hasLiveStream && !lastItemIsToolGroup && (
          <div className="pl-9" data-testid="standalone-running-indicator">
            <div
              className={`rounded-2xl px-4 py-3 flex items-center gap-2.5 text-[12.5px] min-w-0 border ${
                hasCurrentTurnStallWarning
                  ? "bg-amber-500/[0.08] border-amber-400/35"
                  : "bg-sky-500/[0.06] border-sky-400/20"
              }`}
            >
              <Loader2
                className={`w-4 h-4 animate-spin shrink-0 ${
                  hasCurrentTurnStallWarning ? "text-amber-400" : "text-sky-400"
                }`}
              />
              {standaloneRunningStatus.mode === "background_tool" ? (
                <>
                  <span
                    className={`font-medium shrink-0 ${
                      hasCurrentTurnStallWarning
                        ? "text-amber-200"
                        : "text-sky-200"
                    }`}
                  >
                    {t("artifactDrawer.timeline.waitingBackgroundTool")}
                  </span>
                  <span className="text-slate-300/90 font-medium shrink-0">
                    {standaloneRunningStatus.label}
                  </span>
                  {standaloneRunningStatus.detail && (
                    <span
                      className="font-mono text-[11.5px] text-slate-400 truncate min-w-0 flex-1"
                      title={standaloneRunningStatus.detail}
                    >
                      {standaloneRunningStatus.detail}
                    </span>
                  )}
                </>
              ) : standaloneRunningStatus.mode === "continuation" ? (
                <>
                  <span className="font-medium text-sky-200 shrink-0">
                    {t("artifactDrawer.timeline.workerRunning")}
                  </span>
                  <span className="text-slate-400 truncate min-w-0 flex-1">
                    {t("artifactDrawer.timeline.waitingContinuation")}
                  </span>
                </>
              ) : (
                <>
                  <span className="font-medium text-sky-200 shrink-0">
                    {t("artifactDrawer.timeline.workerRunning")}
                  </span>
                  <StepActivityText
                    text={standaloneRunningStatus.detail}
                    kind={
                      standaloneRunningStatus.mode === "thinking"
                        ? "thinking"
                        : "step"
                    }
                    className="text-slate-400 min-w-0 flex-1"
                  />
                </>
              )}
              {quietElapsedText && (
                <span
                  data-testid="running-quiet-elapsed"
                  className="ml-auto text-[11px] font-mono tabular-nums text-slate-500 shrink-0"
                >
                  {quietElapsedText}
                </span>
              )}
            </div>
          </div>
        )}
      </div>
    );
  }
);
