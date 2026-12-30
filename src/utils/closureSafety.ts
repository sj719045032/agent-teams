import type {
  ArchiveRiskLevel,
  PendingApproval,
  PendingContinuation,
  Task,
  TaskArchivePreflight,
  TaskArchiveRiskReason,
  TaskClosureStage,
  TeamClosureStage,
  TeamDetail,
  TeamDisbandMemberRisk,
  TeamDisbandPreflight,
  TeamDisbandRiskReason,
  WorkflowRun,
} from "../types";
import {
  isTaskArchived,
  isTaskDone,
  isTaskRunning,
  isTaskStandby,
  isTaskStoppedOrError,
  isTaskWaitingInput,
  isTeamCompleted,
  isTeamDisbanded,
  isTeamPaused,
  isWorkflowRunTerminal,
} from "./status";

/**
 * Single Source of Truth for frontend orthogonal business-closure & safe-archive /
 * safe-disband preflight evaluation (`AGENTS.md §1.2`, `§1.6`).
 *
 * Mirrors Rust `evaluate_task_archive_preflight` (`task_service/archive_guard.rs`) and
 * `evaluate_team_disband_preflight` (`team_service/disband_guard.rs`) so UI display
 * layering, preflight badges, and confirmation popovers never drift from backend guards.
 */

export interface ClosureSafetyContext {
  workflowRuns: WorkflowRun[];
  pendingContinuations: PendingContinuation[];
  pendingApprovals?: PendingApproval[];
  /**
   * Optional non-blocking live backend preflight results (e.g. disk-level
   * `worktree_has_unmerged_changes` checks and cross-session continuations).
   */
  livePreflights?: Record<string, TaskArchivePreflight>;
}

/**
 * Deterministic fingerprint of task fields that can alter archive safety preflight.
 * Used to automatically invalidate cached live backend preflights when a task mutates.
 */
export function computeTaskArchiveFingerprint(
  task: Pick<
    Task,
    | "id"
    | "status"
    | "isolationType"
    | "workdir"
    | "branchName"
    | "baseBranch"
    | "prUrl"
    | "diffFilesCount"
    | "diffAdditions"
    | "diffDeletions"
    | "workflowRunId"
    | "teamId"
    | "updatedAt"
  >
): string {
  return [
    task.status,
    task.isolationType,
    task.workdir,
    task.branchName ?? "",
    task.baseBranch ?? "",
    task.prUrl ?? "",
    task.diffFilesCount,
    task.diffAdditions,
    task.diffDeletions,
    task.workflowRunId ?? "",
    task.teamId ?? "",
    task.updatedAt,
  ].join("|");
}

export function isTaskRiskReasonHardProtected(
  reason: TaskArchiveRiskReason
): boolean {
  return (
    reason === "active_workflow" ||
    reason === "pending_continuation" ||
    reason === "waiting_input" ||
    reason === "standby" ||
    reason === "running_or_queued"
  );
}

export function isTaskRiskReasonDeliveryPending(
  reason: TaskArchiveRiskReason
): boolean {
  return (
    reason === "unmerged_worktree" ||
    reason === "open_pr" ||
    reason === "unreviewed_changes"
  );
}

export function isTeamRiskReasonHardProtected(
  reason: TeamDisbandRiskReason
): boolean {
  return (
    reason === "active_workflow" ||
    reason === "pending_continuation" ||
    reason === "active_members" ||
    reason === "waiting_input_members" ||
    reason === "standby_members"
  );
}

export function isTeamRiskReasonDeliveryPending(
  reason: TeamDisbandRiskReason
): boolean {
  return (
    reason === "unmerged_worktree" ||
    reason === "open_pr" ||
    reason === "unreviewed_changes"
  );
}

/** Mirrors Rust `Task::tracks_code_diff()`. */
export function taskTracksCodeDiff(
  task: Pick<Task, "isolationType" | "teamId" | "accessMode">
): boolean {
  return (
    task.isolationType !== "worktree_cleaned" &&
    task.accessMode !== "read_only" &&
    !(Boolean(task.teamId) && task.isolationType === "shared")
  );
}

