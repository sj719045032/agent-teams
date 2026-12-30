/// <reference types="vite/client" />
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { appStoreActions } from "../store/appStore";
import {
  FrontendAnomalyKind,
  createFrontendTelemetry,
  frontendTelemetry,
} from "../lib/frontendTelemetry";
import {
  HealthTone,
  McpSortKey,
  TelemetryTimeWindow,
  computeSinceMs,
  formatDurationCompact,
  formatRatePercent,
  formatTokensCompact,
  getHealthTone,
  hasAnyBackendTelemetry,
  sortMcpToolBreakdown,
} from "../components/settings/diagnostics/telemetryFormatters";
import { BackendObservabilitySection } from "../components/settings/diagnostics/BackendObservabilitySection";
import { DiagnosticBundlePreview } from "../components/settings/diagnostics/DiagnosticBundlePreview";
import { FrontendPerfSection } from "../components/settings/diagnostics/FrontendPerfSection";
import { DiagnosticsTab } from "../components/settings/DiagnosticsTab";
import type { DiagnosticExportResult, TelemetrySummary } from "../types";
import migrationsRust from "../../crates/agent-teams-core/src/migrations.rs?raw";
import diagnosticsRust from "../../crates/agent-teams-core/src/diagnostics.rs?raw";
import typesTs from "../types.ts?raw";

const SAMPLE_TELEMETRY: TelemetrySummary = {
  totalRuns: 14,
  successRuns: 12,
  errorRuns: 2,
  totalInputTokens: 48_000,
  totalOutputTokens: 16_500,
  totalTokens: 64_500,
  totalDurationMs: 280_000,
  avgDurationMs: 20_000,
  byProject: [
    {
      key: "agent-teams",
      runCount: 14,
      successCount: 12,
      errorCount: 2,
      inputTokens: 48_000,
      outputTokens: 16_500,
      totalTokens: 64_500,
      totalDurationMs: 280_000,
      avgDurationMs: 20_000,
    },
  ],
  byProvider: [
    {
      key: "agy",
      runCount: 9,
      successCount: 8,
      errorCount: 1,
      inputTokens: 32_000,
      outputTokens: 11_000,
      totalTokens: 43_000,
      totalDurationMs: 180_000,
      avgDurationMs: 20_000,
    },
    {
      key: "claude",
      runCount: 5,
      successCount: 4,
      errorCount: 1,
      inputTokens: 16_000,
      outputTokens: 5_500,
      totalTokens: 21_500,
      totalDurationMs: 100_000,
      avgDurationMs: 20_000,
    },
  ],
  byModel: [],
  worker: {
    totalRuns: 10,
    successRuns: 8,
    errorRuns: 1,
    stoppedRuns: 1,
    failureRate: 0.1,
    totalDurationMs: 240_000,
    avgDurationMs: 24_000,
    maxDurationMs: 75_000,
    totalStalls: 3,
    stalledRuns: 2,
    autoSettledRuns: 2,
    totalRetries: 4,
    retriedRuns: 2,
  },
  master: {
    totalTurns: 4,
    successTurns: 3,
    errorTurns: 1,
    cancelledTurns: 0,
    failureRate: 0.25,
    totalTokens: 12_000,
    totalDurationMs: 40_000,
    avgDurationMs: 10_000,
    maxDurationMs: 18_000,
    totalRetries: 1,
  },
  mcpTools: {
    totalCalls: 25,
    successCalls: 22,
    errorCalls: 3,
    validationErrorCalls: 2,
    failureRate: 0.12,
    totalDurationMs: 3_750,
    avgDurationMs: 150,
    maxDurationMs: 920,
    byTool: [
      {
        plane: "master",
        toolName: "dispatch_task",
        callCount: 15,
        successCount: 14,
        errorCount: 1,
        validationErrorCount: 1,
        failureRate: 1 / 15,
        totalDurationMs: 1_800,
        avgDurationMs: 120,
        maxDurationMs: 420,
      },
      {
        plane: "team",
        toolName: "team_post",
        callCount: 10,
        successCount: 8,
        errorCount: 2,
        validationErrorCount: 1,
        failureRate: 0.2,
        totalDurationMs: 1_950,
        avgDurationMs: 195,
        maxDurationMs: 920,
      },
    ],
  },
};

