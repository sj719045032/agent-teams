import type {
  BacklogItem,
  PendingContinuation,
  Project,
  Task,
  TaskCiState,
  TeamDetail,
  VerificationReceipt,
  WorkflowRun,
  WorkflowStep,
} from "../types";
import {
  TaskStatus,
  getTeamSortRank,
  isBacklogStatusOpen,
  isTaskLive,
  isTaskNeedsAttention,
  isTaskRunning,
  isTaskUnarchived,
  isTeamActive,
  isTeamCompleted,
  isTeamDisbanded,
  isTeamNotDisbanded,
  isTeamPaused,
  isWorkflowRunActive,
  isWorkflowRunAwaitingGate,
  isWorkflowRunPaused,
  isWorkflowRunTerminal,
} from "../utils/status";
import type { AppState, EqualityFn } from "./appStoreTypes";
import type { WorkflowStepNavigationTarget } from "../utils/workflowDisplay";

/**
 * Shallow equality check for selector snapshots (primitives, arrays, plain objects).
 * Prevents unnecessary React re-renders when selectors derive composite slices.
 */
export function shallowEqual<T>(a: T, b: T): boolean {
  if (Object.is(a, b)) return true;
  if (
    typeof a !== "object" ||
    a === null ||
    typeof b !== "object" ||
    b === null
  ) {
    return false;
  }

  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) {
      return false;
    }
    for (let i = 0; i < a.length; i++) {
      if (!Object.is(a[i], b[i])) return false;
    }
    return true;
  }

  const keysA = Object.keys(a as Record<string, unknown>);
  const keysB = Object.keys(b as Record<string, unknown>);
  if (keysA.length !== keysB.length) return false;

  const recA = a as Record<string, unknown>;
  const recB = b as Record<string, unknown>;
  for (const key of keysA) {
    if (
      !Object.prototype.hasOwnProperty.call(recB, key) ||
      !Object.is(recA[key], recB[key])
    ) {
      return false;
    }
  }
  return true;
}

/**
 * Creates a memoized snapshot getter compatible with React 19's useSyncExternalStore.
 * Guarantees reference stability whenever selector output is equal under `isEqual`.
 */
export function createSelectorSnapshot<T>(
  getState: () => AppState,
  selector: (state: AppState) => T,
  isEqual: EqualityFn<T> = shallowEqual
): () => T {
  let hasCache = false;
  let cachedState: AppState | undefined;
  let cachedValue: T;

  return () => {
    const nextState = getState();
    if (hasCache && Object.is(cachedState, nextState)) {
      return cachedValue;
    }
    const nextValue = selector(nextState);
    cachedState = nextState;
    if (hasCache && isEqual(cachedValue, nextValue)) {
      return cachedValue;
    }
    hasCache = true;
    cachedValue = nextValue;
    return cachedValue;
  };
}

/**
 * Canonical domain selectors (Single Source of Truth — see `AGENTS.md` §1.6).
 * Always use these helpers instead of scattering `!t.teamId` checks across components.
 */
export const BUILTIN_WORKSPACE_PROJECT_ID = "__workspace__";

export function isWorkspaceTask(task: Pick<Task, "projectId">): boolean {
  return task.projectId === BUILTIN_WORKSPACE_PROJECT_ID;
}

export function formatTaskProjectLabel(
  task: Pick<Task, "projectId" | "projectName">,
  generalLabel: string
): string {
  return isWorkspaceTask(task) ? generalLabel : task.projectName;
}

export function selectStandaloneTasks(tasks: Task[]): Task[] {
  return tasks.filter((t) => !t.teamId);
}

export function selectStandaloneTaskCounts(tasks: Task[]): {
  runningCount: number;
  attentionCount: number;
} {
  let runningCount = 0;
  let attentionCount = 0;
  for (const t of tasks) {
    if (t.teamId) continue;
    if (isTaskRunning(t)) runningCount++;
    else if (isTaskNeedsAttention(t)) attentionCount++;
  }
  return { runningCount, attentionCount };
}

export interface ProjectActiveWorkSummary {
  /** Active standalone tasks (`queued | running | waiting_input`) on this project. */
  activeTaskCount: number;
  /** Active collaborative teams associated with this project (deduplicated per team). */
  activeTeamCount: number;
  /** Total active work units (`activeTaskCount + activeTeamCount`). */
  totalActiveCount: number;
}

