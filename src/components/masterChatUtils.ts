import type { Locale } from "../i18n";
import type { MasterMessage, Project, Task } from "../types";
import type { NextActionChip } from "./widgets/widgetDirectives";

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

  if (listLineCount < 2 && nonEmptyLines.length <= 3 && !hasMarkdownTable) {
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

  if (waiting) {
    chips.push({
      label: isEn ? "Approve & Continue" : "放行并继续执行",
      prompt: isEn
        ? `Approve permissions for [${waiting.projectName}] task "${waiting.title}" (${waiting.id.slice(0, 8)}) and continue in Turbo mode.`
        : `批准 [${waiting.projectName}] 任务「${waiting.title}」(${waiting.id.slice(0, 8)}) 的权限请求并切 Turbo 继续完成。`,
      send: true,
    });
  }
  if (errored) {
    chips.push({
      label: isEn ? "Retry Task" : "重试该任务",
      prompt: isEn
        ? `Please retry [${errored.projectName}] task "${errored.title}" (${errored.id.slice(0, 8)}).`
        : `请重试 [${errored.projectName}] 任务「${errored.title}」(${errored.id.slice(0, 8)})。`,
      send: true,
    });
  }
  if (doneWorktree) {
    chips.push({
      label: isEn ? "Review Diff & Merge" : "检查 Diff 并合回主分支",
      prompt: isEn
        ? `Review the diff of [${doneWorktree.projectName}] task "${doneWorktree.title}" (${doneWorktree.id.slice(0, 8)}) and merge into main if clean.`
        : `检查 [${doneWorktree.projectName}] 任务「${doneWorktree.title}」(${doneWorktree.id.slice(0, 8)}) 的 Diff，没问题就直接合回主分支。`,
      send: true,
    });
  }
  if (doneReadOnly && /P0|P1|优化|修复|清单|问题|fix|optimi|issue/i.test(text)) {
    chips.push({
      label: isEn ? "Dispatch Fixes from Checklist" : "按清单派发优化任务",
      prompt: isEn
        ? `Based on the findings of [${doneReadOnly.projectName}] task "${doneReadOnly.title}" (${doneReadOnly.id.slice(0, 8)}), dispatch prioritized fix tasks and verify with tests.`
        : `基于 [${doneReadOnly.projectName}] 任务「${doneReadOnly.title}」(${doneReadOnly.id.slice(0, 8)}) 的结论，按优先级派发代码修复与优化任务并验证测试。`,
      send: true,
    });
  }
  if (doneAny) {
    chips.push({
      label: isEn ? "Archive Completed" : "归档已完成任务",
      prompt: isEn
        ? related.filter((t) => t.status === "done").length > 1
          ? "Archive these completed tasks."
          : `Archive task "${doneAny.title}" (${doneAny.id.slice(0, 8)}).`
        : related.filter((t) => t.status === "done").length > 1
        ? "帮我把这几个已完成的任务归档。"
        : `帮我归档任务「${doneAny.title}」(${doneAny.id.slice(0, 8)})。`,
      send: true,
    });
  }

  if (chips.length === 0) {
    if (/扫描|git 仓库|可接入|repositories|git repo/i.test(text)) {
      chips.push({
        label: isEn ? "Connect Discovered Repos" : "接入上述新仓库",
        prompt: isEn
          ? "Connect the newly discovered repositories above to my project list: "
          : "帮我把上面未接入的仓库添加到项目列表：",
        send: false,
      });
    } else if (/全局配置|偏好|权限模式|IDE|settings|preferences/i.test(text)) {
      chips.push({
        label: isEn ? "Switch IDE to Cursor" : "修改 IDE 为 Cursor",
        prompt: isEn
          ? "Change external IDE command to cursor"
          : "把外部 IDE 命令改成 cursor",
        send: true,
      });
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