const SAMPLE_EXPORT: DiagnosticExportResult = {
  markdownPath: "/tmp/diag/report.md",
  jsonPath: "/tmp/diag/report.json",
  bundle: {
    system: {
      os: "macos",
      arch: "aarch64",
      family: "unix",
      appVersion: "0.1.3",
      generatedAt: "2026-12-30T00:00:00Z",
    },
    database: {
      schemaVersion: 17,
      tables: [
        { tableName: "tasks", rowCount: 42 },
        { tableName: "telemetry_runs", rowCount: 14 },
        { tableName: "telemetry_tool_calls", rowCount: 25 },
      ],
      taskStatusCounts: { done: 38, running: 2, error: 2 },
    },
    telemetry: {
      totalRuns: SAMPLE_TELEMETRY.totalRuns,
      successRuns: SAMPLE_TELEMETRY.successRuns,
      errorRuns: SAMPLE_TELEMETRY.errorRuns,
      totalInputTokens: SAMPLE_TELEMETRY.totalInputTokens,
      totalOutputTokens: SAMPLE_TELEMETRY.totalOutputTokens,
      totalTokens: SAMPLE_TELEMETRY.totalTokens,
      totalDurationMs: SAMPLE_TELEMETRY.totalDurationMs,
      avgDurationMs: SAMPLE_TELEMETRY.avgDurationMs,
      byProvider: [
        {
          provider: "agy",
          runCount: 9,
          totalTokens: 43_000,
          totalDurationMs: 180_000,
        },
      ],
      worker: SAMPLE_TELEMETRY.worker,
      master: SAMPLE_TELEMETRY.master,
      mcpTools: SAMPLE_TELEMETRY.mcpTools,
    },
    providers: {},
    recentLogs: [
      "[INFO] telemetry initialized",
      "[WARN] watchdog auto-settled stalled tool",
    ],
    logSource: "~/Library/Logs/agent-teams.log",
    logTotalLinesRead: 250,
  },
};

afterEach(() => {
  appStoreActions.resetStore();
  frontendTelemetry.clear();
});

describe("telemetryFormatters", () => {
  it("computes time window cutoffs accurately", () => {
    const now = 1_800_000_000_000;
    expect(computeSinceMs(TelemetryTimeWindow.All, now)).toBeNull();
    expect(computeSinceMs(TelemetryTimeWindow.Day, now)).toBe(
      now - 24 * 60 * 60 * 1000
    );
    expect(computeSinceMs(TelemetryTimeWindow.Week, now)).toBe(
      now - 7 * 24 * 60 * 60 * 1000
    );
    expect(computeSinceMs(TelemetryTimeWindow.Month, now)).toBe(
      now - 30 * 24 * 60 * 60 * 1000
    );
  });

  it("formats durations, tokens, and failure rates cleanly across edge values", () => {
    expect(formatDurationCompact(0)).toBe("0ms");
    expect(formatDurationCompact(Number.NaN)).toBe("0ms");
    expect(formatDurationCompact(450)).toBe("450ms");
    expect(formatDurationCompact(12_500)).toBe("12.5s");
    expect(formatDurationCompact(59_950)).toBe("60.0s");
    expect(formatDurationCompact(119_900)).toBe("2m 0s");
    expect(formatDurationCompact(3_900_000)).toBe("1h 5m");

    expect(formatTokensCompact(0)).toBe("0");
    expect(formatTokensCompact(820)).toBe("820");
    expect(formatTokensCompact(64_500)).toBe("64.5K");
    expect(formatTokensCompact(2_450_000)).toBe("2.45M");

    expect(formatRatePercent(0)).toBe("0%");
    expect(formatRatePercent(0.0667)).toBe("6.7%");
    expect(formatRatePercent(0.25)).toBe("25%");
    expect(formatRatePercent(0.125)).toBe("12.5%");
    expect(formatRatePercent(1.4)).toBe("100%");
  });

  it("classifies health tones and sorts MCP breakdown by calls, errors, or latency", () => {
    expect(getHealthTone(0)).toBe(HealthTone.Healthy);
    expect(getHealthTone(0.1)).toBe(HealthTone.Warn);
    expect(getHealthTone(0.15)).toBe(HealthTone.Critical);

    const byCalls = sortMcpToolBreakdown(
      SAMPLE_TELEMETRY.mcpTools.byTool,
      McpSortKey.Calls
    );
    expect(byCalls[0].toolName).toBe("dispatch_task");

    const byErrors = sortMcpToolBreakdown(
      SAMPLE_TELEMETRY.mcpTools.byTool,
      McpSortKey.Errors
    );
    expect(byErrors[0].toolName).toBe("team_post");

    const byLatency = sortMcpToolBreakdown(
      SAMPLE_TELEMETRY.mcpTools.byTool,
      McpSortKey.Latency
    );
    expect(byLatency[0].toolName).toBe("team_post");
  });

  it("detects telemetry presence even when only MCP calls were recorded", () => {
    expect(hasAnyBackendTelemetry(null)).toBe(false);
    const mcpOnly: TelemetrySummary = {
      ...SAMPLE_TELEMETRY,
      totalRuns: 0,
      worker: { ...SAMPLE_TELEMETRY.worker, totalRuns: 0 },
      master: { ...SAMPLE_TELEMETRY.master, totalTurns: 0 },
    };
    expect(hasAnyBackendTelemetry(mcpOnly)).toBe(true);
  });
});