/** True when the isolation type represents an owned feature-branch workspace (`worktree` or `main_branch`). */
export function isFeatureBranchIsolation(isolationType?: string): boolean {
  return isolationType === "worktree" || isolationType === "main_branch";
}

/** True when the task owns a feature-branch workspace (`worktree` / `main_branch`) or standalone DAG inherited workspace. */
export function isTaskWorktreeLike(
  task: Pick<Task, "isolationType" | "teamId">
): boolean {
  return (
    isFeatureBranchIsolation(task.isolationType) ||
    (!task.teamId && task.isolationType === "shared")
  );
}

/**
 * True when a task benefits from non-blocking live backend archive preflight:
 * - Any `done` task (for "safe to archive" vs disk-level unmerged/continuation detection)
 * - Stopped / errored tasks owning a worktree (for disk-level unmerged warning badges)
 */
export function isTaskArchivePreflightCandidate(
  task: Pick<Task, "status" | "isolationType" | "teamId">
): boolean {
  return (
    isTaskDone(task) ||
    (isTaskStoppedOrError(task) && isTaskWorktreeLike(task))
  );
}

export function taskHasCodeDiff(
  task: Pick<Task, "diffFilesCount" | "diffAdditions" | "diffDeletions">
): boolean {
  return (
    task.diffFilesCount > 0 || task.diffAdditions > 0 || task.diffDeletions > 0
  );
}

