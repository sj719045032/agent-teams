import type { Locale } from "../i18n";
import type { MasterMessage, Task, TeamDetail } from "../types";
import { formatTaskProjectLabel, isWorkspaceTask } from "../store/appStore";
import { parseCompactionDividerContent } from "./masterMessageTemplates";
import type { NextActionChip } from "./widgets/widgetDirectives";

const UUID_RE =
  /\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/gi;

/**
 * Safeguard ensuring clickable `<next_actions>` prompts never expose raw 36-char
 * task/team UUIDs inside user chat bubbles if the model forgets the prompt rule.
 */
export function humanizeActionPrompt(
  prompt: string,
  taskMap: Map<string, Task>,
  teams: TeamDetail[],
  locale: Locale
): string {
  if (!UUID_RE.test(prompt)) return prompt;
  UUID_RE.lastIndex = 0;
  const teamMap = new Map<string, string>();
  for (const item of teams) {
    teamMap.set(item.team.id.toLowerCase(), item.team.title);
  }
  const wrap = (title: string) =>
    locale === "en-US" ? `"${title}"` : `「${title}」`;
  return prompt.replace(UUID_RE, (id) => {
    const task = taskMap.get(id) ?? taskMap.get(id.toLowerCase());
    if (task) return wrap(task.title);
    const teamTitle = teamMap.get(id.toLowerCase());
    if (teamTitle) return wrap(teamTitle);
    return id;
  });
}

export const INITIAL_VISIBLE_MESSAGES = 24;
export const LOAD_MORE_STEP = 30;

/**
 * Fallback guard when a message includes structured `<ui_cards>`:
 * If the model still outputs a verbose bulleted/multi-line text block alongside a card,
 * keep only the short 1-line lead summary visible and collapse the rest behind a subtle toggle
 * so the interactive card remains the visual hero.
 */
export function splitCardLeadAndVerbose(
  text: string
): { lead: string; hasLead: boolean } | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  const nonEmptyLines = trimmed
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  const listLineCount = nonEmptyLines.filter((l) =>
    /^([-*•]|\d+[.)])\s+/.test(l)
  ).length;
  const hasMarkdownTable = nonEmptyLines.some((l) => /^\|.*\|$/.test(l));

  if (listLineCount < 1 && nonEmptyLines.length <= 3 && !hasMarkdownTable) {
    return null;
  }

  const firstLine = nonEmptyLines[0] ?? "";
  const firstIsListOrTable =
    /^([-*•]|\d+[.)])\s+/.test(firstLine) || /^\|.*\|$/.test(firstLine);
  if (!firstIsListOrTable && firstLine.length <= 140) {
    return { lead: firstLine, hasLead: true };
  }
  return { lead: "", hasLead: false };
}

