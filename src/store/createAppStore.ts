import type {
  AppSettings,
  AttentionInboxSnapshot,
  BacklogItem,
  HealthStatus,
  MasterBusyEvent,
  MasterContextUsage,
  MasterMessage,
  MasterStreamEvent,
  MasterTraceEvent,
  ModelInfo,
  PendingApproval,
  PendingContinuation,
  Project,
  ProviderBinaryStatus,
  QueuedTaskFollowup,
  SkillDef,
  Task,
  TaskArchivePreflight,
  TaskArchiveRiskReason,
  TaskCiState,
  TaskStreamEvent,
  TeamDetail,
  VerificationReceipt,
  WorkflowRun,
} from "../types";
import {
  MAX_TOASTS,
  createInitialAppState,
  type AppState,
  type AppStore,
  type AppToast,
  type EqualityFn,
  type PreviewFileTarget,
  type PushToastInput,
  type StoreListener,
  type TaskArchivePreflightCacheMeta,
  type TaskArchivePreflightUpsertInput,
} from "./appStoreTypes";
import { shallowEqual } from "./appStoreSelectors";
import { computeAttentionCounts } from "./attentionSelectors";
import { computeTaskArchiveFingerprint } from "../utils/closureSafety";

function stringArraysEqual(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function taskArchivePreflightEqual(
  a: TaskArchivePreflight | undefined,
  b: TaskArchivePreflight
): boolean {
  if (!a) return false;
  return (
    a.taskId === b.taskId &&
    a.taskTitle === b.taskTitle &&
    a.status === b.status &&
    a.closureStage === b.closureStage &&
    a.riskLevel === b.riskLevel &&
    a.safeForBatchArchive === b.safeForBatchArchive &&
    a.requiresConfirmation === b.requiresConfirmation &&
    a.detail === b.detail &&
    stringArraysEqual(a.reasons, b.reasons) &&
    stringArraysEqual(a.activeWorkflowIds, b.activeWorkflowIds) &&
    stringArraysEqual(a.pendingContinuationIds, b.pendingContinuationIds)
  );
}

function prunePreflightForTask(
  prev: AppState,
  task: Task
): {
  taskArchivePreflights: Record<string, TaskArchivePreflight>;
  taskArchivePreflightMeta: Record<string, TaskArchivePreflightCacheMeta>;
} {
  const hasPreflight = task.id in prev.taskArchivePreflights;
  const hasMeta = task.id in prev.taskArchivePreflightMeta;
  if (!hasPreflight && !hasMeta) {
    return {
      taskArchivePreflights: prev.taskArchivePreflights,
      taskArchivePreflightMeta: prev.taskArchivePreflightMeta,
    };
  }
  const meta = prev.taskArchivePreflightMeta[task.id];
  if (meta && meta.fingerprint === computeTaskArchiveFingerprint(task)) {
    return {
      taskArchivePreflights: prev.taskArchivePreflights,
      taskArchivePreflightMeta: prev.taskArchivePreflightMeta,
    };
  }
  const nextPreflights = hasPreflight
    ? { ...prev.taskArchivePreflights }
    : prev.taskArchivePreflights;
  const nextMeta = hasMeta
    ? { ...prev.taskArchivePreflightMeta }
    : prev.taskArchivePreflightMeta;
  if (hasPreflight) delete nextPreflights[task.id];
  if (hasMeta) delete nextMeta[task.id];
  return {
    taskArchivePreflights: nextPreflights,
    taskArchivePreflightMeta: nextMeta,
  };
}

function prunePreflightsForTaskList(
  prev: AppState,
  tasks: Task[]
): {
  taskArchivePreflights: Record<string, TaskArchivePreflight>;
  taskArchivePreflightMeta: Record<string, TaskArchivePreflightCacheMeta>;
} {
  const existingIds = Object.keys(prev.taskArchivePreflights);
  const existingMetaIds = Object.keys(prev.taskArchivePreflightMeta);
  if (existingIds.length === 0 && existingMetaIds.length === 0) {
    return {
      taskArchivePreflights: prev.taskArchivePreflights,
      taskArchivePreflightMeta: prev.taskArchivePreflightMeta,
    };
  }
  const taskById = new Map<string, Task>();
  for (const t of tasks) taskById.set(t.id, t);

  const staleIds = new Set<string>();
  for (const id of new Set([...existingIds, ...existingMetaIds])) {
    const t = taskById.get(id);
    if (!t) {
      staleIds.add(id);
      continue;
    }
    const meta = prev.taskArchivePreflightMeta[id];
    if (meta && meta.fingerprint !== computeTaskArchiveFingerprint(t)) {
      staleIds.add(id);
    }
  }
  if (staleIds.size === 0) {
    return {
      taskArchivePreflights: prev.taskArchivePreflights,
      taskArchivePreflightMeta: prev.taskArchivePreflightMeta,
    };
  }
  const nextPreflights = { ...prev.taskArchivePreflights };
  const nextMeta = { ...prev.taskArchivePreflightMeta };
  for (const id of staleIds) {
    delete nextPreflights[id];
    delete nextMeta[id];
  }
  return {
    taskArchivePreflights: nextPreflights,
    taskArchivePreflightMeta: nextMeta,
  };
}

function prunePreflightsByReason(
  prev: AppState,
  reason: TaskArchiveRiskReason
): {
  taskArchivePreflights: Record<string, TaskArchivePreflight>;
  taskArchivePreflightMeta: Record<string, TaskArchivePreflightCacheMeta>;
} {
  const matchingIds: string[] = [];
  for (const [id, preflight] of Object.entries(prev.taskArchivePreflights)) {
    if (preflight.reasons.includes(reason)) {
      matchingIds.push(id);
    }
  }
  if (matchingIds.length === 0) {
    return {
      taskArchivePreflights: prev.taskArchivePreflights,
      taskArchivePreflightMeta: prev.taskArchivePreflightMeta,
    };
  }
  const nextPreflights = { ...prev.taskArchivePreflights };
  const nextMeta = { ...prev.taskArchivePreflightMeta };
  for (const id of matchingIds) {
    delete nextPreflights[id];
    delete nextMeta[id];
  }
  return {
    taskArchivePreflights: nextPreflights,
    taskArchivePreflightMeta: nextMeta,
  };
}

export function createAppStore(initialOverrides?: Partial<AppState>): AppStore {
  const initialSnapshot = (): AppState => ({
    ...createInitialAppState(),
    ...initialOverrides,
  });

  let state: AppState = initialSnapshot();
  let toastSeq = 0;
  const listeners = new Set<StoreListener>();

  const emit = () => {
    for (const listener of listeners) {
      listener();
    }
  };

  const setState = (updater: (prev: AppState) => AppState) => {
    const next = updater(state);
    if (Object.is(next, state)) return;
    state = next;
    emit();
  };

  const getState = () => state;
  const getInitialState = () => initialSnapshot();

  const subscribe = (listener: StoreListener) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };

  const subscribeSelector = <T,>(
    selector: (s: AppState) => T,
    listener: (next: T, prev: T) => void,
    isEqual: EqualityFn<T> = shallowEqual
  ) => {
    let prevSlice = selector(state);
    return subscribe(() => {
      const nextSlice = selector(state);
      if (!isEqual(prevSlice, nextSlice)) {
        const oldSlice = prevSlice;
        prevSlice = nextSlice;
        listener(nextSlice, oldSlice);
      }
    });
  };

  const setProjects = (projects: Project[]) => {
    setState((prev) =>
      Object.is(prev.projects, projects) ? prev : { ...prev, projects }
    );
  };

  const setTasks = (tasks: Task[]) => {
    setState((prev) => {
      if (Object.is(prev.tasks, tasks)) return prev;
      const pruned = prunePreflightsForTaskList(prev, tasks);
      return {
        ...prev,
        tasks,
        taskArchivePreflights: pruned.taskArchivePreflights,
        taskArchivePreflightMeta: pruned.taskArchivePreflightMeta,
      };
    });
  };

  const upsertTask = (task: Task) => {
    setState((prev) => {
      const idx = prev.tasks.findIndex((t) => t.id === task.id);
      if (idx === -1) {
        return { ...prev, tasks: [task, ...prev.tasks] };
      }
      const merged: Task = { ...prev.tasks[idx], ...task };
      if (shallowEqual(prev.tasks[idx], merged)) {
        return prev;
      }
      const nextTasks = prev.tasks.slice();
      nextTasks[idx] = merged;
      const pruned = prunePreflightForTask(prev, merged);
      return {
        ...prev,
        tasks: nextTasks,
        taskArchivePreflights: pruned.taskArchivePreflights,
        taskArchivePreflightMeta: pruned.taskArchivePreflightMeta,
      };
    });
  };

  const patchTask = (taskId: string, patch: Partial<Task>) => {
    setState((prev) => {
      const idx = prev.tasks.findIndex((t) => t.id === taskId);
      if (idx === -1) return prev;
      const merged: Task = { ...prev.tasks[idx], ...patch, id: taskId };
      if (shallowEqual(prev.tasks[idx], merged)) {
        return prev;
      }
      const nextTasks = prev.tasks.slice();
      nextTasks[idx] = merged;
      const pruned = prunePreflightForTask(prev, merged);
      return {
        ...prev,
        tasks: nextTasks,
        taskArchivePreflights: pruned.taskArchivePreflights,
        taskArchivePreflightMeta: pruned.taskArchivePreflightMeta,
      };
    });
  };

  const removeTask = (taskId: string) => {
    setState((prev) => {
      const exists = prev.tasks.some((t) => t.id === taskId);
      const hasStream = taskId in prev.taskStreams;
      const hasCiState = taskId in prev.ciStatesByTask;
      const hasPreflight = taskId in prev.taskArchivePreflights;
      const hasPreflightMeta = taskId in prev.taskArchivePreflightMeta;
      if (
        !exists &&
        !hasStream &&
        !hasCiState &&
        !hasPreflight &&
        !hasPreflightMeta
      ) {
        return prev;
      }

      let nextStreams = prev.taskStreams;
      if (hasStream) {
        nextStreams = { ...prev.taskStreams };
        delete nextStreams[taskId];
      }

      let nextCiStates = prev.ciStatesByTask;
      if (hasCiState) {
        nextCiStates = { ...prev.ciStatesByTask };
        delete nextCiStates[taskId];
      }

      let nextPreflights = prev.taskArchivePreflights;
      if (hasPreflight) {
        nextPreflights = { ...prev.taskArchivePreflights };
        delete nextPreflights[taskId];
      }

      let nextPreflightMeta = prev.taskArchivePreflightMeta;
      if (hasPreflightMeta) {
        nextPreflightMeta = { ...prev.taskArchivePreflightMeta };
        delete nextPreflightMeta[taskId];
      }

      return {
        ...prev,
        tasks: exists ? prev.tasks.filter((t) => t.id !== taskId) : prev.tasks,
        taskStreams: nextStreams,
        ciStatesByTask: nextCiStates,
        taskArchivePreflights: nextPreflights,
        taskArchivePreflightMeta: nextPreflightMeta,
      };
    });
  };

  const setMasterMessages = (masterMessages: MasterMessage[]) => {
    setState((prev) =>
      Object.is(prev.masterMessages, masterMessages)
        ? prev
        : { ...prev, masterMessages }
    );
  };

  const appendMasterMessage = (message: MasterMessage) => {
    setState((prev) => {
      if (prev.masterMessages.some((m) => m.id === message.id)) {
        return prev;
      }
      return { ...prev, masterMessages: [...prev.masterMessages, message] };
    });
  };

  const setSettings = (settings: AppSettings) => {
    setState((prev) =>
      shallowEqual(prev.settings, settings) ? prev : { ...prev, settings }
    );
  };

  const patchSettings = (patch: Partial<AppSettings>) => {
    setState((prev) => {
      const nextSettings: AppSettings = { ...prev.settings, ...patch };
      return shallowEqual(prev.settings, nextSettings)
        ? prev
        : { ...prev, settings: nextSettings };
    });
  };

  const setHealth = (health: HealthStatus | null) => {
    setState((prev) =>
      Object.is(prev.health, health) ? prev : { ...prev, health }
    );
  };

  const setAvailableModels = (availableModels: ModelInfo[]) => {
    setState((prev) =>
      Object.is(prev.availableModels, availableModels)
        ? prev
        : { ...prev, availableModels }
    );
  };

  const setProviders = (providers: ProviderBinaryStatus[]) => {
    setState((prev) =>
      Object.is(prev.providers, providers) ? prev : { ...prev, providers }
    );
  };

  const setSkills = (skills: SkillDef[]) => {
    setState((prev) =>
      Object.is(prev.skills, skills) ? prev : { ...prev, skills }
    );
  };

  const setTeams = (teams: TeamDetail[]) => {
    setState((prev) => (Object.is(prev.teams, teams) ? prev : { ...prev, teams }));
  };

  const setWorkflowRuns = (workflowRuns: WorkflowRun[]) => {
    setState((prev) => {
      if (Object.is(prev.workflowRuns, workflowRuns)) return prev;
      const pruned = prunePreflightsByReason(prev, "active_workflow");
      return {
        ...prev,
        workflowRuns,
        taskArchivePreflights: pruned.taskArchivePreflights,
        taskArchivePreflightMeta: pruned.taskArchivePreflightMeta,
      };
    });
  };

  const upsertWorkflowRun = (run: WorkflowRun) => {
    setState((prev) => {
      const pruned = prunePreflightsByReason(prev, "active_workflow");
      const idx = prev.workflowRuns.findIndex((r) => r.id === run.id);
      if (idx === -1) {
        return {
          ...prev,
          workflowRuns: [run, ...prev.workflowRuns].sort(
            (a, b) => b.updatedAt - a.updatedAt
          ),
          taskArchivePreflights: pruned.taskArchivePreflights,
          taskArchivePreflightMeta: pruned.taskArchivePreflightMeta,
        };
      }
      const next = prev.workflowRuns.slice();
      next[idx] = run;
      next.sort((a, b) => b.updatedAt - a.updatedAt);
      return {
        ...prev,
        workflowRuns: next,
        taskArchivePreflights: pruned.taskArchivePreflights,
        taskArchivePreflightMeta: pruned.taskArchivePreflightMeta,
      };
    });
  };

  const removeWorkflowRun = (runId: string) => {
    setState((prev) => {
      if (!prev.workflowRuns.some((r) => r.id === runId)) return prev;
      const pruned = prunePreflightsByReason(prev, "active_workflow");
      return {
        ...prev,
        workflowRuns: prev.workflowRuns.filter((r) => r.id !== runId),
        taskArchivePreflights: pruned.taskArchivePreflights,
        taskArchivePreflightMeta: pruned.taskArchivePreflightMeta,
      };
    });
  };

  const setBacklogItems = (backlogItems: BacklogItem[]) => {
    setState((prev) =>
      Object.is(prev.backlogItems, backlogItems)
        ? prev
        : { ...prev, backlogItems }
    );
  };

  const upsertBacklogItem = (item: BacklogItem) => {
    setState((prev) => {
      const idx = prev.backlogItems.findIndex((b) => b.id === item.id);
      if (idx === -1) {
        return { ...prev, backlogItems: [item, ...prev.backlogItems] };
      }
      const next = prev.backlogItems.slice();
      next[idx] = item;
      return { ...prev, backlogItems: next };
    });
  };

  const removeBacklogItem = (itemId: string) => {
    setState((prev) => {
      if (!prev.backlogItems.some((b) => b.id === itemId)) return prev;
      return {
        ...prev,
        backlogItems: prev.backlogItems.filter((b) => b.id !== itemId),
      };
    });
  };

  const setPendingContinuations = (
    pendingContinuations: PendingContinuation[]
  ) => {
    setState((prev) => {
      if (Object.is(prev.pendingContinuations, pendingContinuations)) {
        return prev;
      }
      const pruned = prunePreflightsByReason(prev, "pending_continuation");
      return {
        ...prev,
        pendingContinuations,
        taskArchivePreflights: pruned.taskArchivePreflights,
        taskArchivePreflightMeta: pruned.taskArchivePreflightMeta,
      };
    });
  };

  const setTaskVerifications = (
    taskId: string,
    receipts: VerificationReceipt[]
  ) => {
    setState((prev) => {
      const sorted = receipts.slice().sort((a, b) => b.createdAt - a.createdAt);
      return {
        ...prev,
        verificationsByTask: {
          ...prev.verificationsByTask,
          [taskId]: sorted,
        },
      };
    });
  };

  const upsertVerificationReceipt = (receipt: VerificationReceipt) => {
    setState((prev) => {
      const existing = prev.verificationsByTask[receipt.taskId] ?? [];
      const filtered = existing.filter((r) => r.id !== receipt.id);
      const next = [receipt, ...filtered].sort(
        (a, b) => b.createdAt - a.createdAt
      );
      return {
        ...prev,
        verificationsByTask: {
          ...prev.verificationsByTask,
          [receipt.taskId]: next,
        },
      };
    });
  };

  const setTaskCiStates = (states: TaskCiState[]) => {
    setState((prev) => {
      const next: Record<string, TaskCiState> = {};
      for (const item of states) {
        if (item.taskId) {
          next[item.taskId] = item;
        }
      }
      return {
        ...prev,
        ciStatesByTask: next,
      };
    });
  };

  const upsertTaskCiState = (ciState: TaskCiState) => {
    if (!ciState.taskId) return;
    setState((prev) => {
      const existing = prev.ciStatesByTask[ciState.taskId];
      if (existing && shallowEqual(existing, ciState)) {
        return prev;
      }
      return {
        ...prev,
        ciStatesByTask: {
          ...prev.ciStatesByTask,
          [ciState.taskId]: ciState,
        },
      };
    });
  };

  const removeTaskCiState = (taskId: string) => {
    if (!taskId) return;
    setState((prev) => {
      if (!(taskId in prev.ciStatesByTask)) return prev;
      const next = { ...prev.ciStatesByTask };
      delete next[taskId];
      return {
        ...prev,
        ciStatesByTask: next,
      };
    });
  };

  const upsertTaskArchivePreflights = (
    entries: TaskArchivePreflightUpsertInput[]
  ) => {
    if (entries.length === 0) return;
    setState((prev) => {
      let nextPreflights = prev.taskArchivePreflights;
      let nextMeta = prev.taskArchivePreflightMeta;
      let preflightsChanged = false;
      let metaChanged = false;
      const now = Date.now();

      for (const entry of entries) {
        const taskId = entry.preflight.taskId;
        if (!taskId) continue;
        const fetchedAt = entry.fetchedAt ?? now;
        if (!taskArchivePreflightEqual(nextPreflights[taskId], entry.preflight)) {
          if (!preflightsChanged) {
            nextPreflights = { ...prev.taskArchivePreflights };
            preflightsChanged = true;
          }
          nextPreflights[taskId] = entry.preflight;
        }
        const prevMeta = nextMeta[taskId];
        if (
          !prevMeta ||
          prevMeta.fingerprint !== entry.fingerprint ||
          prevMeta.fetchedAt !== fetchedAt
        ) {
          if (!metaChanged) {
            nextMeta = { ...prev.taskArchivePreflightMeta };
            metaChanged = true;
          }
          nextMeta[taskId] = {
            fingerprint: entry.fingerprint,
            fetchedAt,
          };
        }
      }

      if (!preflightsChanged && !metaChanged) return prev;
      return {
        ...prev,
        taskArchivePreflights: nextPreflights,
        taskArchivePreflightMeta: nextMeta,
      };
    });
  };

  const removeTaskArchivePreflight = (taskId: string) => {
    if (!taskId) return;
    setState((prev) => {
      const hasPreflight = taskId in prev.taskArchivePreflights;
      const hasMeta = taskId in prev.taskArchivePreflightMeta;
      if (!hasPreflight && !hasMeta) return prev;
      const nextPreflights = hasPreflight
        ? { ...prev.taskArchivePreflights }
        : prev.taskArchivePreflights;
      const nextMeta = hasMeta
        ? { ...prev.taskArchivePreflightMeta }
        : prev.taskArchivePreflightMeta;
      if (hasPreflight) delete nextPreflights[taskId];
      if (hasMeta) delete nextMeta[taskId];
      return {
        ...prev,
        taskArchivePreflights: nextPreflights,
        taskArchivePreflightMeta: nextMeta,
      };
    });
  };

  const setPendingApprovals = (pendingApprovals: PendingApproval[]) => {
    setState((prev) =>
      Object.is(prev.pendingApprovals, pendingApprovals)
        ? prev
        : { ...prev, pendingApprovals }
    );
  };

  const upsertPendingApproval = (approval: PendingApproval) => {
    setState((prev) => {
      const filtered = prev.pendingApprovals.filter(
        (a) => a.approvalId !== approval.approvalId
      );
      const next = [...filtered, approval].sort(
        (a, b) => a.createdAt - b.createdAt
      );
      return { ...prev, pendingApprovals: next };
    });
  };

  const removePendingApproval = (approvalId: string) => {
    setState((prev) => {
      if (!prev.pendingApprovals.some((a) => a.approvalId === approvalId)) {
        return prev;
      }
      return {
        ...prev,
        pendingApprovals: prev.pendingApprovals.filter(
          (a) => a.approvalId !== approvalId
        ),
      };
    });
  };

  const setAttentionInbox = (attentionInbox: AttentionInboxSnapshot) => {
    setState((prev) =>
      Object.is(prev.attentionInbox, attentionInbox)
        ? prev
        : { ...prev, attentionInbox }
    );
  };

  const removeAttentionItem = (itemId: string) => {
    setState((prev) => {
      if (!prev.attentionInbox) return prev;
      if (!prev.attentionInbox.items.some((item) => item.id === itemId)) {
        return prev;
      }
      const nextItems = prev.attentionInbox.items.filter(
        (item) => item.id !== itemId
      );
      return {
        ...prev,
        attentionInbox: {
          counts: computeAttentionCounts(nextItems),
          items: nextItems,
        },
      };
    });
  };

  const setMasterBusy = (
    busyOrEvent: boolean | MasterBusyEvent,
    statusText?: string
  ) => {
    const busy =
      typeof busyOrEvent === "boolean" ? busyOrEvent : busyOrEvent.busy;
    const nextStatusText =
      typeof busyOrEvent === "boolean"
        ? statusText ?? (busy ? state.masterStatusText : "")
        : busyOrEvent.statusText;

    setState((prev) =>
      prev.masterBusy === busy && prev.masterStatusText === nextStatusText
        ? prev
        : { ...prev, masterBusy: busy, masterStatusText: nextStatusText }
    );
  };

  const setMasterStream = (masterStream: MasterStreamEvent) => {
    setState((prev) =>
      shallowEqual(prev.masterStream, masterStream)
        ? prev
        : { ...prev, masterStream }
    );
  };

  const setMasterTrace = (masterTrace: MasterTraceEvent) => {
    setState((prev) =>
      Object.is(prev.masterTrace, masterTrace) ? prev : { ...prev, masterTrace }
    );
  };

  const setMasterContextUsage = (masterContextUsage: MasterContextUsage) => {
    setState((prev) =>
      shallowEqual(prev.masterContextUsage, masterContextUsage)
        ? prev
        : { ...prev, masterContextUsage }
    );
  };

  const setTaskStream = (event: TaskStreamEvent) => {
    setState((prev) => {
      if (!event.active) {
        if (!(event.taskId in prev.taskStreams)) return prev;
        const nextStreams = { ...prev.taskStreams };
        delete nextStreams[event.taskId];
        return { ...prev, taskStreams: nextStreams };
      }
      if (prev.taskStreams[event.taskId] === event.text) return prev;
      return {
        ...prev,
        taskStreams: { ...prev.taskStreams, [event.taskId]: event.text },
      };
    });
  };

  const setTaskQueuedFollowups = (
    taskId: string,
    items: QueuedTaskFollowup[]
  ) => {
    setState((prev) => {
      if (items.length === 0) {
        if (!(taskId in prev.taskQueuedFollowups)) return prev;
        const next = { ...prev.taskQueuedFollowups };
        delete next[taskId];
        return { ...prev, taskQueuedFollowups: next };
      }
      return {
        ...prev,
        taskQueuedFollowups: { ...prev.taskQueuedFollowups, [taskId]: items },
      };
    });
  };

  const pushToast = (input: PushToastInput): string => {
    const id = input.id ?? `toast-${++toastSeq}-${Date.now()}`;
    const toast: AppToast = {
      id,
      type: input.type,
      text: input.text,
      createdAt: Date.now(),
    };
    setState((prev) => {
      const filtered = prev.toasts.filter((t) => t.id !== id);
      const nextToasts = [...filtered, toast].slice(-MAX_TOASTS);
      return { ...prev, toasts: nextToasts };
    });
    return id;
  };

  const dismissToast = (id: string) => {
    setState((prev) => {
      if (!prev.toasts.some((t) => t.id === id)) return prev;
      return { ...prev, toasts: prev.toasts.filter((t) => t.id !== id) };
    });
  };

  const clearToasts = () => {
    setState((prev) =>
      prev.toasts.length === 0 ? prev : { ...prev, toasts: [] }
    );
  };

  const setPreviewFile = (previewFile: PreviewFileTarget | null) => {
    setState((prev) =>
      shallowEqual(prev.previewFile, previewFile)
        ? prev
        : { ...prev, previewFile }
    );
  };

  const resetStore = () => {
    toastSeq = 0;
    state = initialSnapshot();
    emit();
  };

  return {
    getState,
    getInitialState,
    subscribe,
    subscribeSelector,
    setProjects,
    setTasks,
    upsertTask,
    patchTask,
    removeTask,
    setTeams,
    setWorkflowRuns,
    upsertWorkflowRun,
    removeWorkflowRun,
    setBacklogItems,
    upsertBacklogItem,
    removeBacklogItem,
    setPendingContinuations,
    setTaskVerifications,
    upsertVerificationReceipt,
    setTaskCiStates,
    upsertTaskCiState,
    removeTaskCiState,
    upsertTaskArchivePreflights,
    removeTaskArchivePreflight,
    setPendingApprovals,
    upsertPendingApproval,
    removePendingApproval,
    setAttentionInbox,
    removeAttentionItem,
    setMasterMessages,
    appendMasterMessage,
    setSettings,
    patchSettings,
    setHealth,
    setAvailableModels,
    setProviders,
    setSkills,
    setMasterBusy,
    setMasterStream,
    setMasterTrace,
    setMasterContextUsage,
    setTaskStream,
    setTaskQueuedFollowups,
    pushToast,
    dismissToast,
    clearToasts,
    setPreviewFile,
    resetStore,
  };
}
