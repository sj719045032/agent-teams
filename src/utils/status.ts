import type {
  BacklogItem,
  BacklogStatus as BacklogStatusType,
  CiStatus as CiStatusType,
  MasterTraceStep,
  MasterTraceStepStatus as MasterTraceStepStatusType,
  NativeSubAgentStatus as NativeSubAgentStatusType,
  Task,
  TaskCiState,
  TaskStatus as TaskStatusType,
  Team,
  TeamDetail,
  TeamStatus as TeamStatusType,
  WorkflowRun,
  WorkflowRunStatus as WorkflowRunStatusType,
  WorkflowStep,
  WorkflowStepStatus as WorkflowStepStatusType,
} from "../types";

/**
 * Single Source of Truth for frontend domain lifecycle status enums & predicates
 * (`AGENTS.md §1.2`).
 *
 * All frontend components and store selectors MUST use these typed enum constants
 * and semantic predicate helpers instead of raw string literals (`status === "..."`).
 */

// ---------------------------------------------------------------------------
// TaskStatus
// ---------------------------------------------------------------------------

export const TaskStatus = {
  Queued: "queued",
  Standby: "standby",
  Running: "running",
  WaitingInput: "waiting_input",
  Done: "done",
  Error: "error",
  Stopped: "stopped",
  Archived: "archived",
} as const satisfies Record<string, TaskStatusType>;

export type TaskStatus = (typeof TaskStatus)[keyof typeof TaskStatus];

type TaskStatusInput = TaskStatusType | Pick<Task, "status">;

function readTaskStatus(input: TaskStatusInput): TaskStatusType {
  return typeof input === "string" ? input : input.status;
}

export function isTaskQueued(input: TaskStatusInput): boolean {
  return readTaskStatus(input) === TaskStatus.Queued;
}

export function isTaskStandby(input: TaskStatusInput): boolean {
  return readTaskStatus(input) === TaskStatus.Standby;
}

/** True when a task is actively queued or running in a worker. */
export function isTaskRunning(input: TaskStatusInput): boolean {
  const s = readTaskStatus(input);
  return s === TaskStatus.Running || s === TaskStatus.Queued;
}

/** True when a task is strictly in the `running` state (excludes `queued`). */
export function isTaskExecuting(input: TaskStatusInput): boolean {
  return readTaskStatus(input) === TaskStatus.Running;
}

export function isTaskWaitingInput(input: TaskStatusInput): boolean {
  return readTaskStatus(input) === TaskStatus.WaitingInput;
}

export function isTaskDone(input: TaskStatusInput): boolean {
  return readTaskStatus(input) === TaskStatus.Done;
}

export function isTaskError(input: TaskStatusInput): boolean {
  return readTaskStatus(input) === TaskStatus.Error;
}

export function isTaskStopped(input: TaskStatusInput): boolean {
  return readTaskStatus(input) === TaskStatus.Stopped;
}

export function isTaskArchived(input: TaskStatusInput): boolean {
  return readTaskStatus(input) === TaskStatus.Archived;
}

export function isTaskUnarchived(input: TaskStatusInput): boolean {
  return readTaskStatus(input) !== TaskStatus.Archived;
}

/** Mirrors Rust `TaskStatus::is_live()` (`queued | running | waiting_input`). */
export function isTaskLive(input: TaskStatusInput): boolean {
  const s = readTaskStatus(input);
  return (
    s === TaskStatus.Queued ||
    s === TaskStatus.Running ||
    s === TaskStatus.WaitingInput
  );
}

/** True when a task is occupying active project execution (`running | waiting_input`). */
export function isTaskActiveExecution(input: TaskStatusInput): boolean {
  const s = readTaskStatus(input);
  return s === TaskStatus.Running || s === TaskStatus.WaitingInput;
}

/** True when a task requires user attention (`waiting_input | error`). */
export function isTaskNeedsAttention(input: TaskStatusInput): boolean {
  const s = readTaskStatus(input);
  return s === TaskStatus.WaitingInput || s === TaskStatus.Error;
}

