import type { MasterMessage, Task, TeamDetail } from "../types";
import { isCompactionDividerMessage } from "./composer/longSessionHintHelpers";
import {
  isRegisteredWidgetType,
  parseMessageDirectives,
  type UiCardSpec,
} from "./widgets/widgetDirectives";
import { splitCardLeadAndVerbose } from "./masterChatUtils";

export type SystemReportTone = "error" | "attention" | "team" | "done" | "info";
export type DispatchScope = "team" | "tasks" | "mixed";

export interface CompactionDividerContent {
  header: string;
  summary: string;
}

export interface ResolvedMasterMessageTemplate {
  kind:
    | "compaction_divider"
    | "system_report"
    | "assistant_error"
    | "assistant_cancelled"
    | "assistant_dispatch"
    | "assistant_card"
    | "assistant_standard";
  cleanText: string;
  renderableCards: UiCardSpec[];
  hasTasksCard: boolean;
  collapsedCardProse: { lead: string; hasLead: boolean } | null;
  compaction?: CompactionDividerContent;
  reportTone?: SystemReportTone;
  dispatchScope?: DispatchScope;
}

const COMPACTION_ICON_PREFIX_RE = /^📦\s*/u;
const ASSISTANT_ERROR_PREFIX_RE =
  /^(?:总控执行出错|Master execution error|Master error)[：:]\s*/i;
const ASSISTANT_CANCELLED_RE =
  /^(?:已手动取消本轮请求[。.]?|Cancelled this Master turn\.?)$/i;

/**
 * Splits a `📦 ...` session compaction divider message into its 1-line title header
 * and optional Markdown summary body (works for both historical and newly compacted messages).
 */
export function parseCompactionDividerContent(
  rawContent: string
): CompactionDividerContent {
  const trimmed = rawContent.trim();
  const lines = trimmed.split(/\r?\n/);
  const firstLine = (lines[0] ?? "").replace(COMPACTION_ICON_PREFIX_RE, "").trim();
  const rest = lines.slice(1).join("\n").trim();
  return {
    header: firstLine,
    summary: rest,
  };
}

/**
 * Infers semantic tone for a `system_event` auto-report from live entities,
 * falling back to clean content classification for historical messages whose
 * tasks/teams were later deleted.
 */
export function classifySystemReportTone(
  cleanText: string,
  relatedTeams: ReadonlyArray<TeamDetail>,
  relatedTasks: ReadonlyArray<Task>
): SystemReportTone {
  const hasErrorTask = relatedTasks.some((t) => t.status === "error");
  const hasErrorTeamMember = relatedTeams.some((d) =>
    d.members.some((m) => m.status === "error")
  );
  if (hasErrorTask || hasErrorTeamMember) {
    return "error";
  }

  const hasWaitingTask = relatedTasks.some((t) => t.status === "waiting_input");
  const hasPausedOrWaitingTeam = relatedTeams.some(
    (d) =>
      d.team.status === "paused" ||
      d.members.some((m) => m.status === "waiting_input")
  );
  if (hasWaitingTask || hasPausedOrWaitingTeam) {
    return "attention";
  }

  if (relatedTeams.length > 0) {
    return "team";
  }

  if (relatedTasks.length > 0 && relatedTasks.every((t) => t.status === "done")) {
    return "done";
  }

  // Fallback for historical system_event messages whose entities were deleted
  const head = cleanText.slice(0, 260);
  if (/(报错|失败|出错|异常|\berror\b|\bfailed\b)/i.test(head)) {
    return "error";
  }
  if (/(待审批|待确认|待处理|等待.*(?:审批|授权|确认)|已暂停|卡住|waiting_input|approval|paused|stalled)/i.test(head)) {
    return "attention";
  }
  if (/(协作小队|小队|team\b)/i.test(head)) {
    return "team";
  }
  if (/(已完成|全部完成|完成|completed|finished|done)/i.test(head)) {
    return "done";
  }
  return "info";
}

/**
 * Single source of truth classifying any non-user `MasterMessage` (historical OR new)
 * into a first-class presentation template with filtered renderable widgets.
 */
export function resolveMasterMessageTemplate(params: {
  msg: Pick<MasterMessage, "role" | "content" | "relatedTaskIds">;
  relatedTeams: ReadonlyArray<TeamDetail>;
  relatedTasks: ReadonlyArray<Task>;
}): ResolvedMasterMessageTemplate {
  const { msg, relatedTeams, relatedTasks } = params;
  const { cleanText, cards: rawCards } = parseMessageDirectives(msg.content);

  // Filter out unregistered/legacy card types (e.g. removed `settings`/`diff`/`git_log`)
  // BEFORE checking whether prose should collapse, preventing empty collapsed bubbles.
  const registeredCards = rawCards.filter((c) => isRegisteredWidgetType(c.type));

  // Avoid redundant "tasks" widget wrapper when this message already tracks specific entities
  const renderableCards =
    relatedTasks.length === 0 &&
    relatedTeams.length === 0 &&
    msg.role !== "system_event"
      ? registeredCards
      : registeredCards.filter((c) => c.type !== "tasks");

  const hasTasksCard = renderableCards.some((c) => c.type === "tasks");
  const collapsedCardProse =
    renderableCards.length > 0 ? splitCardLeadAndVerbose(cleanText) : null;

  if (msg.role === "system_event") {
    if (isCompactionDividerMessage(msg)) {
      return {
        kind: "compaction_divider",
        cleanText,
        renderableCards: [],
        hasTasksCard: false,
        collapsedCardProse: null,
        compaction: parseCompactionDividerContent(cleanText),
      };
    }

    return {
      kind: "system_report",
      cleanText,
      renderableCards,
      hasTasksCard,
      collapsedCardProse,
      reportTone: classifySystemReportTone(cleanText, relatedTeams, relatedTasks),
    };
  }

  const trimmed = cleanText.trim();
  if (
    renderableCards.length === 0 &&
    relatedTeams.length === 0 &&
    relatedTasks.length === 0
  ) {
    if (ASSISTANT_CANCELLED_RE.test(trimmed)) {
      return {
        kind: "assistant_cancelled",
        cleanText: trimmed,
        renderableCards: [],
        hasTasksCard: false,
        collapsedCardProse: null,
      };
    }
    if (ASSISTANT_ERROR_PREFIX_RE.test(trimmed)) {
      return {
        kind: "assistant_error",
        cleanText: trimmed.replace(ASSISTANT_ERROR_PREFIX_RE, "").trim() || trimmed,
        renderableCards: [],
        hasTasksCard: false,
        collapsedCardProse: null,
      };
    }
  }

  if (!hasTasksCard && (relatedTeams.length > 0 || relatedTasks.length > 0)) {
    const dispatchScope: DispatchScope =
      relatedTeams.length > 0 && relatedTasks.length > 0
        ? "mixed"
        : relatedTeams.length > 0
        ? "team"
        : "tasks";
    return {
      kind: "assistant_dispatch",
      cleanText,
      renderableCards,
      hasTasksCard,
      collapsedCardProse,
      dispatchScope,
    };
  }

  if (renderableCards.length > 0) {
    return {
      kind: "assistant_card",
      cleanText,
      renderableCards,
      hasTasksCard,
      collapsedCardProse,
    };
  }

  return {
    kind: "assistant_standard",
    cleanText,
    renderableCards: [],
    hasTasksCard: false,
    collapsedCardProse: null,
  };
}