describe("Diagnostics & Observability UI components", () => {
  it("renders Master, Worker, MCP, and Provider panels in BackendObservabilitySection", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(BackendObservabilitySection, {
          telemetry: SAMPLE_TELEMETRY,
          loading: false,
          error: null,
          timeWindow: TelemetryTimeWindow.Week,
          exportingDiag: false,
          logFile: "/Users/demo/.agent-teams/app.log",
          onChangeTimeWindow: () => {},
          onRefresh: () => {},
          onExportDiagnostics: async () => {},
        }),
      })
    );

    expect(html).toContain("总控编排");
    expect(html).toContain("子 Agent 执行");
    expect(html).toContain("MCP 工具调用");
    expect(html).toContain("64.5K");
    expect(html).toContain("25%");
    expect(html).toContain("dispatch_task");
    expect(html).toContain("team_post");
    expect(html).toContain("agy");
    expect(html).toContain("claude");
    expect(html).toContain("7 天");
  });

  it("renders exported bundle snapshot in DiagnosticBundlePreview", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(DiagnosticBundlePreview, {
          result: SAMPLE_EXPORT,
        }),
      })
    );

    expect(html).toContain("Sanitized Diagnostic Snapshot Ready");
    expect(html).toContain("/tmp/diag/report.md");
    expect(html).toContain("/tmp/diag/report.json");
    expect(html).toContain("Schema v17 · 3 tables · 81 rows");
    expect(html).toContain("done:38");
    expect(html).toContain("250 read");
  });

  it("renders FrontendPerfSection with IPC metrics, slow renders, and error boundary anomalies", () => {
    const store = createFrontendTelemetry({ now: () => 1_700_000_000_000 });
    store.recordIpcCall({ command: "list_tasks", durationMs: 25, ok: true });
    store.recordIpcCall({
      command: "get_task_diff",
      durationMs: 2200,
      ok: true,
    });
    store.recordRenderTiming({ id: "MasterWorkspace", actualDurationMs: 68 });
    store.recordError({
      kind: FrontendAnomalyKind.RenderError,
      source: "TaskArtifactDrawer",
      error: new Error("null diff entry"),
    });

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(FrontendPerfSection, {
          snapshotOverride: store.getSnapshot(),
        }),
      })
    );

    expect(html).toContain("Frontend Performance");
    expect(html).toContain("get_task_diff");
    expect(html).toContain("TaskArtifactDrawer");
    expect(html).toContain("null diff entry");
    expect(html).toContain("Slow IPC");
    expect(html).toContain("Slow Render");
    expect(html).toContain("Render Error");
  });

  it("composes backend observability, bundle preview, and frontend perf in DiagnosticsTab", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(DiagnosticsTab, {
          telemetry: SAMPLE_TELEMETRY,
          telemetryWindow: TelemetryTimeWindow.All,
          exportingDiag: false,
          lastExportResult: SAMPLE_EXPORT,
          onExportDiagnostics: async () => {},
          onResetMaster: async () => {},
        }),
      })
    );

    expect(html).toContain("可观测性与系统诊断");
    expect(html).toContain("脱敏诊断快照已生成");
    expect(html).toContain("前端性能与错误边界");
    expect(html).toContain("开启新会话");
  });

  it("renders empty, loading, error, and auto-settled-only states cleanly in BackendObservabilitySection", () => {
    const emptyHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(BackendObservabilitySection, {
          telemetry: null,
          loading: false,
          error: "database is locked",
          timeWindow: TelemetryTimeWindow.Day,
          exportingDiag: false,
          onChangeTimeWindow: () => {},
          onRefresh: () => {},
          onExportDiagnostics: async () => {},
        }),
      })
    );
    expect(emptyHtml).toContain("No telemetry runs recorded in this time window");
    expect(emptyHtml).toContain("database is locked");

    const autoSettledOnly: TelemetrySummary = {
      ...SAMPLE_TELEMETRY,
      worker: {
        ...SAMPLE_TELEMETRY.worker,
        totalStalls: 0,
        stalledRuns: 0,
        autoSettledRuns: 3,
      },
    };
    const autoSettledHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(BackendObservabilitySection, {
          telemetry: autoSettledOnly,
          loading: false,
          error: null,
          timeWindow: TelemetryTimeWindow.All,
          exportingDiag: false,
          onChangeTimeWindow: () => {},
          onRefresh: () => {},
          onExportDiagnostics: async () => {},
        }),
      })
    );
    expect(autoSettledHtml).toContain("(3⚡)");
  });

  it("renders clean healthy empty state in FrontendPerfSection when no anomalies occurred", () => {
    const emptyStore = createFrontendTelemetry();
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(FrontendPerfSection, {
          snapshotOverride: emptyStore.getSnapshot(),
        }),
      })
    );
    expect(html).toContain(
      "No slow IPC calls, janky renders, or frontend crashes recorded in this session."
    );
    expect(html).toContain("Healthy");
    expect(html).not.toContain("Clear Session");
  });
});

