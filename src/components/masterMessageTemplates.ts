import type { MasterMessage, Task, TeamDetail } from "../types";
import { isCompactionDividerMessage } from "./composer/compactSessionHelpers";
import {
  isRegisteredWidgetType,
  type UiCardSpec,
} from "./widgets/widgetDirectives";
import { splitCardLeadAndVerbose } from "./masterChatUtils";

export type SystemReportTone = "error" | "attention" | "team" | "done" | "info";
export type SystemReportSource = "team" | "task";
export type DispatchScope = "team" | "tasks" | "mixed";

export type SystemReportHeaderKey =
  | "masterChat.templates.reportError"
  | "masterChat.templates.reportAttention"
  | "masterChat.templates.reportTeam"
  | "masterChat.templates.reportDone"
  | "masterChat.templates.reportTask";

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
  reportSource?: SystemReportSource;
  dispatchScope?: DispatchScope;
}

const COMPACTION_ICON_PREFIX_RE = /^📦\s*/u;
const ASSISTANT_ERROR_PREFIX_RE =
  /^(?:总控执行出错|Master execution error|Master error)[：:]\s*/i;
const ASSISTANT_CANCELLED_RE =
  /^(?:已手动取消本轮请求[。.]?|Cancelled this Master turn\.?)$/i;
const HISTORICAL_TEAM_REPORT_RE =
  /(?:^|[\n\r]\s*(?:[•*-]\s*)?)(?:\[?协作小队\]?|\b(?:collaboration\s+)?team\s+(?:["“«]|(?:has\s+)?(?:completed|finished|paused|converged|disbanded)\b))|(?:^|[\s[【•·])(?:协作小队|小队)(?:[「《"“\]】]|已(?:完成|暂停|收敛|解散|恢复)|成员)/i;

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
 * Determines whether a `system_event` auto-report originates from a collaboration team
 * or from standalone task execution, preferring structured entity / ID references over
 * text heuristics.
 */
export function classifySystemReportSource(
  cleanText: string,
  relatedTeams: ReadonlyArray<TeamDetail>,
  relatedTasks: ReadonlyArray<Task>,
  relatedTaskIds?: ReadonlyArray<string>
): SystemReportSource {
  if (relatedTeams.length > 0) {
    return "team";
  }

  const hasExplicitTeamRef = Boolean(
    relatedTaskIds?.some((id) => id.startsWith("team:"))
  );
  if (hasExplicitTeamRef) {
    return "team";
  }

  if (relatedTasks.length > 0) {
    return "task";
  }

  if (relatedTaskIds && relatedTaskIds.length > 0) {
    return "task";
  }

  // Fallback for legacy entity-less historical system_event records
  const head = cleanText.slice(0, 260);
  if (HISTORICAL_TEAM_REPORT_RE.test(head)) {
    return "team";
  }

  return "task";
}

/**
 * Resolves the localized sender header i18n key for a `system_report` message.
 * Guarantees `"masterChat.templates.reportTeam"` is only emitted when the callback
 * actually belongs to a collaboration team.
 */
export function resolveSystemReportHeaderKey(
  tone: SystemReportTone,
  source: SystemReportSource = "task"
): SystemReportHeaderKey {
  switch (tone) {
    case "error":
      return "masterChat.templates.reportError";
    case "attention":
      return "masterChat.templates.reportAttention";
    case "team":
      return source === "team"
        ? "masterChat.templates.reportTeam"
        : "masterChat.templates.reportTask";
    case "done":
      return "masterChat.templates.reportDone";
    default:
      return source === "team"
        ? "masterChat.templates.reportTeam"
        : "masterChat.templates.reportTask";
  }
}

/**
 * Infers semantic tone for a `system_event` auto-report from live entities,
 * falling back to clean content classification ONLY for historical messages whose
 * tasks/teams were later deleted.
 */
export function classifySystemReportTone(
  cleanText: string,
  relatedTeams: ReadonlyArray<TeamDetail>,
  relatedTasks: ReadonlyArray<Task>,
  relatedTaskIds?: ReadonlyArray<string>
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

  const source = classifySystemReportSource(
    cleanText,
    relatedTeams,
    relatedTasks,
    relatedTaskIds
  );

  if (relatedTeams.length > 0) {
    return "team";
  }

  if (relatedTasks.length > 0) {
    if (source === "team") {
      return "team";
    }
    if (
      relatedTasks.every((t) => t.status === "done" || t.status === "archived")
    ) {
      return "done";
    }
    return "info";
  }

  // Fallback for historical system_event messages whose entities were deleted
  const head = cleanText.slice(0, 260);
  if (/(报错|失败|出错|异常|\berror\b|\bfailed\b)/i.test(head)) {
    return "error";
  }
  if (
    /(待审批|待确认|待处理|等待.*(?:审批|授权|确认)|已暂停|卡住|waiting_input|approval|paused|stalled)/i.test(
      head
    )
  ) {
    return "attention";
  }
  if (source === "team") {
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
  msg: Pick<MasterMessage, "role" | "content" | "relatedTaskIds" | "uiCards">;
  relatedTeams: ReadonlyArray<TeamDetail>;
  relatedTasks: ReadonlyArray<Task>;
}): ResolvedMasterMessageTemplate {
  const { msg, relatedTeams, relatedTasks } = params;
  const cleanText = msg.content;
  const rawCards = msg.uiCards ?? [];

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

    const reportSource = classifySystemReportSource(
      cleanText,
      relatedTeams,
      relatedTasks,
      msg.relatedTaskIds
    );
    return {
      kind: "system_report",
      cleanText,
      renderableCards,
      hasTasksCard,
      collapsedCardProse,
      reportSource,
      reportTone: classifySystemReportTone(
        cleanText,
        relatedTeams,
        relatedTasks,
        msg.relatedTaskIds
      ),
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
