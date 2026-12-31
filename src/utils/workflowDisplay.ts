import type { Task, TeamDetail, WorkflowStep, WorkflowStepKind } from "../types";
import { WorkflowRunStatus } from "./status";

export type WorkflowStepNavigationTarget =
  | { kind: "team"; teamId: string; title?: string }
  | { kind: "task"; taskId: string; title?: string };

export interface WorkflowStepTargetLookup {
  taskById?: ReadonlyMap<string, Pick<Task, "id" | "title" | "teamId">>;
  teamById?: ReadonlyMap<string, Pick<TeamDetail, "team">>;
  fallbackByStepId?: ReadonlyMap<string, WorkflowStepNavigationTarget>;
}

/**
 * Resolves the clickable navigation target (Team drawer or Task drawer) for a `WorkflowStep`.
 *
 * Priority:
 * 1. Explicit `step.linkedTeamId` (when `onOpenTeamBoard` handler is available).
 * 2. Explicit `step.linkedTaskId` (when `onInspectTask` handler is available; falls back to
 *    the task's owning team if only `onOpenTeamBoard` is wired).
 * 3. Store-derived `fallbackByStepId` (covers the narrow window where a live `task-updated`
 *    event carrying `workflowStepId` arrives ahead of `workflow-run-updated`).
 */
export function resolveWorkflowStepTarget(
  step: Pick<WorkflowStep, "id" | "linkedTaskId" | "linkedTeamId">,
  options: {
    hasTeamHandler: boolean;
    hasTaskHandler: boolean;
    lookup?: WorkflowStepTargetLookup;
  }
): WorkflowStepNavigationTarget | null {
  const teamId = step.linkedTeamId?.trim() || "";
  const taskId = step.linkedTaskId?.trim() || "";
  const lookup = options.lookup;

  if (teamId && options.hasTeamHandler) {
    const title = lookup?.teamById?.get(teamId)?.team.title?.trim() || undefined;
    return { kind: "team", teamId, title };
  }

  if (taskId) {
    const task = lookup?.taskById?.get(taskId);
    const taskTeamId = task?.teamId?.trim() || "";
    if (taskTeamId && options.hasTeamHandler && !options.hasTaskHandler) {
      const title =
        lookup?.teamById?.get(taskTeamId)?.team.title?.trim() || undefined;
      return { kind: "team", teamId: taskTeamId, title };
    }
    if (options.hasTaskHandler) {
      const title = task?.title?.trim() || undefined;
      return { kind: "task", taskId, title };
    }
  }

  const fallback = lookup?.fallbackByStepId?.get(step.id);
  if (fallback) {
    if (fallback.kind === "team" && options.hasTeamHandler) {
      const title =
        fallback.title ??
        lookup?.teamById?.get(fallback.teamId)?.team.title?.trim() ??
        undefined;
      return { kind: "team", teamId: fallback.teamId, title };
    }
    if (fallback.kind === "task" && options.hasTaskHandler) {
      const title =
        fallback.title ??
        lookup?.taskById?.get(fallback.taskId)?.title?.trim() ??
        undefined;
      return { kind: "task", taskId: fallback.taskId, title };
    }
  }

  return null;
}

/**
 * Executes step click navigation using the resolved target (team board or task drawer).
 * Returns `true` when navigation was dispatched, `false` when the step has no clickable target.
 */
export function dispatchWorkflowStepNavigation(
  target: WorkflowStepNavigationTarget | null,
  handlers: {
    onInspectTask?: (taskId: string) => void;
    onOpenTeamBoard?: (teamId: string) => void;
  }
): boolean {
  if (!target) return false;
  if (target.kind === "team" && handlers.onOpenTeamBoard) {
    handlers.onOpenTeamBoard(target.teamId);
    return true;
  }
  if (target.kind === "task" && handlers.onInspectTask) {
    handlers.onInspectTask(target.taskId);
    return true;
  }
  return false;
}

/**
 * Shared i18n label key helpers for workflow runs and steps
 * (Single Source of Truth across `WorkflowRunCard`, `TopBarWorkflowsPopover`, and `WorkflowWidget` — `AGENTS.md` §1.9).
 */
export function getWorkflowRunStatusKey(status: WorkflowRunStatus) {
  switch (status) {
    case WorkflowRunStatus.Running:
      return "widgets.workflow.statusRunning" as const;
    case WorkflowRunStatus.Verifying:
      return "widgets.workflow.statusVerifying" as const;
    case WorkflowRunStatus.AwaitingGate:
      return "widgets.workflow.statusAwaitingGate" as const;
    case WorkflowRunStatus.Delivering:
      return "widgets.workflow.statusDelivering" as const;
    case WorkflowRunStatus.Paused:
      return "widgets.workflow.statusPaused" as const;
    case WorkflowRunStatus.Completed:
      return "widgets.workflow.statusCompleted" as const;
    case WorkflowRunStatus.Cancelled:
      return "widgets.workflow.statusCancelled" as const;
  }
}

export function getWorkflowStepKindKey(kind: WorkflowStepKind) {
  switch (kind) {
    case "research":
      return "widgets.workflow.stepKindResearch" as const;
    case "implement":
      return "widgets.workflow.stepKindImplement" as const;
    case "team_review":
      return "widgets.workflow.stepKindTeamReview" as const;
    case "verify_gate":
      return "widgets.workflow.stepKindVerifyGate" as const;
    case "deliver":
      return "widgets.workflow.stepKindDeliver" as const;
    case "release_checkpoint":
      return "widgets.workflow.stepKindReleaseCheckpoint" as const;
  }
}