/**
 * Canonical per-project active work count selector (`AGENTS.md` §1.6).
 *
 * Counts:
 * 1. Standalone live tasks (`!task.teamId && isTaskLive(task)` — `queued | running | waiting_input`).
 * 2. Active collaborative teams touching the project (deduplicated per `(teamId, projectId)`):
 *    - Disbanded teams are always excluded (even if a stale member snapshot shows `running`).
 *    - Active teams (`team.status === "active"`) contribute 1 for each distinct project among their
 *      non-archived members (overlaid with latest task status from `tasks`).
 *    - Non-disbanded paused/completed teams only contribute if a merged member is currently live
 *      (handles real-time `onTaskUpdated` deltas arriving before `onTeamsUpdated`).
 *    - Live team-member tasks whose `teamId` is not present in `teams` (e.g. hydration race or
 *      beyond the `list_teams` window) are grouped by `(teamId, projectId)` as fallback.
 */
export function selectProjectActiveWorkMap(
  tasks: Task[],
  teams: TeamDetail[] = []
): Map<string, ProjectActiveWorkSummary> {
  const summaries = new Map<string, ProjectActiveWorkSummary>();
  const ensure = (projectId: string): ProjectActiveWorkSummary => {
    let entry = summaries.get(projectId);
    if (!entry) {
      entry = {
        activeTaskCount: 0,
        activeTeamCount: 0,
        totalActiveCount: 0,
      };
      summaries.set(projectId, entry);
    }
    return entry;
  };

  const taskById = new Map<string, Task>();
  const tasksByTeamId = new Map<string, Task[]>();

  for (const task of tasks) {
    taskById.set(task.id, task);
    if (!task.teamId) {
      if (task.projectId && isTaskLive(task)) {
        const entry = ensure(task.projectId);
        entry.activeTaskCount += 1;
        entry.totalActiveCount += 1;
      }
      continue;
    }
    const list = tasksByTeamId.get(task.teamId);
    if (list) {
      list.push(task);
    } else {
      tasksByTeamId.set(task.teamId, [task]);
    }
  }

  const knownTeamIds = new Set<string>();
  for (const detail of teams) {
    const teamId = detail.team.id;
    knownTeamIds.add(teamId);
    if (isTeamDisbanded(detail)) continue;

    const mergedMembers = new Map<string, Task>();
    for (const member of detail.members) {
      mergedMembers.set(member.id, taskById.get(member.id) ?? member);
    }
    const extraMembers = tasksByTeamId.get(teamId);
    if (extraMembers) {
      for (const member of extraMembers) {
        if (!mergedMembers.has(member.id)) {
          mergedMembers.set(member.id, member);
        }
      }
    }

    const teamActive = isTeamActive(detail);
    const activeProjectIds = new Set<string>();
    for (const member of mergedMembers.values()) {
      if (!member.projectId) continue;
      if (teamActive ? isTaskUnarchived(member) : isTaskLive(member)) {
        activeProjectIds.add(member.projectId);
      }
    }

    for (const projectId of activeProjectIds) {
      const entry = ensure(projectId);
      entry.activeTeamCount += 1;
      entry.totalActiveCount += 1;
    }
  }

  for (const [teamId, members] of tasksByTeamId.entries()) {
    if (knownTeamIds.has(teamId)) continue;
    const activeProjectIds = new Set<string>();
    for (const member of members) {
      if (member.projectId && isTaskLive(member)) {
        activeProjectIds.add(member.projectId);
      }
    }
    for (const projectId of activeProjectIds) {
      const entry = ensure(projectId);
      entry.activeTeamCount += 1;
      entry.totalActiveCount += 1;
    }
  }

  return summaries;
}

export function selectWorkflowRuns(
  runs: WorkflowRun[],
  projectId?: string | null
): WorkflowRun[] {
  const filtered = projectId
    ? runs.filter((r) => r.projectId === projectId)
    : runs.slice();
  return filtered.sort((a, b) => b.updatedAt - a.updatedAt);
}

export function selectActiveWorkflowRuns(runs: WorkflowRun[]): WorkflowRun[] {
  return runs
    .filter((r) => !isWorkflowRunTerminal(r))
    .sort(compareActiveWorkflowRuns);
}

export function selectTerminalWorkflowRuns(runs: WorkflowRun[]): WorkflowRun[] {
  return runs
    .filter((r) => isWorkflowRunTerminal(r))
    .sort((a, b) => b.updatedAt - a.updatedAt);
}

export function selectWorkflowRunById(
  runs: WorkflowRun[],
  id: string
): WorkflowRun | undefined {
  return runs.find((r) => r.id === id);
}