export function assessTaskArchiveSafety(
  task: Task,
  ctx: ClosureSafetyContext
): TaskArchivePreflight {
  if (isTaskArchived(task)) {
    return {
      taskId: task.id,
      taskTitle: task.title,
      status: task.status,
      closureStage: "archived",
      riskLevel: "safe",
      safeForBatchArchive: false,
      requiresConfirmation: false,
      reasons: [],
      activeWorkflowIds: [],
      pendingContinuationIds: [],
      detail: "",
    };
  }

  const reasons: TaskArchiveRiskReason[] = [];
  const activeWorkflowIds: string[] = [];
  const pendingContinuationIds: string[] = [];

  for (const run of ctx.workflowRuns) {
    if (isWorkflowRunTerminal(run)) continue;
    const linkedDirectly =
      task.workflowRunId === run.id ||
      run.steps.some((s) => s.linkedTaskId === task.id);
    const linkedViaTeam =
      Boolean(task.teamId) &&
      run.steps.some((s) => s.linkedTeamId === task.teamId);
    if (
      (linkedDirectly || linkedViaTeam) &&
      !activeWorkflowIds.includes(run.id)
    ) {
      activeWorkflowIds.push(run.id);
    }
  }
  if (activeWorkflowIds.length > 0) {
    reasons.push("active_workflow");
  }

  const teamTriggerKey = task.teamId ? `team:${task.teamId}` : null;
  for (const cont of ctx.pendingContinuations) {
    const matchesTask = cont.triggerIds.includes(task.id);
    const matchesTeam =
      teamTriggerKey !== null && cont.triggerIds.includes(teamTriggerKey);
    if (
      (matchesTask || matchesTeam) &&
      !pendingContinuationIds.includes(cont.id)
    ) {
      pendingContinuationIds.push(cont.id);
    }
  }
  if (pendingContinuationIds.length > 0) {
    reasons.push("pending_continuation");
  }

  const hasPendingApproval = Boolean(
    ctx.pendingApprovals?.some((a) => a.taskId === task.id)
  );
  if (isTaskRunning(task)) {
    reasons.push("running_or_queued");
  } else if (isTaskWaitingInput(task)) {
    reasons.push("waiting_input");
  } else if (isTaskStandby(task)) {
    reasons.push("standby");
  }
  if (hasPendingApproval && !reasons.includes("waiting_input")) {
    reasons.push("waiting_input");
  }

  const hasTrackedDiff = taskTracksCodeDiff(task) && taskHasCodeDiff(task);
  const hasOpenPr =
    Boolean(task.prUrl?.trim()) && task.isolationType !== "worktree_cleaned";

  const isWorktreeLike = isTaskWorktreeLike(task);
  if (isWorktreeLike && hasTrackedDiff) {
    reasons.push("unmerged_worktree");
  }
  if (hasOpenPr) {
    reasons.push("open_pr");
  }
  if (task.isolationType === "direct" && hasTrackedDiff) {
    reasons.push("unreviewed_changes");
  }

  // Merge non-blocking live backend preflight signals (such as disk-level
  // `worktree_has_unmerged_changes` when cached `diffFilesCount === 0` or
  // cross-session pending continuations) without overriding newer local state.
  const live = ctx.livePreflights?.[task.id];
  if (live && live.taskId === task.id && live.status === task.status) {
    if (
      live.reasons.includes("unmerged_worktree") &&
      isWorktreeLike &&
      !reasons.includes("unmerged_worktree")
    ) {
      reasons.push("unmerged_worktree");
    }
    if (
      live.reasons.includes("open_pr") &&
      task.isolationType !== "worktree_cleaned" &&
      !reasons.includes("open_pr")
    ) {
      reasons.push("open_pr");
    }
    if (
      live.reasons.includes("unreviewed_changes") &&
      task.isolationType === "direct" &&
      !reasons.includes("unreviewed_changes")
    ) {
      reasons.push("unreviewed_changes");
    }
    if (live.reasons.includes("pending_continuation")) {
      if (!reasons.includes("pending_continuation")) {
        reasons.push("pending_continuation");
      }
      for (const contId of live.pendingContinuationIds) {
        if (!pendingContinuationIds.includes(contId)) {
          pendingContinuationIds.push(contId);
        }
      }
    }
    if (live.reasons.includes("active_workflow")) {
      const terminalWorkflowIds = new Set(
        ctx.workflowRuns.filter(isWorkflowRunTerminal).map((r) => r.id)
      );
      const nonTerminalLiveWfIds = live.activeWorkflowIds.filter(
        (id) => !terminalWorkflowIds.has(id)
      );
      const shouldKeepLiveWorkflow =
        live.activeWorkflowIds.length === 0 || nonTerminalLiveWfIds.length > 0;
      if (shouldKeepLiveWorkflow) {
        if (!reasons.includes("active_workflow")) {
          reasons.push("active_workflow");
        }
        for (const wfId of nonTerminalLiveWfIds) {
          if (!activeWorkflowIds.includes(wfId)) {
            activeWorkflowIds.push(wfId);
          }
        }
      }
    }
  }

  const hasHardProtection = reasons.some(isTaskRiskReasonHardProtected);
  const hasDeliveryPending = reasons.some(isTaskRiskReasonDeliveryPending);

  let closureStage: TaskClosureStage;
  if (
    reasons.includes("active_workflow") ||
    reasons.includes("pending_continuation") ||
    activeWorkflowIds.length > 0 ||
    pendingContinuationIds.length > 0
  ) {
    closureStage = "orchestration_active";
  } else if (
    isTaskRunning(task) ||
    isTaskWaitingInput(task) ||
    isTaskStandby(task) ||
    hasPendingApproval
  ) {
    closureStage = "in_progress";
  } else if (isTaskDone(task)) {
    closureStage = hasDeliveryPending ? "pending_acceptance" : "closed";
  } else {
    closureStage = "needs_attention";
  }

  const riskLevel: ArchiveRiskLevel = hasHardProtection
    ? "protected"
    : hasDeliveryPending
    ? "high_risk"
    : "safe";

  return {
    taskId: task.id,
    taskTitle: task.title,
    status: task.status,
    closureStage,
    riskLevel,
    safeForBatchArchive: isTaskDone(task) && riskLevel === "safe",
    requiresConfirmation: riskLevel !== "safe",
    reasons,
    activeWorkflowIds,
    pendingContinuationIds,
    detail: "",
  };
}

