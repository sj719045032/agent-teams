import { api } from "../../lib/api";
import type { AppStore } from "../../store/appStore";
import type {
  PendingApproval,
  Task,
  TaskCiState,
  TaskEvent,
  UiActionEvent,
  WorkflowRun,
} from "../../types";

export interface BackendBridgeOptions {
  onSyncBackendLocale: (lang: string) => void;
  onTaskEvent: (ev: TaskEvent) => void;
  onUiAction: (evt: UiActionEvent) => void;
  onInitError: (error: unknown) => void;
}

export type BackendBridgeApi = Pick<
  typeof api,
  | "listProjects"
  | "listTasks"
  | "listMasterMessages"
  | "getMasterRuntimeState"
  | "getSettings"
  | "listAvailableModels"
  | "detectProviders"
  | "listSkills"
  | "checkHealth"
  | "listPendingApprovals"
  | "listTeams"
  | "onTasksUpdated"
  | "onTaskUpdated"
  | "onProjectsUpdated"
  | "onMasterMessagesUpdated"
  | "onMasterBusy"
  | "onMasterStream"
  | "onMasterTrace"
  | "onMasterContextUsage"
  | "onHealthUpdated"
  | "onSettingsUpdated"
  | "onTaskStream"
  | "onTaskQueuedFollowups"
  | "onApprovalRequested"
  | "onApprovalResolved"
  | "onTeamsUpdated"
  | "onSkillsChanged"
  | "onTaskEvent"
  | "onUiAction"
> &
  Partial<
    Pick<
      typeof api,
      | "listWorkflowRuns"
      | "getAttentionInbox"
      | "onAttentionInboxUpdated"
      | "onTaskVerificationUpdated"
      | "listTaskCiStates"
      | "onTaskCiUpdated"
      | "onWorkflowRunUpdated"
      | "listBacklogItems"
      | "listPendingContinuations"
      | "onBacklogUpdated"
      | "onContinuationsUpdated"
      | "notifyWindowFocused"
    >
  >;

export interface BackendBridgeDeps {
  api?: BackendBridgeApi;
  store?: AppStore;
  attentionRefreshDebounceMs?: number;
  windowFocusThrottleMs?: number;
}

export interface BackendBridgeController {
  start: () => Promise<void>;
  reloadAll: () => Promise<void>;
  dispose: () => void;
}

export type ApprovalDelta =
  | { kind: "upsert"; approval: PendingApproval }
  | { kind: "remove"; approvalId: string };

export interface BridgeSliceVersions {
  projects: number;
  tasks: number;
  masterMessages: number;
  masterBusy: number;
  masterStream: number;
  masterTrace: number;
  masterContextUsage: number;
  settings: number;
  health: number;
  teams: number;
  skills: number;
  backlogItems: number;
  pendingContinuations: number;
  attentionInbox: number;
}

export function createInitialSliceVersions(): BridgeSliceVersions {
  return {
    projects: 0,
    tasks: 0,
    masterMessages: 0,
    masterBusy: 0,
    masterStream: 0,
    masterTrace: 0,
    masterContextUsage: 0,
    settings: 0,
    health: 0,
    teams: 0,
    skills: 0,
    backlogItems: 0,
    pendingContinuations: 0,
    attentionInbox: 0,
  };
}

export function mergeTasksWithDeltas(
  snapshot: Task[],
  deltas: Map<string, Task>
): Task[] {
  if (deltas.size === 0) return snapshot;
  const seen = new Set<string>();
  const updatedSnapshot = snapshot.map((task) => {
    const newer = deltas.get(task.id);
    if (newer) {
      seen.add(task.id);
      return { ...task, ...newer };
    }
    return task;
  });
  const added: Task[] = [];
  for (const [id, task] of deltas) {
    if (!seen.has(id)) {
      added.push(task);
    }
  }
  return added.length > 0 ? [...added, ...updatedSnapshot] : updatedSnapshot;
}

export function mergeApprovalsWithDeltas(
  snapshot: PendingApproval[],
  deltas: ApprovalDelta[]
): PendingApproval[] {
  if (deltas.length === 0) return snapshot;
  const byId = new Map<string, PendingApproval>();
  for (const item of snapshot) {
    byId.set(item.approvalId, item);
  }
  for (const delta of deltas) {
    if (delta.kind === "upsert") {
      byId.set(delta.approval.approvalId, delta.approval);
    } else {
      byId.delete(delta.approvalId);
    }
  }
  return Array.from(byId.values()).sort((a, b) => a.createdAt - b.createdAt);
}

export function mergeWorkflowRunsWithDeltas(
  snapshot: WorkflowRun[],
  deltas: Map<string, WorkflowRun>
): WorkflowRun[] {
  if (deltas.size === 0) {
    return snapshot.slice().sort((a, b) => b.updatedAt - a.updatedAt);
  }
  const byId = new Map<string, WorkflowRun>();
  for (const run of snapshot) {
    byId.set(run.id, run);
  }
  for (const [id, run] of deltas) {
    byId.set(id, run);
  }
  return Array.from(byId.values()).sort((a, b) => b.updatedAt - a.updatedAt);
}

export function mergeTaskCiStatesWithDeltas(
  snapshot: TaskCiState[],
  deltas: Map<string, TaskCiState | null>
): TaskCiState[] {
  if (deltas.size === 0) return snapshot;
  const byTaskId = new Map<string, TaskCiState>();
  for (const item of snapshot) {
    byTaskId.set(item.taskId, item);
  }
  for (const [taskId, item] of deltas) {
    if (item === null) {
      byTaskId.delete(taskId);
    } else {
      byTaskId.set(taskId, item);
    }
  }
  return Array.from(byTaskId.values());
}