export interface WorkflowRunProgress {
  /** 1-based current step number (clamped to `[1, totalSteps]`, or `0` when `steps` is empty). */
  currentStepNumber: number;
  /** Total number of steps in the workflow run. */
  totalSteps: number;
  /** Resolved current step object, or `null` when `steps` is empty. */
  currentStep: WorkflowStep | null;
}

export interface WorkflowRunCounts {
  totalCount: number;
  activeCount: number;
  awaitingGateCount: number;
  runningCount: number;
  pausedCount: number;
  terminalCount: number;
}

export interface WorkflowProjectLookup {
  projectNameById: Map<string, string>;
  taskById: Map<string, Task>;
  teamById: Map<string, TeamDetail>;
  fallbackByStepId: Map<string, WorkflowStepNavigationTarget>;
}

export interface WorkflowRunProjectsSummary {
  /** Deduplicated project display labels touched by this workflow (primary project first). */
  labels: string[];
  /** True when the workflow spans 2 or more distinct concrete repositories/projects. */
  isCrossProject: boolean;
  /** True when the workflow belongs solely to the built-in general workspace (`__workspace__`). */
  isGeneralWorkspace: boolean;
}

function getActiveWorkflowPriorityRank(run: WorkflowRun): number {
  if (isWorkflowRunAwaitingGate(run)) return 0;
  if (isWorkflowRunActive(run)) return 1;
  if (isWorkflowRunPaused(run)) return 2;
  return 3;
}

function compareActiveWorkflowRuns(a: WorkflowRun, b: WorkflowRun): number {
  const rankDiff =
    getActiveWorkflowPriorityRank(a) - getActiveWorkflowPriorityRank(b);
  if (rankDiff !== 0) return rankDiff;
  return b.updatedAt - a.updatedAt;
}

/**
 * Canonical aggregate counts for workflow runs (Single Source of Truth for TopBar capsule — `AGENTS.md` §1.6).
 */
export function selectWorkflowRunCounts(runs: WorkflowRun[]): WorkflowRunCounts {
  let awaitingGateCount = 0;
  let runningCount = 0;
  let pausedCount = 0;
  let terminalCount = 0;

  for (const run of runs) {
    if (isWorkflowRunTerminal(run)) {
      terminalCount += 1;
    } else if (isWorkflowRunAwaitingGate(run)) {
      awaitingGateCount += 1;
    } else if (isWorkflowRunActive(run)) {
      runningCount += 1;
    } else if (isWorkflowRunPaused(run)) {
      pausedCount += 1;
    }
  }

  return {
    totalCount: runs.length,
    activeCount: runs.length - terminalCount,
    awaitingGateCount,
    runningCount,
    pausedCount,
    terminalCount,
  };
}

/**
 * Builds O(1) lookup indices for resolving workflow project attribution across linked tasks and teams.
 */
export function createWorkflowProjectLookup(
  projects: Project[],
  tasks: Task[],
  teams: TeamDetail[]
): WorkflowProjectLookup {
  const projectNameById = new Map<string, string>();
  for (const p of projects) {
    if (p.id) projectNameById.set(p.id, p.name);
  }
  const taskById = new Map<string, Task>();
  for (const task of tasks) {
    if (task.id) taskById.set(task.id, task);
  }
  const teamById = new Map<string, TeamDetail>();
  for (const team of teams) {
    if (team.team.id) teamById.set(team.team.id, team);
    for (const member of team.members) {
      if (member.id && !taskById.has(member.id)) {
        taskById.set(member.id, member);
      }
    }
  }
  const fallbackByStepId = new Map<string, WorkflowStepNavigationTarget>();
  const fallbackCreatedAt = new Map<string, number>();
  for (const task of taskById.values()) {
    const stepId = task.workflowStepId?.trim();
    if (!stepId) continue;
    const prevCreatedAt = fallbackCreatedAt.get(stepId) ?? -Infinity;
    if (task.createdAt < prevCreatedAt) continue;
    fallbackCreatedAt.set(stepId, task.createdAt);
    const teamId = task.teamId?.trim();
    if (teamId) {
      const teamTitle = teamById.get(teamId)?.team.title?.trim() || undefined;
      fallbackByStepId.set(stepId, {
        kind: "team",
        teamId,
        title: teamTitle,
      });
    } else {
      fallbackByStepId.set(stepId, {
        kind: "task",
        taskId: task.id,
        title: task.title?.trim() || undefined,
      });
    }
  }
  return { projectNameById, taskById, teamById, fallbackByStepId };
}

/**
 * Resolves all distinct project labels associated with a `WorkflowRun` (primary project +
 * linked task / team member projects), cleanly supporting single-repo, cross-repo, and
 * built-in general workspace (`__workspace__`) workflows without dropping any run.
 */
