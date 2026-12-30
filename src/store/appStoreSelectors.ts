import type {
  BacklogItem,
  PendingContinuation,
  Task,
  TaskCiState,
  TeamDetail,
  VerificationReceipt,
  WorkflowRun,
} from "../types";
import {
  TaskStatus,
  getTeamSortRank,
  isBacklogStatusOpen,
  isTaskNeedsAttention,
  isTaskRunning,
  isTeamCompleted,
  isTeamDisbanded,
  isTeamNotDisbanded,
  isTeamPaused,
  isWorkflowRunTerminal,
} from "../utils/status";
import type { AppState, EqualityFn } from "./appStoreTypes";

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
    .sort((a, b) => b.updatedAt - a.updatedAt);
}

export function selectWorkflowRunById(
  runs: WorkflowRun[],
  id: string
): WorkflowRun | undefined {
  return runs.find((r) => r.id === id);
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
