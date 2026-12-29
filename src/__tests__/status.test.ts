/// <reference types="vite/client" />
import { describe, expect, it } from "vitest";
import {
  BacklogStatus,
  MasterTraceStepStatus,
  NativeSubAgentStatus,
  TaskStatus,
  TeamStatus,
  WorkflowRunStatus,
  WorkflowStepStatus,
  getTaskSortRank,
  getTaskStatusFlags,
  getTeamSortRank,
  isBacklogStatusCancelled,
  isBacklogStatusOpen,
  isBacklogStatusTerminal,
  isMasterTraceStepDone,
  isMasterTraceStepError,
  isMasterTraceStepRunning,
  isTaskActiveExecution,
  isTaskArchived,
  isTaskCompletedOrArchived,
  isTaskDone,
  isTaskError,
  isTaskExecuting,
  isTaskLive,
  isTaskNeedsAttention,
  isTaskQueued,
  isTaskResumableMember,
  isTaskRunning,
  isTaskStandby,
  isTaskStopped,
  isTaskStoppedOrError,
  isTaskUnarchived,
  isTaskUrgentOrDone,
  isTaskWaitingInput,
  isTeamActive,
  isTeamCompleted,
  isTeamDisbanded,
  isTeamNotDisbanded,
  isTeamPaused,
  isTeamTerminal,
  isWorkflowRunActive,
  isWorkflowRunAwaitingGate,
  isWorkflowRunPaused,
  isWorkflowRunTerminal,
  isWorkflowStepAwaitingGate,
  isWorkflowStepFailed,
  isWorkflowStepPassed,
  isWorkflowStepRunning,
} from "../utils/status";
import type { Task, TeamDetail } from "../types";

const ALL_TASK_STATUSES: TaskStatus[] = [
  TaskStatus.Queued,
  TaskStatus.Standby,
  TaskStatus.Running,
  TaskStatus.WaitingInput,
  TaskStatus.Done,
  TaskStatus.Error,
  TaskStatus.Stopped,
  TaskStatus.Archived,
];

const ALL_TEAM_STATUSES: TeamStatus[] = [
  TeamStatus.Active,
  TeamStatus.Paused,
  TeamStatus.Completed,
  TeamStatus.Disbanded,
];

const ALL_WORKFLOW_RUN_STATUSES: WorkflowRunStatus[] = [
  WorkflowRunStatus.Running,
  WorkflowRunStatus.Verifying,
  WorkflowRunStatus.AwaitingGate,
  WorkflowRunStatus.Delivering,
  WorkflowRunStatus.Paused,
  WorkflowRunStatus.Completed,
  WorkflowRunStatus.Cancelled,
];

const ALL_WORKFLOW_STEP_STATUSES: WorkflowStepStatus[] = [
  WorkflowStepStatus.Pending,
  WorkflowStepStatus.Running,
  WorkflowStepStatus.Passed,
  WorkflowStepStatus.Failed,
  WorkflowStepStatus.AwaitingGate,
  WorkflowStepStatus.Skipped,
  WorkflowStepStatus.Cancelled,
];

const ALL_BACKLOG_STATUSES: BacklogStatus[] = [
  BacklogStatus.Pending,
  BacklogStatus.InProgress,
  BacklogStatus.Blocked,
  BacklogStatus.Done,
  BacklogStatus.Cancelled,
];

function makeTeamStub(
  status: TeamStatus,
  memberStatuses: TaskStatus[] = []
): Pick<TeamDetail, "team" | "members"> {
  return {
    team: {
      id: "team-1",
      title: "Team",
      goal: "Goal",
      status,
      maxHandoffRounds: 8,
      handoffRoundsUsed: 0,
      createdAt: 1,
      updatedAt: 1,
    },
    members: memberStatuses.map(
      (s, i) => ({ id: `m-${i}`, status: s }) as Task
    ),
  };
}

