import type {
  Project,
  Task,
  TaskArchivePreflight,
  TeamDetail,
  VerificationReceipt,
} from "../types";
import {
  getTaskStatusFlags,
  isTaskResumableMember,
  isTaskStoppedOrError,
  isTeamDisbanded,
  isTeamNotDisbanded,
  isTeamPaused,
} from "./status";
import {
  isFeatureBranchIsolation,
  isTaskSafeToArchive,
  taskTracksCodeDiff,
} from "./closureSafety";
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
      isFeatureBranchIsolation(task.isolationType) &&
      hasDiff &&
      !task.prUrl,
    canOpenPr: Boolean(task.prUrl),
    canUnarchive: isArchived,
  };
}

export type TaskPrimaryQuickAction =
  | "approve"
  | "stop"
  | "retry"
  | "resume"
  | "open_pr"
  | "view_diff"
  | "archive"
  | "unarchive"
  | null;

export interface TaskPrimaryQuickActionContext {
  caps?: TaskCardCapabilities;
  preflight?: Pick<
    TaskArchivePreflight,
    "closureStage" | "riskLevel" | "safeForBatchArchive" | "reasons"
  > | null;
  /** Whether the host surface provides an unarchive handler (defaults to true). */
  hasUnarchiveHandler?: boolean;
}

/**
 * Single Source of Truth selecting AT MOST ONE primary inline quick action
 * for a task row/card (`TopBarTasksPopover`, `InlineTaskCard`).
 *
 * Guarantees visual restraint (1 primary action + `···` overflow menu) while
 * surfacing the single most useful action for the task's current lifecycle and
 * business-closure state (`AGENTS.md §1.2`, `§1.9`):
 * - `waiting_input` -> `"approve"`
 * - `running` / `queued` -> `"stop"`
 * - `standby` -> `null`
 * - `error` -> `"retry"`
 * - `stopped` -> `"resume"`
 * - `archived` -> `"unarchive"` (when host provides an unarchive handler)
 * - `done`:
 *   1. active open PR (`prUrl` && not `worktree_cleaned`) -> `"open_pr"`
 *   2. pending acceptance / unmerged or unreviewed changes -> `"view_diff"`
 *   3. safe to archive (`isTaskSafeToArchive(preflight)`) -> `"archive"`
 *   4. protected by active workflow / pending continuation with no diff/PR -> `null`
 */
export function resolveTaskPrimaryQuickAction(
  task: Task,
  context?: TaskPrimaryQuickActionContext
): TaskPrimaryQuickAction {
  const {
    isWaiting,
    isRunning,
    isStandby,
    isError,
    isStopped,
    isArchived,
    isDone,
  } = getTaskStatusFlags(task);

  if (isWaiting) return "approve";
  if (isRunning) return "stop";
  if (isStandby) return null;
  if (isError) return "retry";
  if (isStopped) return "resume";
  if (isArchived) {
    return context?.hasUnarchiveHandler === false ? null : "unarchive";
  }
  if (!isDone) return null;

  const caps = context?.caps ?? resolveTaskCardCapabilities(task);
  const preflight = context?.preflight ?? null;
  const hasOpenPr =
    caps.canOpenPr && task.isolationType !== "worktree_cleaned";
  if (hasOpenPr) {
    return "open_pr";
  }

  const hasPendingChanges =
    Boolean(preflight?.reasons.includes("unmerged_worktree")) ||
    Boolean(preflight?.reasons.includes("unreviewed_changes")) ||
    (caps.hasDiff && taskTracksCodeDiff(task));
  if (hasPendingChanges) {
    return "view_diff";
  }

  if (preflight && isTaskSafeToArchive(preflight)) {
    return "archive";
  }

  return null;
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