export function resolveWorkflowRunProjects(
  run: WorkflowRun,
  lookup: WorkflowProjectLookup,
  generalWorkspaceLabel: string
): WorkflowRunProjectsSummary {
  const seen = new Set<string>();
  const labels: string[] = [];

  const addConcreteProject = (
    projectId: string | null | undefined,
    fallbackName?: string | null
  ) => {
    const trimmedId = (projectId ?? "").trim();
    if (!trimmedId || trimmedId === BUILTIN_WORKSPACE_PROJECT_ID) return;
    const resolved =
      lookup.projectNameById.get(trimmedId) ||
      (fallbackName ?? "").trim() ||
      trimmedId;
    if (resolved && !seen.has(resolved)) {
      seen.add(resolved);
      labels.push(resolved);
    }
  };

  if (run.projectId && run.projectId !== BUILTIN_WORKSPACE_PROJECT_ID) {
    const knownPrimary = lookup.projectNameById.get(run.projectId);
    if (knownPrimary) {
      addConcreteProject(run.projectId, knownPrimary);
    }
  }

  const sortedSteps = [...run.steps].sort((a, b) => a.stepIndex - b.stepIndex);
  for (const step of sortedSteps) {
    if (step.linkedTaskId) {
      const linkedTask = lookup.taskById.get(step.linkedTaskId);
      if (linkedTask && !isWorkspaceTask(linkedTask)) {
        addConcreteProject(linkedTask.projectId, linkedTask.projectName);
      }
    }
    if (step.linkedTeamId) {
      const linkedTeam = lookup.teamById.get(step.linkedTeamId);
      if (linkedTeam) {
        for (const member of linkedTeam.members) {
          if (!isWorkspaceTask(member)) {
            addConcreteProject(member.projectId, member.projectName);
          }
        }
      }
    }
  }

  if (labels.length === 0) {
    const primaryId = (run.projectId ?? "").trim();
    if (!primaryId || primaryId === BUILTIN_WORKSPACE_PROJECT_ID) {
      return {
        labels: [generalWorkspaceLabel],
        isCrossProject: false,
        isGeneralWorkspace: true,
      };
    }
    return {
      labels: [primaryId],
      isCrossProject: false,
      isGeneralWorkspace: false,
    };
  }

  return {
    labels,
    isCrossProject: labels.length > 1,
    isGeneralWorkspace: false,
  };
}

/**
 * Resolves 1-based step progress (`currentStepNumber / totalSteps`) and the active step
 * for a `WorkflowRun`, sorting steps by `stepIndex` and defensively clamping out-of-range indices.
 */
export function summarizeWorkflowRunProgress(
  run: Pick<WorkflowRun, "steps" | "currentStepIndex">
): WorkflowRunProgress {
  if (!run.steps || run.steps.length === 0) {
    return {
      currentStepNumber: 0,
      totalSteps: 0,
      currentStep: null,
    };
  }
  const sortedSteps = [...run.steps].sort((a, b) => a.stepIndex - b.stepIndex);
  const exactIdx = sortedSteps.findIndex(
    (s) => s.stepIndex === run.currentStepIndex
  );
  const clampedPos =
    exactIdx >= 0
      ? exactIdx
      : Math.max(0, Math.min(run.currentStepIndex, sortedSteps.length - 1));
  return {
    currentStepNumber: clampedPos + 1,
    totalSteps: sortedSteps.length,
    currentStep: sortedSteps[clampedPos] ?? null,
  };
}

const BACKLOG_PRIORITY_RANK: Record<string, number> = {
  p0: 0,
  p1: 1,
  p2: 2,
};

export function isBacklogItemOpen(item: Pick<BacklogItem, "status">): boolean {
  return isBacklogStatusOpen(item);
}

export function selectBacklogItems(
  items: BacklogItem[],
  projectId?: string | null,
  includeClosed = false
): BacklogItem[] {
  const filtered = items.filter((item) => {
    if (projectId && item.projectId !== projectId) return false;
    if (!includeClosed && !isBacklogItemOpen(item)) return false;
    return true;
  });
  return filtered.sort((a, b) => {
    const openDiff =
      (isBacklogItemOpen(a) ? 0 : 1) - (isBacklogItemOpen(b) ? 0 : 1);
    if (openDiff !== 0) return openDiff;
    const priDiff =
      (BACKLOG_PRIORITY_RANK[a.priority] ?? 1) -
      (BACKLOG_PRIORITY_RANK[b.priority] ?? 1);
    if (priDiff !== 0) return priDiff;
    if (a.sortOrder !== b.sortOrder) return a.sortOrder - b.sortOrder;
    return a.createdAt - b.createdAt;
  });
}