describe("domain status enums & predicates", () => {
  describe("TaskStatus", () => {
    it("evaluates exact and composite predicates consistently for values and objects", () => {
      expect(ALL_TASK_STATUSES.filter(isTaskQueued)).toEqual([
        TaskStatus.Queued,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskStandby)).toEqual([
        TaskStatus.Standby,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskRunning)).toEqual([
        TaskStatus.Queued,
        TaskStatus.Running,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskExecuting)).toEqual([
        TaskStatus.Running,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskWaitingInput)).toEqual([
        TaskStatus.WaitingInput,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskDone)).toEqual([TaskStatus.Done]);
      expect(ALL_TASK_STATUSES.filter(isTaskError)).toEqual([TaskStatus.Error]);
      expect(ALL_TASK_STATUSES.filter(isTaskStopped)).toEqual([
        TaskStatus.Stopped,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskArchived)).toEqual([
        TaskStatus.Archived,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskUnarchived)).toHaveLength(7);

      expect(ALL_TASK_STATUSES.filter(isTaskLive)).toEqual([
        TaskStatus.Queued,
        TaskStatus.Running,
        TaskStatus.WaitingInput,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskActiveExecution)).toEqual([
        TaskStatus.Running,
        TaskStatus.WaitingInput,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskNeedsAttention)).toEqual([
        TaskStatus.WaitingInput,
        TaskStatus.Error,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskStoppedOrError)).toEqual([
        TaskStatus.Error,
        TaskStatus.Stopped,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskResumableMember)).toEqual([
        TaskStatus.Standby,
        TaskStatus.Error,
        TaskStatus.Stopped,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskCompletedOrArchived)).toEqual([
        TaskStatus.Done,
        TaskStatus.Archived,
      ]);
      expect(ALL_TASK_STATUSES.filter(isTaskUrgentOrDone)).toEqual([
        TaskStatus.WaitingInput,
        TaskStatus.Done,
        TaskStatus.Error,
      ]);

      // Accepts task-shaped objects identically
      expect(isTaskRunning({ status: TaskStatus.Queued })).toBe(true);
      expect(isTaskDone({ status: TaskStatus.Done })).toBe(true);
      expect(isTaskArchived({ status: TaskStatus.Archived })).toBe(true);
    });

    it("computes mutually consistent task status flags", () => {
      expect(getTaskStatusFlags(TaskStatus.Queued)).toEqual({
        isRunning: true,
        isStandby: false,
        isWaiting: false,
        isError: false,
        isDone: false,
        isStopped: false,
        isArchived: false,
      });
      expect(getTaskStatusFlags({ status: TaskStatus.Standby })).toEqual({
        isRunning: false,
        isStandby: true,
        isWaiting: false,
        isError: false,
        isDone: false,
        isStopped: false,
        isArchived: false,
      });
    });

    it("ranks tasks in attention-first canonical order", () => {
      expect(getTaskSortRank(TaskStatus.WaitingInput)).toBe(0);
      expect(getTaskSortRank(TaskStatus.Error)).toBe(1);
      expect(getTaskSortRank(TaskStatus.Running)).toBe(2);
      expect(getTaskSortRank(TaskStatus.Queued)).toBe(2);
      expect(getTaskSortRank(TaskStatus.Stopped)).toBe(3);
      expect(getTaskSortRank(TaskStatus.Done)).toBe(4);
      expect(getTaskSortRank(TaskStatus.Standby)).toBe(5);
      expect(getTaskSortRank(TaskStatus.Archived)).toBe(5);
    });
  });

  describe("TeamStatus", () => {
    it("evaluates team status predicates for values, Team, and TeamDetail", () => {
      expect(ALL_TEAM_STATUSES.filter(isTeamActive)).toEqual([
        TeamStatus.Active,
      ]);
      expect(ALL_TEAM_STATUSES.filter(isTeamPaused)).toEqual([
        TeamStatus.Paused,
      ]);
      expect(ALL_TEAM_STATUSES.filter(isTeamCompleted)).toEqual([
        TeamStatus.Completed,
      ]);
      expect(ALL_TEAM_STATUSES.filter(isTeamDisbanded)).toEqual([
        TeamStatus.Disbanded,
      ]);
      expect(ALL_TEAM_STATUSES.filter(isTeamNotDisbanded)).toEqual([
        TeamStatus.Active,
        TeamStatus.Paused,
        TeamStatus.Completed,
      ]);
      expect(ALL_TEAM_STATUSES.filter(isTeamTerminal)).toEqual([
        TeamStatus.Completed,
        TeamStatus.Disbanded,
      ]);

      const pausedDetail = makeTeamStub(TeamStatus.Paused);
      expect(isTeamPaused(pausedDetail)).toBe(true);
      expect(isTeamPaused(pausedDetail.team)).toBe(true);
      expect(isTeamNotDisbanded(pausedDetail)).toBe(true);
    });

    it("ranks teams with paused first and disbanded last even with stale member states", () => {
      expect(getTeamSortRank(makeTeamStub(TeamStatus.Paused))).toBe(0);
      expect(
        getTeamSortRank(makeTeamStub(TeamStatus.Active, [TaskStatus.Running]))
      ).toBe(1);
      expect(
        getTeamSortRank(makeTeamStub(TeamStatus.Active, [TaskStatus.Standby]))
      ).toBe(2);
      expect(
        getTeamSortRank(makeTeamStub(TeamStatus.Completed, [TaskStatus.Done]))
      ).toBe(3);
      expect(
        getTeamSortRank(
          makeTeamStub(TeamStatus.Disbanded, [TaskStatus.Running])
        )
      ).toBe(4);
    });
  });

  describe("WorkflowRunStatus & WorkflowStepStatus", () => {
    it("matches backend active/terminal workflow semantics", () => {
      expect(ALL_WORKFLOW_RUN_STATUSES.filter(isWorkflowRunActive)).toEqual([
        WorkflowRunStatus.Running,
        WorkflowRunStatus.Verifying,
        WorkflowRunStatus.Delivering,
      ]);
      expect(ALL_WORKFLOW_RUN_STATUSES.filter(isWorkflowRunTerminal)).toEqual([
        WorkflowRunStatus.Completed,
        WorkflowRunStatus.Cancelled,
      ]);
      expect(ALL_WORKFLOW_RUN_STATUSES.filter(isWorkflowRunPaused)).toEqual([
        WorkflowRunStatus.Paused,
      ]);
      expect(
        ALL_WORKFLOW_RUN_STATUSES.filter(isWorkflowRunAwaitingGate)
      ).toEqual([WorkflowRunStatus.AwaitingGate]);

      expect(ALL_WORKFLOW_STEP_STATUSES.filter(isWorkflowStepPassed)).toEqual([
        WorkflowStepStatus.Passed,
      ]);
      expect(ALL_WORKFLOW_STEP_STATUSES.filter(isWorkflowStepRunning)).toEqual([
        WorkflowStepStatus.Running,
      ]);
      expect(ALL_WORKFLOW_STEP_STATUSES.filter(isWorkflowStepFailed)).toEqual([
        WorkflowStepStatus.Failed,
      ]);
      expect(
        ALL_WORKFLOW_STEP_STATUSES.filter(isWorkflowStepAwaitingGate)
      ).toEqual([WorkflowStepStatus.AwaitingGate]);
    });
  });

  describe("BacklogStatus & trace/swarm statuses", () => {
    it("matches backend open/terminal backlog semantics", () => {
      expect(ALL_BACKLOG_STATUSES.filter(isBacklogStatusOpen)).toEqual([
        BacklogStatus.Pending,
        BacklogStatus.InProgress,
        BacklogStatus.Blocked,
      ]);
      expect(ALL_BACKLOG_STATUSES.filter(isBacklogStatusTerminal)).toEqual([
        BacklogStatus.Done,
        BacklogStatus.Cancelled,
      ]);
      expect(ALL_BACKLOG_STATUSES.filter(isBacklogStatusCancelled)).toEqual([
        BacklogStatus.Cancelled,
      ]);
    });

    it("covers trace step and native subagent status constants", () => {
      expect(isMasterTraceStepRunning(MasterTraceStepStatus.Running)).toBe(true);
      expect(isMasterTraceStepDone(MasterTraceStepStatus.Done)).toBe(true);
      expect(isMasterTraceStepError(MasterTraceStepStatus.Error)).toBe(true);
      expect(NativeSubAgentStatus.Waiting).toBe("waiting");
    });
  });

  describe("AGENTS.md §1.2 static invariant", () => {
    it("forbids raw status string literal comparisons in frontend store, lib, and components", () => {
      const modules = import.meta.glob<string>(
        [
          "../store/**/*.{ts,tsx}",
          "../components/**/*.{ts,tsx}",
          "../lib/**/*.{ts,tsx}",
        ],
        { query: "?raw", import: "default", eager: true }
      );
      const entries = Object.entries(modules);
      expect(entries.length).toBeGreaterThan(20);

      const violations: string[] = [];
      for (const [relPath, source] of entries) {
        const lines = source.split("\n");
        lines.forEach((line: string, idx: number) => {
          const trimmed = line.trim();
          if (
            trimmed.startsWith("//") ||
            trimmed.startsWith("*") ||
            trimmed.startsWith("/*")
          ) {
            return;
          }
          if (/\bstatus\s*[!=]==\s*["'][^"']+["']/.test(line)) {
            violations.push(`${relPath}:${idx + 1}: ${trimmed}`);
          }
        });
      }

      expect(violations).toEqual([]);
    });
  });
});