export function isTaskStoppedOrError(input: TaskStatusInput): boolean {
  const s = readTaskStatus(input);
  return s === TaskStatus.Stopped || s === TaskStatus.Error;
}

export function isTaskResumableMember(input: TaskStatusInput): boolean {
  const s = readTaskStatus(input);
  return (
    s === TaskStatus.Stopped ||
    s === TaskStatus.Error ||
    s === TaskStatus.Standby
  );
}

/** Mirrors Rust `TaskStatus::is_completed_or_archived()` (`done | archived`). */
export function isTaskCompletedOrArchived(input: TaskStatusInput): boolean {
  const s = readTaskStatus(input);
  return s === TaskStatus.Done || s === TaskStatus.Archived;
}

export function isTaskUrgentOrDone(input: TaskStatusInput): boolean {
  const s = readTaskStatus(input);
  return (
    s === TaskStatus.WaitingInput ||
    s === TaskStatus.Error ||
    s === TaskStatus.Done
  );
}

export interface TaskStatusFlags {
  isRunning: boolean;
  isStandby: boolean;
  isWaiting: boolean;
  isError: boolean;
  isDone: boolean;
  isStopped: boolean;
  isArchived: boolean;
}

export function getTaskStatusFlags(input: TaskStatusInput): TaskStatusFlags {
  const s = readTaskStatus(input);
  return {
    isRunning: s === TaskStatus.Running || s === TaskStatus.Queued,
    isStandby: s === TaskStatus.Standby,
    isWaiting: s === TaskStatus.WaitingInput,
    isError: s === TaskStatus.Error,
    isDone: s === TaskStatus.Done,
    isStopped: s === TaskStatus.Stopped,
    isArchived: s === TaskStatus.Archived,
  };
}

/**
 * Canonical UI sort priority for tasks (attention-first):
 * `waiting_input (0) < error (1) < running/queued (2) < stopped (3) < done (4) < standby/archived (5)`.
 */
export function getTaskSortRank(input: TaskStatusInput): number {
  switch (readTaskStatus(input)) {
    case TaskStatus.WaitingInput:
      return 0;
    case TaskStatus.Error:
      return 1;
    case TaskStatus.Running:
    case TaskStatus.Queued:
      return 2;
    case TaskStatus.Stopped:
      return 3;
    case TaskStatus.Done:
      return 4;
    case TaskStatus.Standby:
    case TaskStatus.Archived:
      return 5;
  }
}

// ---------------------------------------------------------------------------
// TeamStatus
// ---------------------------------------------------------------------------

export const TeamStatus = {
  Active: "active",
  Paused: "paused",
  Completed: "completed",
  Disbanded: "disbanded",
} as const satisfies Record<string, TeamStatusType>;

export type TeamStatus = (typeof TeamStatus)[keyof typeof TeamStatus];

type TeamStatusInput =
  | TeamStatusType
  | Pick<Team, "status">
  | Pick<TeamDetail, "team">;

function readTeamStatus(input: TeamStatusInput): TeamStatusType {
  if (typeof input === "string") return input;
  return "team" in input ? input.team.status : input.status;
}

export function isTeamActive(input: TeamStatusInput): boolean {
  return readTeamStatus(input) === TeamStatus.Active;
}

export function isTeamPaused(input: TeamStatusInput): boolean {
  return readTeamStatus(input) === TeamStatus.Paused;
}

export function isTeamCompleted(input: TeamStatusInput): boolean {
  return readTeamStatus(input) === TeamStatus.Completed;
}

export function isTeamDisbanded(input: TeamStatusInput): boolean {
  return readTeamStatus(input) === TeamStatus.Disbanded;
}

export function isTeamNotDisbanded(input: TeamStatusInput): boolean {
  return readTeamStatus(input) !== TeamStatus.Disbanded;
}

/** Mirrors Rust `TeamStatus::is_terminal()` (`completed | disbanded`). */
export function isTeamTerminal(input: TeamStatusInput): boolean {
  const s = readTeamStatus(input);
  return s === TeamStatus.Completed || s === TeamStatus.Disbanded;
}

