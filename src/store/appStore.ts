import { useCallback, useRef, useSyncExternalStore } from "react";
import type {
  AppSettings,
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
  TaskStreamEvent,
  TeamDetail,
  VerificationReceipt,
  WorkflowRun,
} from "../types";

export type ToastType = "info" | "success" | "error";

export interface AppToast {
  id: string;
  type: ToastType;
  text: string;
  createdAt: number;
}

export interface PushToastInput {
  id?: string;
  type: ToastType;
  text: string;
}

export interface PreviewFileTarget {
  path: string;
  baseDir?: string;
}

export interface AppState {
  projects: Project[];
  tasks: Task[];
  teams: TeamDetail[];
  workflowRuns: WorkflowRun[];
  backlogItems: BacklogItem[];
  pendingContinuations: PendingContinuation[];
  verificationsByTask: Record<string, VerificationReceipt[]>;
  pendingApprovals: PendingApproval[];
  masterMessages: MasterMessage[];
  settings: AppSettings;
  health: HealthStatus | null;
  availableModels: ModelInfo[];
  providers: ProviderBinaryStatus[];
  skills: SkillDef[];
  masterBusy: boolean;
  masterStatusText: string;
  masterStream: MasterStreamEvent;
  masterTrace: MasterTraceEvent;
  masterContextUsage: MasterContextUsage;
  taskStreams: Record<string, string>;
  taskQueuedFollowups: Record<string, QueuedTaskFollowup[]>;
  toasts: AppToast[];
  previewFile: PreviewFileTarget | null;
}

export type EqualityFn<T> = (a: T, b: T) => boolean;
export type StoreListener = () => void;

export const MAX_TOASTS = 5;

export const DEFAULT_MASTER_CONTEXT_USAGE: MasterContextUsage = {
  usedTokens: null,
  contextWindow: null,
  usageRatio: null,
  isExact: false,
  autoCompactRatioThreshold: 0.65,
  autoCompactTokenCap: 110_000,
  activeMessageCount: 0,
  shouldAutoCompact: false,
};

export const DEFAULT_SETTINGS: AppSettings = {
  masterConversationId: null,
  stallTimeoutMinutes: 8,
  notificationsEnabled: true,
  autoResumeInterrupted: false,
  ideCommand: "code",
  terminalCommand: "Terminal",
  agyPath: "agy",
  defaultWorkerMode: "turbo",
  masterModel: "gemini-4-hydrogen-low",
  workerModel: "",
  language: "zh-CN",
  defaultWorkerProvider: "agy",
  masterProvider: "agy",
  providerPaths: {},
  maxConcurrentWorkers: 6,
  maxConcurrentWorkersAuto: true,
  defaultAutonomyLevel: "milestone",
  maxAutoVerifyRetries: 2,
  maxAutoOrchestratorHops: 5,
  autoSettleStalledTools: true,
};

export function createInitialAppState(): AppState {
  return {
    projects: [],
    tasks: [],
    teams: [],
    workflowRuns: [],
    backlogItems: [],
    pendingContinuations: [],
    verificationsByTask: {},
    pendingApprovals: [],
    masterMessages: [],
    settings: { ...DEFAULT_SETTINGS, providerPaths: {} },
    health: null,
    availableModels: [],
    providers: [],
    skills: [],
    masterBusy: false,
    masterStatusText: "",
    masterStream: {
      active: false,
      role: "assistant",
      text: "",
    },
    masterTrace: {
      active: false,
      steps: [],
    },
    masterContextUsage: { ...DEFAULT_MASTER_CONTEXT_USAGE },
    taskStreams: {},
    taskQueuedFollowups: {},
    toasts: [],
    previewFile: null,
  };
}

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

export interface AppStoreActions {
  setProjects: (projects: Project[]) => void;
  setTasks: (tasks: Task[]) => void;
  upsertTask: (task: Task) => void;
  patchTask: (taskId: string, patch: Partial<Task>) => void;
  removeTask: (taskId: string) => void;
  setTeams: (teams: TeamDetail[]) => void;
  setWorkflowRuns: (runs: WorkflowRun[]) => void;
  upsertWorkflowRun: (run: WorkflowRun) => void;
  removeWorkflowRun: (runId: string) => void;
  setBacklogItems: (items: BacklogItem[]) => void;
  upsertBacklogItem: (item: BacklogItem) => void;
  removeBacklogItem: (itemId: string) => void;
  setPendingContinuations: (items: PendingContinuation[]) => void;
  setTaskVerifications: (taskId: string, receipts: VerificationReceipt[]) => void;
  upsertVerificationReceipt: (receipt: VerificationReceipt) => void;
  setPendingApprovals: (approvals: PendingApproval[]) => void;
  upsertPendingApproval: (approval: PendingApproval) => void;
  removePendingApproval: (approvalId: string) => void;
  setMasterMessages: (messages: MasterMessage[]) => void;
  appendMasterMessage: (message: MasterMessage) => void;
  setSettings: (settings: AppSettings) => void;
  patchSettings: (patch: Partial<AppSettings>) => void;
  setHealth: (health: HealthStatus | null) => void;
  setAvailableModels: (models: ModelInfo[]) => void;
  setProviders: (providers: ProviderBinaryStatus[]) => void;
  setSkills: (skills: SkillDef[]) => void;
  setMasterBusy: (busyOrEvent: boolean | MasterBusyEvent, statusText?: string) => void;
  setMasterStream: (stream: MasterStreamEvent) => void;
  setMasterTrace: (trace: MasterTraceEvent) => void;
  setMasterContextUsage: (usage: MasterContextUsage) => void;
  setTaskStream: (event: TaskStreamEvent) => void;
  setTaskQueuedFollowups: (taskId: string, items: QueuedTaskFollowup[]) => void;
  pushToast: (toast: PushToastInput) => string;
  dismissToast: (id: string) => void;
  clearToasts: () => void;
  setPreviewFile: (file: PreviewFileTarget | null) => void;
  resetStore: () => void;
}