export interface BatchArchivePartition {
  safeToArchive: Task[];
  protectedSkipped: Array<{ task: Task; preflight: TaskArchivePreflight }>;
  unmergedSkipped: Array<{ task: Task; preflight: TaskArchivePreflight }>;
}

/**
 * Partitions candidate tasks for batch "Archive Done" into safe-to-archive vs
 * hard-protected (active workflow / continuation_goal / waiting_input / standby / running)
 * vs unmerged/pending-acceptance (`high_risk`).
 */
export function partitionBatchArchiveCandidates(
  candidates: Task[],
  ctx: ClosureSafetyContext
): BatchArchivePartition {
  const safeToArchive: Task[] = [];
  const protectedSkipped: Array<{
    task: Task;
    preflight: TaskArchivePreflight;
  }> = [];
  const unmergedSkipped: Array<{
    task: Task;
    preflight: TaskArchivePreflight;
  }> = [];

  for (const task of candidates) {
    if (isTaskArchived(task)) continue;
    const preflight = assessTaskArchiveSafety(task, ctx);
    if (preflight.safeForBatchArchive) {
      safeToArchive.push(task);
    } else if (
      preflight.riskLevel === "protected" ||
      !isTaskDone(task)
    ) {
      protectedSkipped.push({ task, preflight });
    } else {
      unmergedSkipped.push({ task, preflight });
    }
  }

  return { safeToArchive, protectedSkipped, unmergedSkipped };
}

function pushUniqueTeamReason(
  reasons: TeamDisbandRiskReason[],
  reason: TeamDisbandRiskReason
): void {
  if (!reasons.includes(reason)) {
    reasons.push(reason);
  }
}

