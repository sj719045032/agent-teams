import {
  ALERT_COOLDOWN_MS,
  DEFAULT_SLOW_IPC_THRESHOLD_MS,
  DEFAULT_SLOW_RENDER_THRESHOLD_MS,
  FrontendAnomalyKind,
  LONG_RUNNING_IPC_COMMANDS,
  LONG_RUNNING_IPC_THRESHOLD_MS,
  MAX_ANOMALY_EVENTS,
  MAX_ERROR_EVENTS,
  SEVERE_SLOW_IPC_ALERT_MS,
  type AnomalyAlertListener,
  type FrontendAnomalyEvent,
  type FrontendErrorRecord,
  type FrontendTelemetryOptions,
  type FrontendTelemetrySnapshot,
  type IpcCommandMetric,
  type RenderProfilerMetric,
} from "./frontendTelemetryTypes";

export {
  ALERT_COOLDOWN_MS,
  DEFAULT_SLOW_IPC_THRESHOLD_MS,
  DEFAULT_SLOW_RENDER_THRESHOLD_MS,
  FrontendAnomalyKind,
  LONG_RUNNING_IPC_COMMANDS,
  LONG_RUNNING_IPC_THRESHOLD_MS,
  MAX_ANOMALY_EVENTS,
  MAX_ERROR_EVENTS,
  SEVERE_SLOW_IPC_ALERT_MS,
  type AnomalyAlertListener,
  type FrontendAnomalyEvent,
  type FrontendErrorRecord,
  type FrontendTelemetryOptions,
  type FrontendTelemetrySnapshot,
  type IpcCommandMetric,
  type RenderProfilerMetric,
};

function safePerfNow(): number {
  if (typeof performance !== "undefined" && typeof performance.now === "function") {
    return performance.now();
  }
  return Date.now();
}

function truncateText(raw: string, maxLen = 220): string {
  const normalized = raw.replace(/\s+/g, " ").trim();
  if (normalized.length <= maxLen) return normalized;
  return `${normalized.slice(0, maxLen - 1)}…`;
}

function formatErrorMessage(err: unknown): string {
  if (err instanceof Error) {
    return truncateText(err.message || err.name || "Unknown error");
  }
  if (typeof err === "string") {
    return truncateText(err || "Unknown error");
  }
  try {
    const serialized = JSON.stringify(err);
    return truncateText(serialized ?? String(err));
  } catch {
    return truncateText(String(err));
  }
}

export function getIpcSlowThresholdMs(
  command: string,
  slowIpcThresholdMs = DEFAULT_SLOW_IPC_THRESHOLD_MS,
  longRunningIpcThresholdMs = LONG_RUNNING_IPC_THRESHOLD_MS
): number {
  return LONG_RUNNING_IPC_COMMANDS.has(command)
    ? longRunningIpcThresholdMs
    : slowIpcThresholdMs;
}

