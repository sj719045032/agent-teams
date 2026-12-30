import type {
  McpToolTelemetryBreakdown,
  TelemetrySummary,
} from "../../../types";

export const TelemetryTimeWindow = {
  Day: "24h",
  Week: "7d",
  Month: "30d",
  All: "all",
} as const;

export type TelemetryTimeWindow =
  (typeof TelemetryTimeWindow)[keyof typeof TelemetryTimeWindow];

export const HealthTone = {
  Healthy: "healthy",
  Warn: "warn",
  Critical: "critical",
} as const;

export type HealthTone = (typeof HealthTone)[keyof typeof HealthTone];

export const McpSortKey = {
  Calls: "calls",
  Errors: "errors",
  Latency: "latency",
} as const;

export type McpSortKey = (typeof McpSortKey)[keyof typeof McpSortKey];

const WINDOW_DURATION_MS: Record<
  Exclude<TelemetryTimeWindow, typeof TelemetryTimeWindow.All>,
  number
> = {
  [TelemetryTimeWindow.Day]: 24 * 60 * 60 * 1000,
  [TelemetryTimeWindow.Week]: 7 * 24 * 60 * 60 * 1000,
  [TelemetryTimeWindow.Month]: 30 * 24 * 60 * 60 * 1000,
};

export function computeSinceMs(
  window: TelemetryTimeWindow,
  nowMs: number = Date.now()
): number | null {
  if (window === TelemetryTimeWindow.All) return null;
  return Math.max(0, Math.floor(nowMs - WINDOW_DURATION_MS[window]));
}

export function formatDurationCompact(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0ms";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(1)}s`;
  const mins = Math.floor(secs / 60);
  const remSecs = Math.round(secs % 60);
  if (mins < 60) {
    return remSecs === 60 ? `${mins + 1}m 0s` : `${mins}m ${remSecs}s`;
  }
  const hrs = Math.floor(mins / 60);
  const remMins = mins % 60;
  return `${hrs}h ${remMins}m`;
}

export function formatTokensCompact(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return "0";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(2)}M`;
  if (tokens >= 1_000) return `${(tokens / 1_000).toFixed(1)}K`;
  return String(Math.round(tokens));
}

export function formatRatePercent(rate: number): string {
  if (!Number.isFinite(rate) || rate <= 0) return "0%";
  const clamped = Math.min(1, Math.max(0, rate));
  const pct = clamped * 100;
  return pct >= 10 || Number.isInteger(pct)
    ? `${pct.toFixed(pct >= 10 && !Number.isInteger(pct) ? 1 : 0)}%`
    : `${pct.toFixed(1)}%`;
}

export function getHealthTone(failureRate: number): HealthTone {
  if (!Number.isFinite(failureRate) || failureRate <= 0) {
    return HealthTone.Healthy;
  }
  if (failureRate < 0.15) return HealthTone.Warn;
  return HealthTone.Critical;
}

export function clampPercentWidth(ratio: number): number {
  if (!Number.isFinite(ratio) || ratio <= 0) return 0;
  return Math.min(100, Math.max(2, Math.round(ratio * 100)));
}

export function hasAnyBackendTelemetry(
  summary: TelemetrySummary | null
): boolean {
  if (!summary) return false;
  return (
    summary.totalRuns > 0 ||
    summary.worker.totalRuns > 0 ||
    summary.master.totalTurns > 0 ||
    summary.mcpTools.totalCalls > 0
  );
}

export function sortMcpToolBreakdown(
  items: McpToolTelemetryBreakdown[],
  sortBy: McpSortKey = McpSortKey.Calls
): McpToolTelemetryBreakdown[] {
  return [...items].sort((a, b) => {
    if (sortBy === McpSortKey.Errors) {
      if (b.errorCount !== a.errorCount) return b.errorCount - a.errorCount;
      if (b.failureRate !== a.failureRate) return b.failureRate - a.failureRate;
      return b.callCount - a.callCount;
    }
    if (sortBy === McpSortKey.Latency) {
      if (b.avgDurationMs !== a.avgDurationMs) {
        return b.avgDurationMs - a.avgDurationMs;
      }
      if (b.maxDurationMs !== a.maxDurationMs) {
        return b.maxDurationMs - a.maxDurationMs;
      }
      return b.callCount - a.callCount;
    }
    if (b.callCount !== a.callCount) return b.callCount - a.callCount;
    if (b.errorCount !== a.errorCount) return b.errorCount - a.errorCount;
    return a.toolName.localeCompare(b.toolName);
  });
}