export interface AppStore extends AppStoreActions {
  getState: () => AppState;
  getInitialState: () => AppState;
  subscribe: (listener: StoreListener) => () => void;
  subscribeSelector: <T>(
    selector: (state: AppState) => T,
    listener: (next: T, prev: T) => void,
    isEqual?: EqualityFn<T>
  ) => () => void;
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
    setState((prev) => (Object.is(prev.tasks, tasks) ? prev : { ...prev, tasks }));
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
      return { ...prev, tasks: nextTasks };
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
      return { ...prev, tasks: nextTasks };
    });
  };

  const removeTask = (taskId: string) => {
    setState((prev) => {
      const exists = prev.tasks.some((t) => t.id === taskId);
      const hasStream = taskId in prev.taskStreams;
      if (!exists && !hasStream) return prev;

      let nextStreams = prev.taskStreams;
      if (hasStream) {
        nextStreams = { ...prev.taskStreams };
        delete nextStreams[taskId];
      }

      return {
        ...prev,
        tasks: exists ? prev.tasks.filter((t) => t.id !== taskId) : prev.tasks,
        taskStreams: nextStreams,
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
    setState((prev) =>
      Object.is(prev.workflowRuns, workflowRuns)
        ? prev
        : { ...prev, workflowRuns }
    );
  };

  const upsertWorkflowRun = (run: WorkflowRun) => {
    setState((prev) => {
      const idx = prev.workflowRuns.findIndex((r) => r.id === run.id);
      if (idx === -1) {
        return {
          ...prev,
          workflowRuns: [run, ...prev.workflowRuns].sort(
            (a, b) => b.updatedAt - a.updatedAt
          ),
        };
      }
      const next = prev.workflowRuns.slice();
      next[idx] = run;
      next.sort((a, b) => b.updatedAt - a.updatedAt);
      return { ...prev, workflowRuns: next };
    });
  };

  const removeWorkflowRun = (runId: string) => {
    setState((prev) => {
      if (!prev.workflowRuns.some((r) => r.id === runId)) return prev;
      return {
        ...prev,
        workflowRuns: prev.workflowRuns.filter((r) => r.id !== runId),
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
    setState((prev) =>
      Object.is(prev.pendingContinuations, pendingContinuations)
        ? prev
        : { ...prev, pendingContinuations }
    );
  };

  const setTaskVerifications = (
    taskId: string,
    receipts: VerificationReceipt[]
  ) => {
    setState((prev) => {
      const sorted = receipts
        .slice()
        .sort((a, b) => b.createdAt - a.createdAt);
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

  const setMasterBusy = (
    busyOrEvent: boolean | MasterBusyEvent,
    statusText?: string
  ) => {
    const busy = typeof busyOrEvent === "boolean" ? busyOrEvent : busyOrEvent.busy;
    const nextStatusText =
      typeof busyOrEvent === "boolean"
        ? (statusText ?? (busy ? state.masterStatusText : ""))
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
    setState((prev) => (prev.toasts.length === 0 ? prev : { ...prev, toasts: [] }));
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
    setPendingApprovals,
    upsertPendingApproval,
    removePendingApproval,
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

export const appStore: AppStore = createAppStore();

export const appStoreActions: AppStoreActions = {
  setProjects: appStore.setProjects,
  setTasks: appStore.setTasks,
  upsertTask: appStore.upsertTask,
  patchTask: appStore.patchTask,
  removeTask: appStore.removeTask,
  setTeams: appStore.setTeams,
  setWorkflowRuns: appStore.setWorkflowRuns,
  upsertWorkflowRun: appStore.upsertWorkflowRun,
  removeWorkflowRun: appStore.removeWorkflowRun,
  setBacklogItems: appStore.setBacklogItems,
  upsertBacklogItem: appStore.upsertBacklogItem,
  removeBacklogItem: appStore.removeBacklogItem,
  setPendingContinuations: appStore.setPendingContinuations,
  setTaskVerifications: appStore.setTaskVerifications,
  upsertVerificationReceipt: appStore.upsertVerificationReceipt,
  setPendingApprovals: appStore.setPendingApprovals,
  upsertPendingApproval: appStore.upsertPendingApproval,
  removePendingApproval: appStore.removePendingApproval,
  setMasterMessages: appStore.setMasterMessages,
  appendMasterMessage: appStore.appendMasterMessage,
  setSettings: appStore.setSettings,
  patchSettings: appStore.patchSettings,
  setHealth: appStore.setHealth,
  setAvailableModels: appStore.setAvailableModels,
  setProviders: appStore.setProviders,
  setSkills: appStore.setSkills,
  setMasterBusy: appStore.setMasterBusy,
  setMasterStream: appStore.setMasterStream,
  setMasterTrace: appStore.setMasterTrace,
  setMasterContextUsage: appStore.setMasterContextUsage,
  setTaskStream: appStore.setTaskStream,
  setTaskQueuedFollowups: appStore.setTaskQueuedFollowups,
  pushToast: appStore.pushToast,
  dismissToast: appStore.dismissToast,
  clearToasts: appStore.clearToasts,
  setPreviewFile: appStore.setPreviewFile,
  resetStore: appStore.resetStore,
};

/**
 * Fine-grained React 19 store selector hook backed by native useSyncExternalStore.
 * Uses shallow equality caching by default to prevent redundant re-renders.
 */
export function useAppStore(): AppState;
export function useAppStore<T>(
  selector: (state: AppState) => T,
  isEqual?: EqualityFn<T>
): T;
export function useAppStore<T = AppState>(
  selector?: (state: AppState) => T,
  isEqual: EqualityFn<T> = shallowEqual
): T {
  const selectorRef = useRef(selector);
  selectorRef.current = selector;

  const isEqualRef = useRef(isEqual);
  isEqualRef.current = isEqual;

  const cacheRef = useRef<{
    hasValue: boolean;
    state?: AppState;
    selector?: (state: AppState) => T;
    value?: T;
  }>({ hasValue: false });

  const getSnapshot = useCallback((): T => {
    const currentState = appStore.getState();
    const sel = selectorRef.current;
    if (!sel) {
      return currentState as unknown as T;
    }

    const cache = cacheRef.current;
    if (
      cache.hasValue &&
      Object.is(cache.state, currentState) &&
      Object.is(cache.selector, sel)
    ) {
      return cache.value as T;
    }

    const nextValue = sel(currentState);
    cache.state = currentState;
    cache.selector = sel;
    if (cache.hasValue && isEqualRef.current(cache.value as T, nextValue)) {
      return cache.value as T;
    }

    cache.hasValue = true;
    cache.value = nextValue;
    return nextValue;
  }, []);

  return useSyncExternalStore(appStore.subscribe, getSnapshot, getSnapshot);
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
    if (t.status === "running" || t.status === "queued") runningCount++;
    else if (t.status === "waiting_input" || t.status === "error") attentionCount++;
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
    .filter((r) => r.status !== "completed" && r.status !== "cancelled")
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
  return (
    item.status === "pending" ||
    item.status === "in_progress" ||
    item.status === "blocked"
  );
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

export function selectActiveTeams(teams: TeamDetail[]): TeamDetail[] {
  return teams.filter((t) => t.team.status !== "disbanded");
}

export function selectDisbandedTeams(teams: TeamDetail[]): TeamDetail[] {
  return teams.filter((t) => t.team.status === "disbanded");
}

export function isTeamRunning(detail: TeamDetail): boolean {
  if (detail.team.status === "disbanded") return false;
  return detail.members.some(
    (m) => m.status === "running" || m.status === "queued"
  );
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
  if (filter === "active") return detail.team.status !== "disbanded";
  if (filter === "running") return isTeamRunning(detail);
  if (filter === "done") return detail.team.status === "completed";
  if (filter === "error" || filter === "waiting_input") {
    return (
      detail.team.status === "paused" ||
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
  const rank = (d: TeamDetail) => {
    if (d.team.status === "paused") return 0;
    if (isTeamRunning(d)) return 1;
    if (d.team.status === "active") return 2;
    if (d.team.status === "completed") return 3;
    return 4;
  };

  return teams
    .filter((d) => teamMatchesFilter(d, filter, projectFilter))
    .sort((a, b) => {
      const r = rank(a) - rank(b);
      return r !== 0 ? r : b.team.updatedAt - a.team.updatedAt;
    });
}

/**
 * Resolves a MasterMessage's `relatedTaskIds` into first-class Teams + standalone Tasks.
 * - Explicit `"team:<id>"` references (from `create_team`, `post_team_message`,
 *   `disband_team`, and team convergence auto-reports) resolve directly to `TeamDetail`.
 * - Legacy member task IDs (where `task.teamId` matches a known team) automatically
 *   collapse into their parent `TeamDetail` (deduplicated) instead of rendering N
 *   separate agent cards.
 * - Standalone tasks remain in `tasks`.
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

  // When a single message references both active/live teams and disbanded teams
  // (e.g. a historical turn that disbanded an old team and created a replacement),
  // surface only the live teams so disbanded remnants do not clutter the reply.
  const hasLiveTeam = teams.some((d) => d.team.status !== "disbanded");
  const effectiveTeams = hasLiveTeam
    ? teams.filter((d) => d.team.status !== "disbanded")
    : teams;

  return { teams: effectiveTeams, tasks };
}
