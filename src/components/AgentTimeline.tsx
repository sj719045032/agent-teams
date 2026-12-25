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
import { formatClock } from "../lib/format";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
import { AttachmentGallery } from "./AttachmentStrip";

interface AgentTimelineProps {
  task: Task;
  events: TaskEvent[];
  liveStreamText?: string;
}

type ToolEntry = {
  id: number;
  label: string;
  toolName: string;
  detail: string;
  isError: boolean;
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

function parseToolEvent(raw: string): {
  toolName: string;
  label: string;
  detail: string;
  isError: boolean;
} {
  const m = raw.match(/^\[tool:([^\s\]]+)\s+([^\]]+)\]\s*(.*)$/s);
  const toolName = m?.[1] ?? "tool";
  const state = m?.[2] ?? "";
  const detail = (m?.[3] ?? raw).trim();
  const isError = state.toUpperCase() === "ERROR";

  const labelMap: Record<string, string> = {
    read_file: "读取文件",
    view_file: "读取文件",
    write_file: "写入文件",
    write_to_file: "写入文件",
    edit_file: "修改代码",
    replace_file_content: "修改代码",
    multi_replace_file_content: "批量修改",
    run_command: "执行命令",
    grep_search: "搜索代码",
    find_by_name: "查找文件",
    list_dir: "查看目录",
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
    isError,
  };
}

function toolIcon(toolName: string, isError: boolean) {
  if (isError) return <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />;
  switch (toolName) {
    case "run_command":
      return <Terminal className="w-3.5 h-3.5 text-amber-300 shrink-0" />;
    case "read_file":
    case "view_file":
    case "list_dir":
      return <FileText className="w-3.5 h-3.5 text-sky-300 shrink-0" />;
    case "write_file":
    case "write_to_file":
    case "edit_file":
    case "replace_file_content":
    case "multi_replace_file_content":
      return <FilePen className="w-3.5 h-3.5 text-emerald-300 shrink-0" />;
    case "grep_search":
    case "find_by_name":
      return <Search className="w-3.5 h-3.5 text-violet-300 shrink-0" />;
    default:
      return <Wrench className="w-3.5 h-3.5 text-slate-400 shrink-0" />;
  }
}

