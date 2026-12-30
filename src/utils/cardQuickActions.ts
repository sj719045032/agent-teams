import type { Locale } from "../i18n";
import type { Project, Task, TeamDetail, VerificationReceipt } from "../types";
import {
  getTaskStatusFlags,
  isTaskResumableMember,
  isTaskStoppedOrError,
  isTeamDisbanded,
  isTeamNotDisbanded,
  isTeamPaused,
} from "./status";
import { isTeamRunning } from "../store/appStoreSelectors";
import {
  projectToMention,
  type ComposerPrefill,
} from "../components/composer/mentionTypes";

export interface TaskCardCapabilities {
  hasDiff: boolean;
  hasVerifyCommand: boolean;
  latestReceiptPassed: boolean | null;
  canOpenIde: boolean;
  canOpenTerminal: boolean;
  canRunVerify: boolean;
  canQuickMerge: boolean;
  canOpenPr: boolean;
  canUnarchive: boolean;
}

/**
 * Single Source of Truth deciding which contextual 1-click inline actions
 * are eligible on a task card (`InlineTaskCard`, `TopBarTasksPopover`,
 * `QuickActionsPalette`). Strictly uses typed status predicates (`AGENTS.md §1.2`).
 */
export function resolveTaskCardCapabilities(
  task: Task,
  context?: {
    project?: Project | null;
    latestVerification?: VerificationReceipt | null;
  }
): TaskCardCapabilities {
  const { isDone, isArchived } = getTaskStatusFlags(task);
  const hasDiff =
    task.diffFilesCount > 0 || task.diffAdditions > 0 || task.diffDeletions > 0;
  const hasWorkdir =
    Boolean(task.workdir?.trim()) && task.isolationType !== "worktree_cleaned";
  const hasVerifyCommand = Boolean(context?.project?.verifyCommand?.trim());
  const latestReceiptPassed =
    context?.latestVerification !== undefined &&
    context?.latestVerification !== null
      ? context.latestVerification.passed
      : null;

  return {
    hasDiff,
    hasVerifyCommand,
    latestReceiptPassed,
    canOpenIde: !isArchived && hasWorkdir,
    canOpenTerminal: !isArchived && hasWorkdir,
    canRunVerify:
      isDone &&
      !isArchived &&
      hasWorkdir &&
      hasVerifyCommand &&
      latestReceiptPassed !== true,
    canQuickMerge:
      isDone &&
      !isArchived &&
      task.isolationType === "worktree" &&
      hasDiff &&
      !task.prUrl,
    canOpenPr: Boolean(task.prUrl),
    canUnarchive: isArchived,
  };
}

export interface TeamCardCapabilities {
  running: boolean;
  canResume: boolean;
  canRestore: boolean;
  hasTeamDiff: boolean;
  totalAdditions: number;
  totalDeletions: number;
  primaryDiffTaskId: string | null;
  primaryWorkdir: string | null;
}

/**
 * Single Source of Truth computing contextual 1-click inline actions for a team row
 * (`TeamSummaryRow`, `QuickActionsPalette`).
 */
export function resolveTeamCardCapabilities(
  detail: TeamDetail
): TeamCardCapabilities {
  const { team, members } = detail;
  const running = isTeamRunning(detail);
  const hasResumableMember = members.some(isTaskResumableMember);
  const canResume =
    isTeamNotDisbanded(team) &&
    !running &&
    hasResumableMember &&
    (isTeamPaused(team) || members.some(isTaskStoppedOrError));
  const canRestore = isTeamDisbanded(team);

  let totalAdditions = 0;
  let totalDeletions = 0;
  let primaryDiffTaskId: string | null = null;
  let maxDiffScore = 0;
  let primaryWorkdir: string | null = null;

  for (const member of members) {
    const add = member.diffAdditions || 0;
    const del = member.diffDeletions || 0;
    totalAdditions += add;
    totalDeletions += del;
    const diffScore = add + del + (member.diffFilesCount || 0);
    if (diffScore > maxDiffScore) {
      maxDiffScore = diffScore;
      primaryDiffTaskId = member.id;
    }
    if (
      !primaryWorkdir &&
      member.workdir?.trim() &&
      member.isolationType !== "worktree_cleaned"
    ) {
      primaryWorkdir = member.workdir;
    }
  }

  return {
    running,
    canResume,
    canRestore,
    hasTeamDiff: totalAdditions > 0 || totalDeletions > 0 || maxDiffScore > 0,
    totalAdditions,
    totalDeletions,
    primaryDiffTaskId,
    primaryWorkdir,
  };
}

export interface ProjectQuickDispatchPreset {
  id: "audit" | "team" | "ship";
  label: string;
  description: string;
  icon: "shield-check" | "users" | "rocket";
  prefill: ComposerPrefill;
}

/**
 * Builds structured 1-click mouse dispatch presets bound to a specific project
 * (`ProjectsWidget` and `TopBarProjectsPopover`) without string-encoded skill prefixes.
 */
export function buildProjectQuickDispatches(
  project: Project,
  locale: Locale
): ProjectQuickDispatchPreset[] {
  const isEn = locale === "en-US";
  const mention = projectToMention(project);
  return [
    {
      id: "team",
      label: isEn ? "Build + Review Team" : "写审小队",
      description: isEn
        ? "Spin up coder + read-only reviewer team"
        : "组建开发 + 异构只读审查小队",
      icon: "users",
      prefill: {
        skillId: "team",
        mentions: [mention],
        text: isEn
          ? "Form a build + read-only review team to implement: "
          : "组建开发与只读审查小队实现以下需求：",
        replaceInput: true,
        replaceProjectMentions: true,
      },
    },
    {
      id: "audit",
      label: isEn ? "Read-Only Audit" : "只读体检",
      description: isEn
        ? "Parallel architecture/security/concurrency audit"
        : "只读排查架构、安全与并发隐患",
      icon: "shield-check",
      prefill: {
        skillId: "audit",
        mentions: [mention],
        text: isEn
          ? "Run a parallel read-only audit for architecture, security, and concurrency risks (P0/P1/P2)."
          : "只读并行排查架构、安全与并发风险，按 P0/P1/P2 输出改进清单。",
        replaceInput: true,
        replaceProjectMentions: true,
      },
    },
    {
      id: "ship",
      label: isEn ? "Ship Pipeline" : "端到端交付",
      description: isEn
        ? "Build -> Review -> Verify -> Safe Delivery"
        : "实现 → 审查 → 验证门禁 → 安全收尾",
      icon: "rocket",
      prefill: {
        skillId: "ship",
        mentions: [mention],
        text: isEn
          ? "Ship end-to-end (build, cross-CLI review, verify, safe delivery): "
          : "按端到端交付流水线推进以下需求：",
        replaceInput: true,
        replaceProjectMentions: true,
      },
    },
  ];
}
