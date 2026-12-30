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
 * are eligible on a task card (`InlineTaskCard`, `TopBarTasksPopover`).
 * Strictly uses typed status predicates (`AGENTS.md §1.2`).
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
 * (`TeamSummaryRow`).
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