export function assessTeamDisbandSafety(
  detail: TeamDetail,
  ctx: ClosureSafetyContext
): TeamDisbandPreflight {
  const { team, members } = detail;
  if (isTeamDisbanded(team)) {
    return {
      teamId: team.id,
      teamTitle: team.title,
      status: team.status,
      closureStage: "disbanded",
      riskLevel: "safe",
      safeForBatchCleanup: false,
      requiresHighRiskConfirmation: false,
      reasons: [],
      activeWorkflowIds: [],
      pendingContinuationIds: [],
      affectedMembers: [],
      detail: "",
    };
  }

  const reasons: TeamDisbandRiskReason[] = [];
  const activeWorkflowIds: string[] = [];
  const pendingContinuationIds: string[] = [];
  const affectedMembers: TeamDisbandMemberRisk[] = [];

  for (const run of ctx.workflowRuns) {
    if (isWorkflowRunTerminal(run)) continue;
    if (
      run.steps.some((s) => s.linkedTeamId === team.id) &&
      !activeWorkflowIds.includes(run.id)
    ) {
      activeWorkflowIds.push(run.id);
    }
  }

  const teamTriggerKey = `team:${team.id}`;
  for (const cont of ctx.pendingContinuations) {
    if (
      cont.triggerIds.includes(teamTriggerKey) &&
      !pendingContinuationIds.includes(cont.id)
    ) {
      pendingContinuationIds.push(cont.id);
    }
  }

  let anyNonTerminalMember = false;
  let anyStoppedOrErrorMember = false;

  for (const member of members) {
    const hasPendingApproval = Boolean(
      ctx.pendingApprovals?.some((a) => a.taskId === member.id)
    );
    if (
      isTaskRunning(member) ||
      isTaskWaitingInput(member) ||
      isTaskStandby(member) ||
      hasPendingApproval
    ) {
      anyNonTerminalMember = true;
    }
    if (isTaskStoppedOrError(member)) {
      anyStoppedOrErrorMember = true;
    }

    const mp = assessTaskArchiveSafety(member, ctx);
    for (const wfId of mp.activeWorkflowIds) {
      if (!activeWorkflowIds.includes(wfId)) {
        activeWorkflowIds.push(wfId);
      }
    }
    for (const contId of mp.pendingContinuationIds) {
      if (!pendingContinuationIds.includes(contId)) {
        pendingContinuationIds.push(contId);
      }
    }

    if (mp.reasons.length > 0) {
      for (const r of mp.reasons) {
        switch (r) {
          case "active_workflow":
            pushUniqueTeamReason(reasons, "active_workflow");
            break;
          case "pending_continuation":
            pushUniqueTeamReason(reasons, "pending_continuation");
            break;
          case "running_or_queued":
            pushUniqueTeamReason(reasons, "active_members");
            break;
          case "waiting_input":
            pushUniqueTeamReason(reasons, "waiting_input_members");
            break;
          case "standby":
            pushUniqueTeamReason(reasons, "standby_members");
            break;
          case "unmerged_worktree":
            pushUniqueTeamReason(reasons, "unmerged_worktree");
            break;
          case "open_pr":
            pushUniqueTeamReason(reasons, "open_pr");
            break;
          case "unreviewed_changes":
            pushUniqueTeamReason(reasons, "unreviewed_changes");
            break;
        }
      }
      affectedMembers.push({
        taskId: member.id,
        memberName: member.memberName?.trim() || member.title,
        status: member.status,
        branchName: member.branchName,
        prUrl: member.prUrl,
        reasons: mp.reasons,
      });
    }
  }

  if (activeWorkflowIds.length > 0) {
    pushUniqueTeamReason(reasons, "active_workflow");
  }
  if (pendingContinuationIds.length > 0) {
    pushUniqueTeamReason(reasons, "pending_continuation");
  }

  const hasHardProtection = reasons.some(isTeamRiskReasonHardProtected);
  const hasDeliveryPending = reasons.some(isTeamRiskReasonDeliveryPending);

  let closureStage: TeamClosureStage;
  if (activeWorkflowIds.length > 0 || pendingContinuationIds.length > 0) {
    closureStage = "orchestration_active";
  } else if (anyNonTerminalMember) {
    closureStage = "in_progress";
  } else if (isTeamPaused(team) || anyStoppedOrErrorMember) {
    closureStage = "needs_attention";
  } else if (hasDeliveryPending) {
    closureStage = "pending_acceptance";
  } else if (isTeamCompleted(team)) {
    closureStage = "closed";
  } else {
    closureStage = "in_progress";
  }

  const riskLevel: ArchiveRiskLevel = hasHardProtection
    ? "protected"
    : hasDeliveryPending
    ? "high_risk"
    : "safe";

  return {
    teamId: team.id,
    teamTitle: team.title,
    status: team.status,
    closureStage,
    riskLevel,
    safeForBatchCleanup: isTeamCompleted(team) && riskLevel === "safe",
    requiresHighRiskConfirmation: riskLevel !== "safe",
    reasons,
    activeWorkflowIds,
    pendingContinuationIds,
    affectedMembers,
    detail: "",
  };
}

export interface BatchDisbandTeamsPartition {
  safeToDisband: TeamDetail[];
  protectedSkipped: Array<{
    detail: TeamDetail;
    preflight: TeamDisbandPreflight;
  }>;
  unmergedSkipped: Array<{
    detail: TeamDetail;
    preflight: TeamDisbandPreflight;
  }>;
}

/**
 * Partitions completed teams for batch cleanup into safe-to-disband vs
 * protected (active workflow / continuation_goal / active/waiting/standby members)
 * vs unmerged/pending-acceptance (`high_risk`).
 */
export function partitionBatchDisbandTeams(
  candidates: TeamDetail[],
  ctx: ClosureSafetyContext
): BatchDisbandTeamsPartition {
  const safeToDisband: TeamDetail[] = [];
  const protectedSkipped: Array<{
    detail: TeamDetail;
    preflight: TeamDisbandPreflight;
  }> = [];
  const unmergedSkipped: Array<{
    detail: TeamDetail;
    preflight: TeamDisbandPreflight;
  }> = [];

  for (const detail of candidates) {
    if (isTeamDisbanded(detail)) continue;
    const preflight = assessTeamDisbandSafety(detail, ctx);
    if (preflight.safeForBatchCleanup) {
      safeToDisband.push(detail);
    } else if (
      preflight.riskLevel === "protected" ||
      !isTeamCompleted(detail)
    ) {
      protectedSkipped.push({ detail, preflight });
    } else {
      unmergedSkipped.push({ detail, preflight });
    }
  }

  return { safeToDisband, protectedSkipped, unmergedSkipped };
}