function snakeToCamel(input: string): string {
  return input.replace(/_([a-z0-9])/g, (_, ch: string) => ch.toUpperCase());
}

function extractRustStructFields(source: string, structName: string): string[] {
  const re = new RegExp(`pub\\s+struct\\s+${structName}\\s*\\{([\\s\\S]*?)\\n\\}`);
  const match = source.match(re);
  if (!match) return [];
  const fields: string[] = [];
  for (const line of match[1].split("\n")) {
    const m = line.match(/^\s*pub\s+([a-z0-9_]+)\s*:/);
    if (m) fields.push(snakeToCamel(m[1]));
  }
  return fields.sort();
}

function extractTsInterfaceFields(source: string, ifaceName: string): string[] {
  const re = new RegExp(
    `export\\s+interface\\s+${ifaceName}\\s*\\{([\\s\\S]*?)\\n\\}`
  );
  const match = source.match(re);
  if (!match) return [];
  const fields: string[] = [];
  for (const line of match[1].split("\n")) {
    const m = line.match(/^\s*([a-zA-Z0-9_]+)\??\s*:/);
    if (m) fields.push(m[1]);
  }
  return fields.sort();
}

describe("Observability contract parity (Rust <-> TypeScript)", () => {
  it("keeps TelemetrySummary and sub-stats fields 100% aligned between migrations.rs and src/types.ts", () => {
    const structs = [
      "TelemetryBreakdown",
      "WorkerTelemetryStats",
      "MasterTelemetryStats",
      "McpToolTelemetryBreakdown",
      "McpTelemetryStats",
      "TelemetrySummary",
    ];
    for (const name of structs) {
      const rustFields = extractRustStructFields(migrationsRust, name);
      const tsFields = extractTsInterfaceFields(typesTs, name);
      expect(rustFields.length, `${name} should exist in migrations.rs`).toBeGreaterThan(0);
      expect(tsFields, `${name} fields should match Rust serde(camelCase)`).toEqual(rustFields);
    }
  });

  it("keeps DiagnosticExportResult & DiagnosticBundle fields 100% aligned between diagnostics.rs and src/types.ts", () => {
    const structs = [
      "SystemInfo",
      "DbTableStats",
      "DbDiagnosticStats",
      "ProviderTelemetryStat",
      "TelemetryDiagnosticStats",
      "DiagnosticBundle",
      "DiagnosticExportResult",
    ];
    for (const name of structs) {
      const rustFields = extractRustStructFields(diagnosticsRust, name);
      const tsFields = extractTsInterfaceFields(typesTs, name);
      expect(rustFields.length, `${name} should exist in diagnostics.rs`).toBeGreaterThan(0);
      expect(tsFields, `${name} fields should match Rust serde(camelCase)`).toEqual(rustFields);
    }
  });
});