/**
 * Canonical UI sort priority for teams:
 * `paused (0) < running (1) < active (2) < completed (3) < disbanded (4)`.
 */
export function getTeamSortRank(
  detail: Pick<TeamDetail, "team" | "members">
): number {
  if (isTeamPaused(detail)) return 0;
  if (!isTeamDisbanded(detail) && detail.members.some(isTaskRunning)) {
    return 1;
  }
  if (isTeamActive(detail)) return 2;
  if (isTeamCompleted(detail)) return 3;
  return 4;
}

// ---------------------------------------------------------------------------
// WorkflowRunStatus & WorkflowStepStatus
// ---------------------------------------------------------------------------

export const WorkflowRunStatus = {
  Running: "running",
  Verifying: "verifying",
  AwaitingGate: "awaiting_gate",
  Delivering: "delivering",
  Paused: "paused",
  Completed: "completed",
  Cancelled: "cancelled",
} as const satisfies Record<string, WorkflowRunStatusType>;

export type WorkflowRunStatus =
  (typeof WorkflowRunStatus)[keyof typeof WorkflowRunStatus];

type WorkflowRunStatusInput =
  | WorkflowRunStatusType
  | Pick<WorkflowRun, "status">;

function readWorkflowRunStatus(
  input: WorkflowRunStatusInput
): WorkflowRunStatusType {
  return typeof input === "string" ? input : input.status;
}

/** Mirrors Rust `WorkflowRunStatus::is_active()` (`running | verifying | delivering`). */
export function isWorkflowRunActive(input: WorkflowRunStatusInput): boolean {
  const s = readWorkflowRunStatus(input);
  return (
    s === WorkflowRunStatus.Running ||
    s === WorkflowRunStatus.Verifying ||
    s === WorkflowRunStatus.Delivering
  );
}

/** Mirrors Rust `WorkflowRunStatus::is_terminal()` (`completed | cancelled`). */
export function isWorkflowRunTerminal(input: WorkflowRunStatusInput): boolean {
  const s = readWorkflowRunStatus(input);
  return (
    s === WorkflowRunStatus.Completed || s === WorkflowRunStatus.Cancelled
  );
}

export function isWorkflowRunPaused(input: WorkflowRunStatusInput): boolean {
  return readWorkflowRunStatus(input) === WorkflowRunStatus.Paused;
}

export function isWorkflowRunAwaitingGate(
  input: WorkflowRunStatusInput
): boolean {
  return readWorkflowRunStatus(input) === WorkflowRunStatus.AwaitingGate;
}

export const WorkflowStepStatus = {
  Pending: "pending",
  Running: "running",
  Passed: "passed",
  Failed: "failed",
  AwaitingGate: "awaiting_gate",
  Skipped: "skipped",
  Cancelled: "cancelled",
} as const satisfies Record<string, WorkflowStepStatusType>;

export type WorkflowStepStatus =
  (typeof WorkflowStepStatus)[keyof typeof WorkflowStepStatus];

type WorkflowStepStatusInput =
  | WorkflowStepStatusType
  | string
  | Pick<WorkflowStep, "status">
  | { status: string };

function readWorkflowStepStatus(input: WorkflowStepStatusInput): string {
  return typeof input === "string" ? input : input.status;
}

export function isWorkflowStepFailed(input: WorkflowStepStatusInput): boolean {
  return readWorkflowStepStatus(input) === WorkflowStepStatus.Failed;
}

export function isWorkflowStepPassed(input: WorkflowStepStatusInput): boolean {
  return readWorkflowStepStatus(input) === WorkflowStepStatus.Passed;
}

export function isWorkflowStepRunning(input: WorkflowStepStatusInput): boolean {
  return readWorkflowStepStatus(input) === WorkflowStepStatus.Running;
}

export function isWorkflowStepAwaitingGate(
  input: WorkflowStepStatusInput
): boolean {
  return readWorkflowStepStatus(input) === WorkflowStepStatus.AwaitingGate;
}

