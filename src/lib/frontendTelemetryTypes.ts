export const FrontendAnomalyKind = {
  SlowIpc: "slow_ipc",
  IpcError: "ipc_error",
  SlowRender: "slow_render",
  RenderError: "render_error",
  RuntimeError: "runtime_error",
} as const;

export type FrontendAnomalyKind =
  (typeof FrontendAnomalyKind)[keyof typeof FrontendAnomalyKind];

export const DEFAULT_SLOW_IPC_THRESHOLD_MS = 1500;
export const LONG_RUNNING_IPC_THRESHOLD_MS = 10_000;
export const SEVERE_SLOW_IPC_ALERT_MS = 3000;
export const DEFAULT_SLOW_RENDER_THRESHOLD_MS = 50;
export const MAX_ANOMALY_EVENTS = 40;
export const MAX_ERROR_EVENTS = 25;
export const ALERT_COOLDOWN_MS = 30_000;

/**
 * Commands expected to involve AI turns, git network I/O, CLI probing, or file exports.
 * They still record full latency metrics, but use a higher threshold before being flagged as slow.
 */
export const LONG_RUNNING_IPC_COMMANDS: ReadonlySet<string> = new Set([
  "send_master_message",
  "compact_master_context",
  "dispatch_task",
  "run_task_verification",
  "deliver_task",
  "create_task_pr",
  "update_task_pr",
  "push_task_branch",
  "merge_task_worktree",
  "cleanup_task_worktree",
  "get_task_git_context",
  "disband_team",
  "export_diagnostics",
  "detect_providers",
  "list_available_models",
  "resume_interrupted_work",
  "run_worktree_gc",
]);

export interface IpcCommandMetric {
  command: string;
  callCount: number;
  errorCount: number;
  slowCount: number;
  totalDurationMs: number;
  avgDurationMs: number;
  maxDurationMs: number;
  lastDurationMs: number;
  failureRate: number;
  lastCalledAt: number;
  lastError: string | null;
}

export interface RenderProfilerMetric {
  id: string;
  commitCount: number;
  slowCommitCount: number;
  totalDurationMs: number;
  avgDurationMs: number;
  maxDurationMs: number;
  lastDurationMs: number;
  lastCommitAt: number;
}

export interface FrontendAnomalyEvent {
  id: string;
  kind: FrontendAnomalyKind;
  source: string;
  message: string;
  durationMs: number | null;
  thresholdMs: number | null;
  timestamp: number;
}

export interface FrontendErrorRecord {
  id: string;
  kind:
    | typeof FrontendAnomalyKind.RenderError
    | typeof FrontendAnomalyKind.RuntimeError;
  source: string;
  message: string;
  stackPreview: string | null;
  timestamp: number;
}

export interface FrontendTelemetrySnapshot {
  startedAt: number;
  totalIpcCalls: number;
  ipcErrorCount: number;
  slowIpcCount: number;
  ipcFailureRate: number;
  avgIpcDurationMs: number;
  maxIpcDurationMs: number;
  ipcByCommand: IpcCommandMetric[];
  totalRenderCommits: number;
  slowRenderCount: number;
  maxRenderDurationMs: number;
  rendersById: RenderProfilerMetric[];
  errorCount: number;
  errors: FrontendErrorRecord[];
  anomalies: FrontendAnomalyEvent[];
}

export interface FrontendTelemetryOptions {
  slowIpcThresholdMs?: number;
  longRunningIpcThresholdMs?: number;
  severeSlowIpcAlertMs?: number;
  slowRenderThresholdMs?: number;
  alertCooldownMs?: number;
  now?: () => number;
  perfNow?: () => number;
}

export type AnomalyAlertListener = (event: FrontendAnomalyEvent) => void;
