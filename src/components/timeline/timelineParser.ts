import type { Attachment, Task, TaskEvent } from "../../types";
import { normalizeStepActivity } from "../StepActivityText";

export type ToolSeverity = "normal" | "warn" | "error";
export const ToolStatus = {
  Running: "running",
  Completed: "completed",
  Warn: "warn",
  Error: "error",
} as const;
export type ToolStatus = (typeof ToolStatus)[keyof typeof ToolStatus];

export type ToolEntry = {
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

export type TimelineItem =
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

export const ACTIVE_VISIBLE_TAIL_COUNT = 4;
export const QUIET_WAIT_THRESHOLD_MS = 15_000;
export const BACKGROUND_TOOL_AGE_DELTA_MS = 30_000;

export interface StandaloneRunningStatus {
  mode: "background_tool" | "thinking" | "step" | "continuation";
  label?: string;
  detail?: string;
  toolName?: string;
  startedAt?: number;
}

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

export function buildTimelineItems(
  events: TaskEvent[],
  task: Pick<Task, "prompt" | "createdAt">,
  nonZeroExitLabel: string,
  formatSubagentReported: (agent: string) => string
): TimelineItem[] {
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
        text: formatSubagentReported(agentName),
        createdAt: ev.createdAt,
      });
      continue;
    }

    if (ev.stepType === "tool") {
      const parsed = parseToolEvent(ev.content, nonZeroExitLabel);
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
}
