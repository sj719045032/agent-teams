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
  TaskCiState,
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

export interface TaskArchivePreflightCacheMeta {
  fingerprint: string;
  fetchedAt: number;
}

export interface TaskArchivePreflightUpsertInput {
  preflight: TaskArchivePreflight;
  fingerprint: string;
  fetchedAt?: number;
}

export interface AppState {
  projects: Project[];
  tasks: Task[];
  teams: TeamDetail[];
  workflowRuns: WorkflowRun[];
  backlogItems: BacklogItem[];
  pendingContinuations: PendingContinuation[];
  verificationsByTask: Record<string, VerificationReceipt[]>;
  ciStatesByTask: Record<string, TaskCiState>;
  taskArchivePreflights: Record<string, TaskArchivePreflight>;
  taskArchivePreflightMeta: Record<string, TaskArchivePreflightCacheMeta>;
  pendingApprovals: PendingApproval[];
  attentionInbox: AttentionInboxSnapshot | null;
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
    ciStatesByTask: {},
    taskArchivePreflights: {},
    taskArchivePreflightMeta: {},
    pendingApprovals: [],
    attentionInbox: null,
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
  setTaskCiStates: (states: TaskCiState[]) => void;
  upsertTaskCiState: (ciState: TaskCiState) => void;
  removeTaskCiState: (taskId: string) => void;
  upsertTaskArchivePreflights: (entries: TaskArchivePreflightUpsertInput[]) => void;
  removeTaskArchivePreflight: (taskId: string) => void;
  setPendingApprovals: (approvals: PendingApproval[]) => void;
  upsertPendingApproval: (approval: PendingApproval) => void;
  removePendingApproval: (approvalId: string) => void;
  setAttentionInbox: (snapshot: AttentionInboxSnapshot) => void;
  removeAttentionItem: (itemId: string) => void;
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