const ToolGroupCard: React.FC<{
  tools: ToolEntry[];
  isActiveGroup: boolean;
}> = React.memo(({ tools, isActiveGroup }) => {
  const collapsible = tools.length > 4;
  const [expanded, setExpanded] = useState(!collapsible);
  const hasError = tools.some((t) => t.isError);

  return (
    <div className="cv-auto pl-9">
      <div className="rounded-2xl bg-[#101420] border border-white/[0.06] px-3.5 py-2.5">
        {collapsible && (
          <button
            type="button"
            onClick={() => setExpanded((v) => !v)}
            className="w-full flex items-center justify-between gap-2 text-left text-[12px] text-slate-300 hover:text-white cursor-pointer"
          >
            <div className="flex items-center gap-2 min-w-0">
              {expanded ? (
                <ChevronDown className="w-3.5 h-3.5 text-slate-400 shrink-0" />
              ) : (
                <ChevronRight className="w-3.5 h-3.5 text-slate-400 shrink-0" />
              )}
              {hasError ? (
                <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
              ) : isActiveGroup ? (
                <Loader2 className="w-3.5 h-3.5 text-sky-400 animate-spin shrink-0" />
              ) : (
                <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
              )}
              <span className="font-medium">
                执行了 {tools.length} 步工具调用
              </span>
              <span className="text-[11px] text-slate-500 truncate">
                {tools[0]?.label} … {tools[tools.length - 1]?.label}
              </span>
            </div>
          </button>
        )}

        {expanded && (
          <div className={`space-y-1.5 ${collapsible ? "mt-2.5 pt-2 border-t border-white/[0.05]" : ""}`}>
            {tools.map((t, idx) => {
              const isActive =
                isActiveGroup && idx === tools.length - 1 && !t.isError;
              return (
                <div
                  key={t.id}
                  className="flex items-start gap-2 text-[12px] leading-relaxed"
                >
                  <div className="mt-0.5">
                    {isActive ? (
                      <Loader2 className="w-3.5 h-3.5 text-sky-400 animate-spin shrink-0" />
                    ) : (
                      toolIcon(t.toolName, t.isError)
                    )}
                  </div>
                  <div className="min-w-0 flex-1">
                    <span className="text-slate-200 font-medium mr-2">
                      {t.label}
                    </span>
                    <span
                      className="font-mono text-[11px] text-slate-400 break-all"
                      title={t.detail || t.toolName}
                    >
                      {(t.detail || t.toolName).slice(0, 180)}
                    </span>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
});

export const AgentTimeline: React.FC<AgentTimelineProps> = React.memo(
  ({ task, events, liveStreamText = "" }) => {
    const isRunning = task.status === "running" || task.status === "queued";

    const items = useMemo<TimelineItem[]>(() => {
      const result: TimelineItem[] = [];

      for (const ev of events) {
        if (ev.eventType === "dispatch" || ev.eventType === "followup") {
          const cleaned = ev.content
            .replace(/^派发任务到 [^\n]+\n指令：/, "")
            .replace(/^追问\/批复：/, "")
            .replace(/<TEAM_COLLABORATION_CONTEXT>[\s\S]*?<\/TEAM_COLLABORATION_CONTEXT>\s*/g, "")
            .trim();
          const teamUpdateMatch = cleaned.match(
            /^<TEAM_BOARD_UPDATE>\s*([\s\S]*?)\s*<\/TEAM_BOARD_UPDATE>$/
          );
          if (teamUpdateMatch) {
            const inner = teamUpdateMatch[1]
              .replace(/^队友在团队留言板中 @了你[^\n]*\n+/, "")
              .replace(/\n+请结合你的职责处理上述请求[\s\S]*$/, "")
              .trim();
            result.push({
              kind: "team_handoff",
              id: `th-${ev.id}`,
              text: inner || teamUpdateMatch[1].trim(),
              createdAt: ev.createdAt,
            });
            continue;
          }
          result.push({
            kind: "user",
            id: `u-${ev.id}`,
            text: cleaned || ev.content,
            attachments: ev.attachments,
            createdAt: ev.createdAt,
          });
          continue;
        }

        if (ev.stepType === "tool") {
          const parsed = parseToolEvent(ev.content);
          const last = result[result.length - 1];
          if (last && last.kind === "tool_group") {
            const prev = last.tools[last.tools.length - 1];
            if (
              prev &&
              prev.toolName === parsed.toolName &&
              prev.detail === parsed.detail &&
              !parsed.isError
            ) {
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

        if (ev.eventType === "waiting_input") {
          if (ev.content.trim()) {
            result.push({
              kind: "alert",
              id: `wait-${ev.id}`,
              level: "warn",
              text: ev.content,
              createdAt: ev.createdAt,
            });
          }
          continue;
        }

        if (
          ev.eventType === "init" ||
          ev.eventType === "stopped" ||
          ev.eventType === "merge" ||
          ev.eventType === "cleanup"
        ) {
          result.push({
            kind: "milestone",
            id: `ms-${ev.id}`,
            text: ev.content,
            createdAt: ev.createdAt,
          });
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

      if (result.length === 0 && task.prompt) {
        result.push({
          kind: "user",
          id: "initial-prompt",
          text: task.prompt,
          createdAt: task.createdAt,
        });
      }

      return result;
    }, [events, task.prompt, task.createdAt]);

    const lastAssistantIdx = useMemo(() => {
      for (let i = items.length - 1; i >= 0; i--) {
        if (items[i].kind === "assistant") return i;
      }
      return -1;
    }, [items]);

    return (
      <div className="max-w-4xl mx-auto space-y-5 pb-6">
        {items.map((item, idx) => {
          const isLast = idx === items.length - 1;
          const isLatestAssistant = idx === lastAssistantIdx;

          if (item.kind === "team_handoff") {
            return (
              <div key={item.id} className="cv-auto flex items-start gap-2.5">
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
                    <MarkdownBlock content={item.text} />
                  </div>
                </div>
              </div>
            );
          }

          if (item.kind === "user") {
            return (
              <div
                key={item.id}
                className="cv-auto flex items-start justify-end gap-2.5"
              >
                <div className="flex flex-col items-end max-w-[84%] min-w-0">
                  <span className="text-[11px] text-slate-500 font-mono mb-1">
                    任务指令 · {formatClock(item.createdAt)}
                  </span>
                  <div className="rounded-2xl rounded-tr-sm px-4 py-2.5 text-[13.5px] leading-[1.65] text-slate-100 bg-indigo-500/15 border border-indigo-400/25 break-words">
                    <div className="whitespace-pre-wrap break-words">
                      {item.text}
                    </div>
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
            return (
              <ToolGroupCard
                key={item.id}
                tools={item.tools}
                isActiveGroup={isRunning && isLast}
              />
            );
          }

          if (item.kind === "assistant") {
            return (
              <div
                key={item.id}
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
                  <div className="rounded-2xl px-4 py-3 bg-[#121623] border border-white/[0.07]">
                    <MarkdownBlock content={item.text.trim()} />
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
              <div key={item.id} className="cv-auto pl-9">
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
                    <MarkdownBlock content={item.text} />
                  </div>
                  <CopyButton text={item.text} iconOnly className="shrink-0" />
                </div>
              </div>
            );
          }

          return (
            <div
              key={item.id}
              className="cv-auto flex items-center gap-3 py-1 text-[11px] text-slate-500"
            >
              <div className="flex-1 h-px bg-white/[0.05]" />
              <span className="inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full bg-white/[0.03] border border-white/[0.06] font-mono">
                <Info className="w-3 h-3 text-slate-500" />
                {item.text}
                <span className="text-slate-600">
                  · {formatClock(item.createdAt)}
                </span>
              </span>
              <div className="flex-1 h-px bg-white/[0.05]" />
            </div>
          );
        })}

        {/* Live streaming Markdown output while worker is actively generating */}
        {isRunning && liveStreamText.trim() && (
          <div className="flex items-start gap-2.5">
            <div className="w-7 h-7 rounded-full bg-sky-500/20 border border-sky-400/35 flex items-center justify-center shrink-0 mt-0.5">
              <Bot className="w-3.5 h-3.5 text-sky-300" />
            </div>
            <div className="flex-1 min-w-0">
              <div className="mb-1 text-[11.5px] font-medium text-sky-300">
                子 Agent 实时输出中…
              </div>
              <div className="rounded-2xl px-4 py-3 bg-[#121726] border border-sky-400/28">
                <MarkdownBlock content={liveStreamText} isStreaming />
              </div>
            </div>
          </div>
        )}

        {/* Live running indicator at bottom */}
        {isRunning && !liveStreamText.trim() && (
          <div className="pl-9">
            <div className="rounded-2xl bg-sky-500/[0.06] border border-sky-400/20 px-4 py-3 flex items-center gap-2.5 text-[12.5px]">
              <Loader2 className="w-4 h-4 text-sky-400 animate-spin shrink-0" />
              <span className="font-medium text-sky-200 shrink-0">
                子 Agent 执行中
              </span>
              <span className="text-slate-400 truncate">
                {task.latestStepText}
              </span>
            </div>
          </div>
        )}
      </div>
    );
  }
);