export type ClosureBadgeTone = "violet" | "amber" | "sky" | "emerald";

export interface ClosureDisplayBadge {
  key:
    | "safeToArchive"
    | "activeWorkflow"
    | "pendingContinuation"
    | "unmergedWorktree"
    | "openPr"
    | "pendingAcceptance";
  tone: ClosureBadgeTone;
}

/**
 * True when a task is settled (`closed`), risk-free (`safe`), and eligible for
 * immediate 1-click safe archival without confirmation.
 */
export function isTaskSafeToArchive(
  preflight: Pick<
    TaskArchivePreflight,
    "closureStage" | "riskLevel" | "safeForBatchArchive"
  >
): boolean {
  return (
    preflight.closureStage === "closed" &&
    preflight.riskLevel === "safe" &&
    preflight.safeForBatchArchive
  );
}

/**
 * Computes the orthogonal business-closure badge to display on a task row/card/header:
 * - Completed & settled without active planning or unmerged changes -> `"safeToArchive"` (emerald)
 * - Active workflow / pending continuation -> violet protection badge
 * - Unmerged worktree / open PR / unreviewed changes -> amber/sky warning badge
 */
export function getTaskClosureDisplayBadge(
  preflight: Pick<
    TaskArchivePreflight,
    "closureStage" | "riskLevel" | "safeForBatchArchive" | "reasons" | "status"
  >
): ClosureDisplayBadge | null {
  if (preflight.closureStage === "orchestration_active") {
    if (preflight.reasons.includes("active_workflow")) {
      return { key: "activeWorkflow", tone: "violet" };
    }
    if (preflight.reasons.includes("pending_continuation")) {
      return { key: "pendingContinuation", tone: "violet" };
    }
  }
  if (
    preflight.closureStage === "pending_acceptance" ||
    preflight.closureStage === "needs_attention"
  ) {
    if (preflight.reasons.includes("open_pr")) {
      return { key: "openPr", tone: "sky" };
    }
    if (preflight.reasons.includes("unmerged_worktree")) {
      return { key: "unmergedWorktree", tone: "amber" };
    }
    if (preflight.reasons.includes("unreviewed_changes")) {
      return { key: "pendingAcceptance", tone: "amber" };
    }
  }
  if (isTaskSafeToArchive(preflight)) {
    return { key: "safeToArchive", tone: "emerald" };
  }
  return null;
}

/**
 * Computes the orthogonal business-closure badge for a collaboration team whose
 * execution settled (`completed`) or paused (`needs_attention`), yet still carries
 * active planning or unmerged deliverables.
 */
export function getTeamClosureDisplayBadge(
  preflight: Pick<
    TeamDisbandPreflight,
    "closureStage" | "reasons" | "status"
  >
): ClosureDisplayBadge | null {
  if (preflight.closureStage === "orchestration_active") {
    if (preflight.reasons.includes("active_workflow")) {
      return { key: "activeWorkflow", tone: "violet" };
    }
    if (preflight.reasons.includes("pending_continuation")) {
      return { key: "pendingContinuation", tone: "violet" };
    }
  }
  if (
    preflight.closureStage === "pending_acceptance" ||
    preflight.closureStage === "needs_attention"
  ) {
    if (preflight.reasons.includes("open_pr")) {
      return { key: "openPr", tone: "sky" };
    }
    if (preflight.reasons.includes("unmerged_worktree")) {
      return { key: "unmergedWorktree", tone: "amber" };
    }
    if (preflight.reasons.includes("unreviewed_changes")) {
      return { key: "pendingAcceptance", tone: "amber" };
    }
  }
  return null;
}