// ---------------------------------------------------------------------------
// BacklogStatus
// ---------------------------------------------------------------------------

export const BacklogStatus = {
  Pending: "pending",
  InProgress: "in_progress",
  Blocked: "blocked",
  Done: "done",
  Cancelled: "cancelled",
} as const satisfies Record<string, BacklogStatusType>;

export type BacklogStatus = (typeof BacklogStatus)[keyof typeof BacklogStatus];

type BacklogStatusInput = BacklogStatusType | Pick<BacklogItem, "status">;

function readBacklogStatus(input: BacklogStatusInput): BacklogStatusType {
  return typeof input === "string" ? input : input.status;
}

/** Mirrors Rust `BacklogStatus::is_open()` (`pending | in_progress | blocked`). */
export function isBacklogStatusOpen(input: BacklogStatusInput): boolean {
  const s = readBacklogStatus(input);
  return (
    s === BacklogStatus.Pending ||
    s === BacklogStatus.InProgress ||
    s === BacklogStatus.Blocked
  );
}

/** Mirrors Rust `BacklogStatus::is_terminal()` (`done | cancelled`). */
export function isBacklogStatusTerminal(input: BacklogStatusInput): boolean {
  const s = readBacklogStatus(input);
  return s === BacklogStatus.Done || s === BacklogStatus.Cancelled;
}

export function isBacklogStatusCancelled(input: BacklogStatusInput): boolean {
  return readBacklogStatus(input) === BacklogStatus.Cancelled;
}

// ---------------------------------------------------------------------------
// MasterTraceStepStatus & NativeSubAgentStatus
// ---------------------------------------------------------------------------

export const MasterTraceStepStatus = {
  Running: "running",
  Done: "done",
  Error: "error",
} as const satisfies Record<string, MasterTraceStepStatusType>;

export type MasterTraceStepStatus =
  (typeof MasterTraceStepStatus)[keyof typeof MasterTraceStepStatus];

type MasterTraceStepStatusInput =
  | MasterTraceStepStatusType
  | string
  | Pick<MasterTraceStep, "status">;

function readMasterTraceStepStatus(input: MasterTraceStepStatusInput): string {
  return typeof input === "string" ? input : input.status;
}

export function isMasterTraceStepRunning(
  input: MasterTraceStepStatusInput
): boolean {
  return readMasterTraceStepStatus(input) === MasterTraceStepStatus.Running;
}

export function isMasterTraceStepDone(
  input: MasterTraceStepStatusInput
): boolean {
  return readMasterTraceStepStatus(input) === MasterTraceStepStatus.Done;
}

export function isMasterTraceStepError(
  input: MasterTraceStepStatusInput
): boolean {
  return readMasterTraceStepStatus(input) === MasterTraceStepStatus.Error;
}

export const NativeSubAgentStatus = {
  Running: "running",
  Waiting: "waiting",
  Completed: "completed",
  Stopped: "stopped",
} as const;

export type NativeSubAgentStatus = NativeSubAgentStatusType;

// ---------------------------------------------------------------------------
// CiStatus
// ---------------------------------------------------------------------------

export const CiStatus = {
  Pending: "pending",
  Passing: "passing",
  Failing: "failing",
  Unknown: "unknown",
} as const satisfies Record<string, CiStatusType>;

export type CiStatus = (typeof CiStatus)[keyof typeof CiStatus];

type CiStatusInput = CiStatusType | Pick<TaskCiState, "status">;

function readCiStatus(input: CiStatusInput): CiStatusType {
  return typeof input === "string" ? input : input.status;
}

export function isCiPassing(input: CiStatusInput): boolean {
  return readCiStatus(input) === CiStatus.Passing;
}

export function isCiPending(input: CiStatusInput): boolean {
  return readCiStatus(input) === CiStatus.Pending;
}

export function isCiFailing(input: CiStatusInput): boolean {
  return readCiStatus(input) === CiStatus.Failing;
}

export function isCiUnknown(input: CiStatusInput): boolean {
  return readCiStatus(input) === CiStatus.Unknown;
}