export function selectOpenBacklogItems(
  items: BacklogItem[],
  projectId?: string | null
): BacklogItem[] {
  return selectBacklogItems(items, projectId, false);
}

export function selectContinuationsForTrigger(
  continuations: PendingContinuation[],
  triggerId: string
): PendingContinuation[] {
  const needle = triggerId.trim();
  if (!needle) return [];
  return continuations.filter((c) => c.triggerIds.includes(needle));
}

export function selectTaskVerifications(
  verificationsByTask: Record<string, VerificationReceipt[]>,
  taskId: string
): VerificationReceipt[] {
  return verificationsByTask[taskId] ?? [];
}

export function selectLatestVerification(
  verificationsByTask: Record<string, VerificationReceipt[]>,
  taskId: string
): VerificationReceipt | null {
  const list = verificationsByTask[taskId];
  if (!list || list.length === 0) return null;
  return list[0];
}

export function selectTaskCiState(
  ciStatesByTask: Record<string, TaskCiState>,
  taskId: string
): TaskCiState | null {
  return ciStatesByTask[taskId] ?? null;
}

export function selectActiveTeams(teams: TeamDetail[]): TeamDetail[] {
  return teams.filter(isTeamNotDisbanded);
}

export function selectDisbandedTeams(teams: TeamDetail[]): TeamDetail[] {
  return teams.filter(isTeamDisbanded);
}

export function isTeamRunning(detail: TeamDetail): boolean {
  if (isTeamDisbanded(detail)) return false;
  return detail.members.some(isTaskRunning);
}

export function teamMatchesFilter(
  detail: TeamDetail,
  filter: string,
  projectFilter?: string | null
): boolean {
  if (projectFilter) {
    const q = projectFilter.toLowerCase();
    const hasMatchingProject = detail.members.some(
      (m) =>
        m.projectId.toLowerCase() === q || m.projectName.toLowerCase() === q
    );
    if (!hasMatchingProject) return false;
  }

  if (filter === "all") return true;
  if (filter === "active") return isTeamNotDisbanded(detail);
  if (filter === TaskStatus.Running) return isTeamRunning(detail);
  if (filter === TaskStatus.Done) return isTeamCompleted(detail);
  if (filter === TaskStatus.Error || filter === TaskStatus.WaitingInput) {
    return (
      isTeamPaused(detail) ||
      detail.members.some((m) => m.status === filter)
    );
  }
  return detail.team.status === filter;
}

export function selectFilteredTeams(
  teams: TeamDetail[],
  filter: string,
  projectFilter?: string | null
): TeamDetail[] {
  return teams
    .filter((d) => teamMatchesFilter(d, filter, projectFilter))
    .sort((a, b) => {
      const r = getTeamSortRank(a) - getTeamSortRank(b);
      return r !== 0 ? r : b.team.updatedAt - a.team.updatedAt;
    });
}

/**
 * Resolves a MasterMessage's `relatedTaskIds` into first-class Teams + standalone Tasks.
 */
export function resolveMessageEntities(
  relatedIds: string[],
  taskMap: Map<string, Task>,
  teamMap: Map<string, TeamDetail>
): { teams: TeamDetail[]; tasks: Task[] } {
  const teams: TeamDetail[] = [];
  const tasks: Task[] = [];
  const seenTeamIds = new Set<string>();
  const seenTaskIds = new Set<string>();

  for (const rawId of relatedIds) {
    if (rawId.startsWith("team:")) {
      const teamId = rawId.slice(5);
      if (teamId && !seenTeamIds.has(teamId)) {
        const detail = teamMap.get(teamId);
        if (detail) {
          seenTeamIds.add(teamId);
          teams.push(detail);
        }
      }
      continue;
    }

    const task = taskMap.get(rawId);
    if (!task) continue;

    if (task.teamId) {
      const detail = teamMap.get(task.teamId);
      if (detail) {
        if (!seenTeamIds.has(task.teamId)) {
          seenTeamIds.add(task.teamId);
          teams.push(detail);
        }
        continue;
      }
    }

    if (!seenTaskIds.has(task.id)) {
      seenTaskIds.add(task.id);
      tasks.push(task);
    }
  }

  const hasLiveTeam = teams.some(isTeamNotDisbanded);
  const effectiveTeams = hasLiveTeam
    ? teams.filter(isTeamNotDisbanded)
    : teams;

  return { teams: effectiveTeams, tasks };
}