/** Zero-latency fallback suggestions for older messages or when Master omits <next_actions>. */
export function inferFallbackActions(
  msg: MasterMessage,
  taskMap: Map<string, Task>,
  locale: Locale
): NextActionChip[] {
  if (msg.role === "user") return [];
  const isEn = locale === "en-US";
  const chips: NextActionChip[] = [];
  const related = msg.relatedTaskIds
    .map((id) => taskMap.get(id))
    .filter((t): t is Task => Boolean(t));
  const text = msg.content;

  const waiting = related.find((t) => t.status === "waiting_input");
  const errored = related.find((t) => t.status === "error");
  const doneWorktree = related.find(
    (t) =>
      t.status === "done" &&
      t.isolationType === "worktree" &&
      (t.diffFilesCount > 0 || t.diffAdditions > 0 || t.diffDeletions > 0)
  );
  const doneReadOnly = related.find(
    (t) =>
      t.status === "done" &&
      t.diffFilesCount === 0 &&
      t.diffAdditions === 0 &&
      t.diffDeletions === 0
  );
  const doneAny = related.find((t) => t.status === "done");

  const generalLabel = isEn ? "General" : "通用";
  if (waiting) {
    const label = formatTaskProjectLabel(waiting, generalLabel);
    chips.push({
      label: isEn ? "Approve & Continue" : "放行并继续执行",
      prompt: isEn
        ? `Approve permissions for [${label}] task "${waiting.title}" and continue.`
        : `批准 ${label} 的任务「${waiting.title}」权限请求并继续完成。`,
      send: true,
    });
  }
  if (errored) {
    const label = formatTaskProjectLabel(errored, generalLabel);
    chips.push({
      label: isEn ? "Retry Task" : "重试该任务",
      prompt: isEn
        ? `Please retry [${label}] task "${errored.title}".`
        : `请重试 ${label} 的任务「${errored.title}」。`,
      send: true,
    });
  }
  if (doneWorktree) {
    const label = formatTaskProjectLabel(doneWorktree, generalLabel);
    chips.push({
      label: isEn ? "Review Diff & Merge" : "检查 Diff 并合回主分支",
      prompt: isEn
        ? `Review the diff of [${label}] task "${doneWorktree.title}" and merge into main if clean.`
        : `检查 ${label} 的任务「${doneWorktree.title}」改动，没问题就直接合回主分支。`,
      send: true,
    });
  }
  if (
    doneReadOnly &&
    !isWorkspaceTask(doneReadOnly) &&
    /P0|P1|优化|修复|清单|问题|fix|optimi|issue/i.test(text)
  ) {
    const label = formatTaskProjectLabel(doneReadOnly, generalLabel);
    chips.push({
      label: isEn ? "Dispatch Fixes from Checklist" : "按清单派发优化任务",
      prompt: isEn
        ? `Based on the findings of [${label}] task "${doneReadOnly.title}", dispatch prioritized fix tasks and verify with tests.`
        : `基于 ${label} 的任务「${doneReadOnly.title}」结论，按优先级派发代码修复与优化任务并验证测试。`,
      send: true,
    });
  }
  if (doneAny) {
    chips.push({
      label: isEn ? "Archive Completed" : "归档已完成任务",
      prompt: isEn
        ? related.filter((t) => t.status === "done").length > 1
          ? "Archive these completed tasks."
          : `Archive task "${doneAny.title}".`
        : related.filter((t) => t.status === "done").length > 1
        ? "帮我把这几个已完成的任务归档。"
        : `帮我归档任务「${doneAny.title}」。`,
      send: true,
    });
  }

  if (chips.length === 0) {
    const running = related.find(
      (t) => t.status === "running" || t.status === "queued"
    );
    if (running) {
      const label = formatTaskProjectLabel(running, generalLabel);
      chips.push({
        label: isEn ? "Refresh Progress" : "刷新任务进展",
        prompt: isEn
          ? `Check the latest progress of [${label}] task "${running.title}".`
          : `查看 ${label} 的任务「${running.title}」最新进展`,
        send: true,
      });
      chips.push({
        label: isEn ? "Stop Task" : "停止该任务",
        prompt: isEn
          ? `Stop [${label}] task "${running.title}".`
          : `停止 ${label} 的任务「${running.title}」`,
        send: true,
      });
    } else if (/扫描|git 仓库|可接入|repositories|git repo/i.test(text)) {
      chips.push({
        label: isEn ? "Connect Discovered Repos" : "接入上述新仓库",
        prompt: isEn
          ? "Connect the newly discovered repositories above to my project list: "
          : "帮我把上面未接入的仓库添加到项目列表：",
        send: false,
      });
    } else if (/全局配置|偏好|权限模式|IDE|settings|preferences/i.test(text)) {
      chips.push({
        label: isEn ? "Adjust Model or Preferences" : "调整模型或偏好",
        prompt: isEn ? "Update my settings: " : "帮我调整配置：",
        send: false,
      });
    } else if (/建议下一步|next step/i.test(text)) {
      chips.push({
        label: isEn ? "Run Suggested Next Step" : "按建议执行下一步",
        prompt: isEn
          ? "Proceed with the next step you just recommended."
          : "按你刚才建议的下一步继续执行。",
        send: true,
      });
    }
  }

  return chips.slice(0, 3);
}

/**
 * Resolves the contextual `Next Steps` chips shown above the Master composer.
 *
 * When the latest non-user turn has no explicit `nextActions` (for example, after
 * manually cancelling an in-flight Master request), preserves the most recent prior
 * turn's actionable suggestions within the same session (stopping at any compaction
 * divider) before falling back to heuristic task-state chips.
 */
export function resolveComposerNextActions(
  messages: MasterMessage[],
  taskMap: Map<string, Task>,
  teams: TeamDetail[],
  locale: Locale
): NextActionChip[] {
  if (messages.length === 0) return [];
  const last = messages[messages.length - 1];
  if (last.role === "user") return [];

  const humanize = (actions: NextActionChip[]) =>
    actions.map((a) => ({
      ...a,
      prompt: humanizeActionPrompt(a.prompt, taskMap, teams, locale),
    }));

  if ((last.nextActions?.length ?? 0) > 0) {
    return humanize(last.nextActions!);
  }

  // If the latest message itself is a compaction divider, do not inherit pre-compaction chips.
  if (
    last.role === "system_event" &&
    parseCompactionDividerContent(last.content)
  ) {
    return [];
  }

  // Check if the latest message carries urgent/terminal task actions (approval/error/done)
  const lastFallback = inferFallbackActions(last, taskMap, locale);
  const lastHasUrgentOrTerminal = last.relatedTaskIds.some((id) => {
    const t = taskMap.get(id);
    return (
      t?.status === "waiting_input" ||
      t?.status === "error" ||
      t?.status === "done"
    );
  });
  if (lastHasUrgentOrTerminal && lastFallback.length > 0) {
    return lastFallback;
  }

  // Walk back within the current session to preserve prior valid suggestions
  // (e.g., when a user sends a turn and cancels it mid-flight).
  const minIdx = Math.max(0, messages.length - 7);
  for (let i = messages.length - 2; i >= minIdx; i--) {
    const prev = messages[i];
    if (prev.role === "user") continue;
    if (
      prev.role === "system_event" &&
      parseCompactionDividerContent(prev.content)
    ) {
      break;
    }
    if ((prev.nextActions?.length ?? 0) > 0) {
      return humanize(prev.nextActions!);
    }
    const prevFallback = inferFallbackActions(prev, taskMap, locale);
    if (prevFallback.length > 0) {
      return prevFallback;
    }
  }

  return lastFallback;
}