export function createFrontendTelemetry(options: FrontendTelemetryOptions = {}) {
  const slowIpcThresholdMs =
    options.slowIpcThresholdMs ?? DEFAULT_SLOW_IPC_THRESHOLD_MS;
  const longRunningIpcThresholdMs =
    options.longRunningIpcThresholdMs ?? LONG_RUNNING_IPC_THRESHOLD_MS;
  const severeSlowIpcAlertMs =
    options.severeSlowIpcAlertMs ?? SEVERE_SLOW_IPC_ALERT_MS;
  const slowRenderThresholdMs =
    options.slowRenderThresholdMs ?? DEFAULT_SLOW_RENDER_THRESHOLD_MS;
  const alertCooldownMs = options.alertCooldownMs ?? ALERT_COOLDOWN_MS;
  const nowFn = options.now ?? (() => Date.now());
  const perfNowFn = options.perfNow ?? safePerfNow;

  let seq = 0;
  let dirty = false;
  let startedAt = nowFn();
  let totalIpcCalls = 0;
  let ipcErrorCount = 0;
  let slowIpcCount = 0;
  let totalIpcDurationMs = 0;
  let maxIpcDurationMs = 0;
  let totalRenderCommits = 0;
  let slowRenderCount = 0;
  let maxRenderDurationMs = 0;

  const ipcMap = new Map<string, IpcCommandMetric>();
  const renderMap = new Map<string, RenderProfilerMetric>();
  const errors: FrontendErrorRecord[] = [];
  const anomalies: FrontendAnomalyEvent[] = [];
  const lastAlertAtByKey = new Map<string, number>();

  const listeners = new Set<() => void>();
  const alertListeners = new Set<AnomalyAlertListener>();

  const buildSnapshot = (): FrontendTelemetrySnapshot => {
    const ipcByCommand = Array.from(ipcMap.values()).sort((a, b) => {
      if (b.errorCount !== a.errorCount) return b.errorCount - a.errorCount;
      if (b.slowCount !== a.slowCount) return b.slowCount - a.slowCount;
      if (b.maxDurationMs !== a.maxDurationMs) {
        return b.maxDurationMs - a.maxDurationMs;
      }
      return b.callCount - a.callCount;
    });

    const rendersById = Array.from(renderMap.values()).sort((a, b) => {
      if (b.slowCommitCount !== a.slowCommitCount) {
        return b.slowCommitCount - a.slowCommitCount;
      }
      return b.maxDurationMs - a.maxDurationMs;
    });

    return {
      startedAt,
      totalIpcCalls,
      ipcErrorCount,
      slowIpcCount,
      ipcFailureRate: totalIpcCalls > 0 ? ipcErrorCount / totalIpcCalls : 0,
      avgIpcDurationMs:
        totalIpcCalls > 0 ? Math.round(totalIpcDurationMs / totalIpcCalls) : 0,
      maxIpcDurationMs: Math.round(maxIpcDurationMs),
      ipcByCommand,
      totalRenderCommits,
      slowRenderCount,
      maxRenderDurationMs: Math.round(maxRenderDurationMs * 10) / 10,
      rendersById,
      errorCount: errors.length,
      errors: [...errors],
      anomalies: [...anomalies],
    };
  };

  let snapshot: FrontendTelemetrySnapshot = buildSnapshot();

  const emitChange = () => {
    if (listeners.size === 0) {
      dirty = true;
      return;
    }
    dirty = false;
    snapshot = buildSnapshot();
    for (const listener of listeners) {
      listener();
    }
  };

  const flush = () => {
    if (!dirty) return;
    dirty = false;
    snapshot = buildSnapshot();
    for (const listener of listeners) {
      listener();
    }
  };

  const pushAnomaly = (
    event: Omit<FrontendAnomalyEvent, "id">,
    emitAlert: boolean
  ) => {
    const record: FrontendAnomalyEvent = {
      ...event,
      id: `anom-${++seq}`,
    };
    anomalies.unshift(record);
    if (anomalies.length > MAX_ANOMALY_EVENTS) {
      anomalies.length = MAX_ANOMALY_EVENTS;
    }

    if (emitAlert && alertListeners.size > 0) {
      const cooldownKey = `${record.kind}:${record.source}`;
      const lastAt = lastAlertAtByKey.get(cooldownKey) ?? -Infinity;
      if (record.timestamp - lastAt >= alertCooldownMs) {
        lastAlertAtByKey.set(cooldownKey, record.timestamp);
        for (const fn of alertListeners) {
          fn(record);
        }
      }
    }
  };

  const recordIpcCall = (params: {
    command: string;
    durationMs: number;
    ok: boolean;
    error?: unknown;
    timestamp?: number;
  }) => {
    const durationMs = Math.max(0, Number.isFinite(params.durationMs) ? params.durationMs : 0);
    const roundedMs = Math.round(durationMs);
    const ts = params.timestamp ?? nowFn();
    const threshold = getIpcSlowThresholdMs(
      params.command,
      slowIpcThresholdMs,
      longRunningIpcThresholdMs
    );
    const isSlow = durationMs >= threshold;
    const isInteractive = !LONG_RUNNING_IPC_COMMANDS.has(params.command);

    totalIpcCalls += 1;
    totalIpcDurationMs += durationMs;
    if (durationMs > maxIpcDurationMs) maxIpcDurationMs = durationMs;
    if (!params.ok) ipcErrorCount += 1;
    if (isSlow) slowIpcCount += 1;

    const existing = ipcMap.get(params.command);
    const errMsg = params.ok ? null : formatErrorMessage(params.error);

    if (existing) {
      const nextCalls = existing.callCount + 1;
      const nextErrors = existing.errorCount + (params.ok ? 0 : 1);
      const nextSlow = existing.slowCount + (isSlow ? 1 : 0);
      const nextTotalDuration = existing.totalDurationMs + durationMs;
      ipcMap.set(params.command, {
        command: params.command,
        callCount: nextCalls,
        errorCount: nextErrors,
        slowCount: nextSlow,
        totalDurationMs: nextTotalDuration,
        avgDurationMs: Math.round(nextTotalDuration / nextCalls),
        maxDurationMs: Math.round(Math.max(existing.maxDurationMs, durationMs)),
        lastDurationMs: roundedMs,
        failureRate: nextErrors / nextCalls,
        lastCalledAt: ts,
        lastError: errMsg ?? existing.lastError,
      });
    } else {
      ipcMap.set(params.command, {
        command: params.command,
        callCount: 1,
        errorCount: params.ok ? 0 : 1,
        slowCount: isSlow ? 1 : 0,
        totalDurationMs: durationMs,
        avgDurationMs: roundedMs,
        maxDurationMs: roundedMs,
        lastDurationMs: roundedMs,
        failureRate: params.ok ? 0 : 1,
        lastCalledAt: ts,
        lastError: errMsg,
      });
    }

    if (!params.ok) {
      pushAnomaly(
        {
          kind: FrontendAnomalyKind.IpcError,
          source: params.command,
          message: errMsg ?? "IPC call failed",
          durationMs: roundedMs,
          thresholdMs: null,
          timestamp: ts,
        },
        false
      );
    } else if (isSlow) {
      const shouldAlert = isInteractive && durationMs >= severeSlowIpcAlertMs;
      pushAnomaly(
        {
          kind: FrontendAnomalyKind.SlowIpc,
          source: params.command,
          message: `${params.command} took ${roundedMs}ms`,
          durationMs: roundedMs,
          thresholdMs: threshold,
          timestamp: ts,
        },
        shouldAlert
      );
    }

    emitChange();
  };

  const trackIpcInvoke = async <T>(
    command: string,
    executor: () => Promise<T>
  ): Promise<T> => {
    const start = perfNowFn();
    try {
      const result = await executor();
      recordIpcCall({
        command,
        durationMs: perfNowFn() - start,
        ok: true,
      });
      return result;
    } catch (error) {
      recordIpcCall({
        command,
        durationMs: perfNowFn() - start,
        ok: false,
        error,
      });
      throw error;
    }
  };

  const recordRenderTiming = (params: {
    id: string;
    actualDurationMs: number;
    phase?: string;
    timestamp?: number;
  }) => {
    const durationMs = Math.max(
      0,
      Number.isFinite(params.actualDurationMs) ? params.actualDurationMs : 0
    );
    const ts = params.timestamp ?? nowFn();
    const isSlow = durationMs >= slowRenderThresholdMs;

    totalRenderCommits += 1;
    if (durationMs > maxRenderDurationMs) maxRenderDurationMs = durationMs;
    if (isSlow) slowRenderCount += 1;

    const existing = renderMap.get(params.id);
    if (existing) {
      const nextCount = existing.commitCount + 1;
      const nextTotal = existing.totalDurationMs + durationMs;
      renderMap.set(params.id, {
        id: params.id,
        commitCount: nextCount,
        slowCommitCount: existing.slowCommitCount + (isSlow ? 1 : 0),
        totalDurationMs: nextTotal,
        avgDurationMs: Math.round((nextTotal / nextCount) * 10) / 10,
        maxDurationMs:
          Math.round(Math.max(existing.maxDurationMs, durationMs) * 10) / 10,
        lastDurationMs: Math.round(durationMs * 10) / 10,
        lastCommitAt: ts,
      });
    } else {
      const rounded = Math.round(durationMs * 10) / 10;
      renderMap.set(params.id, {
        id: params.id,
        commitCount: 1,
        slowCommitCount: isSlow ? 1 : 0,
        totalDurationMs: durationMs,
        avgDurationMs: rounded,
        maxDurationMs: rounded,
        lastDurationMs: rounded,
        lastCommitAt: ts,
      });
    }

    if (isSlow) {
      pushAnomaly(
        {
          kind: FrontendAnomalyKind.SlowRender,
          source: params.id,
          message: `${params.id} (${params.phase ?? "update"}) rendered in ${Math.round(durationMs)}ms`,
          durationMs: Math.round(durationMs),
          thresholdMs: slowRenderThresholdMs,
          timestamp: ts,
        },
        false
      );
      emitChange();
    } else {
      // Mark dirty without notifying subscribers on fast commits to avoid
      // React Profiler -> subscriber re-render loops during hot streaming.
      dirty = true;
    }
  };

  const recordError = (params: {
    kind: typeof FrontendAnomalyKind.RenderError | typeof FrontendAnomalyKind.RuntimeError;
    source: string;
    error: unknown;
    componentStack?: string | null;
    timestamp?: number;
  }) => {
    const ts = params.timestamp ?? nowFn();
    const message = formatErrorMessage(params.error);
    const stackSource =
      params.componentStack?.trim() ||
      (params.error instanceof Error ? params.error.stack?.trim() : null) ||
      null;
    const stackPreview = stackSource
      ? truncateText(stackSource.split("\n").slice(0, 4).join(" | "), 320)
      : null;

    const record: FrontendErrorRecord = {
      id: `err-${++seq}`,
      kind: params.kind,
      source: params.source || "unknown",
      message,
      stackPreview,
      timestamp: ts,
    };

    errors.unshift(record);
    if (errors.length > MAX_ERROR_EVENTS) {
      errors.length = MAX_ERROR_EVENTS;
    }

    pushAnomaly(
      {
        kind: params.kind,
        source: record.source,
        message,
        durationMs: null,
        thresholdMs: null,
        timestamp: ts,
      },
      params.kind === FrontendAnomalyKind.RenderError
    );

    emitChange();
  };

  const clear = () => {
    startedAt = nowFn();
    totalIpcCalls = 0;
    ipcErrorCount = 0;
    slowIpcCount = 0;
    totalIpcDurationMs = 0;
    maxIpcDurationMs = 0;
    totalRenderCommits = 0;
    slowRenderCount = 0;
    maxRenderDurationMs = 0;
    ipcMap.clear();
    renderMap.clear();
    errors.length = 0;
    anomalies.length = 0;
    lastAlertAtByKey.clear();
    emitChange();
  };

  const getSnapshot = () => {
    if (dirty && listeners.size === 0) {
      dirty = false;
      snapshot = buildSnapshot();
    }
    return snapshot;
  };

  const subscribe = (listener: () => void) => {
    // Only materialize deferred snapshot when transitioning from 0 -> 1 subscribers
    // so existing subscribers never see a torn snapshot without notification.
    if (listeners.size === 0 && dirty) {
      dirty = false;
      snapshot = buildSnapshot();
    }
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };

  const onAnomalyAlert = (listener: AnomalyAlertListener) => {
    alertListeners.add(listener);
    return () => {
      alertListeners.delete(listener);
    };
  };

  return {
    getSnapshot,
    subscribe,
    onAnomalyAlert,
    recordIpcCall,
    trackIpcInvoke,
    recordRenderTiming,
    recordError,
    flush,
    clear,
  };
}

