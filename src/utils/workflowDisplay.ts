import type { WorkflowStepKind } from "../types";
import { WorkflowRunStatus } from "./status";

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