export type FrontendTelemetryStore = ReturnType<typeof createFrontendTelemetry>;

export const frontendTelemetry = createFrontendTelemetry();

export function trackIpcInvoke<T>(
  command: string,
  executor: () => Promise<T>
): Promise<T> {
  return frontendTelemetry.trackIpcInvoke(command, executor);
}

let globalErrorCaptureDisposer: (() => void) | null = null;

/**
 * Installs idempotent window-level error & unhandled rejection listeners
 * that feed runtime crashes into frontendTelemetry.
 */
export function installGlobalErrorCapture(
  store: FrontendTelemetryStore = frontendTelemetry
): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  if (globalErrorCaptureDisposer && store === frontendTelemetry) {
    return globalErrorCaptureDisposer;
  }

  const onWindowError = (event: ErrorEvent) => {
    const source = event.filename
      ? `${event.filename.split("/").pop() ?? event.filename}:${event.lineno}`
      : "window.onerror";
    store.recordError({
      kind: FrontendAnomalyKind.RuntimeError,
      source,
      error: event.error ?? event.message ?? "Unhandled window error",
    });
  };

  const onUnhandledRejection = (event: PromiseRejectionEvent) => {
    store.recordError({
      kind: FrontendAnomalyKind.RuntimeError,
      source: "unhandledrejection",
      error: event.reason ?? "Unhandled promise rejection",
    });
  };

  window.addEventListener("error", onWindowError);
  window.addEventListener("unhandledrejection", onUnhandledRejection);

  const dispose = () => {
    window.removeEventListener("error", onWindowError);
    window.removeEventListener("unhandledrejection", onUnhandledRejection);
    if (store === frontendTelemetry) {
      globalErrorCaptureDisposer = null;
    }
  };

  if (store === frontendTelemetry) {
    globalErrorCaptureDisposer = dispose;
  }
  return dispose;
}
