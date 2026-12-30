import React, { useMemo } from "react";
import {
  Activity,
  Bot,
  Cpu,
  Download,
  Loader2,
  RefreshCw,
  Wrench,
} from "lucide-react";
import type { TelemetrySummary } from "../../../types";
import { useI18n } from "../../../i18n";
import {
  HealthTone,
  TelemetryTimeWindow,
  clampPercentWidth,
  formatDurationCompact,
  formatRatePercent,
  formatTokensCompact,
  getHealthTone,
  hasAnyBackendTelemetry,
} from "./telemetryFormatters";
import { McpToolBreakdownTable } from "./McpToolBreakdownTable";

interface BackendObservabilitySectionProps {
  telemetry: TelemetrySummary | null;
  loading: boolean;
  error: string | null;
  timeWindow: TelemetryTimeWindow;
  exportingDiag: boolean;
  logFile?: string;
  onChangeTimeWindow: (next: TelemetryTimeWindow) => void;
  onRefresh: () => void;
  onExportDiagnostics: () => Promise<void>;
}

const TONE_BADGE_CLASS: Record<HealthTone, string> = {
  [HealthTone.Healthy]:
    "bg-emerald-500/15 text-emerald-300 border-emerald-400/25",
  [HealthTone.Warn]: "bg-amber-500/15 text-amber-300 border-amber-400/25",
  [HealthTone.Critical]: "bg-rose-500/15 text-rose-300 border-rose-400/25",
};

const TONE_BAR_CLASS: Record<HealthTone, string> = {
  [HealthTone.Healthy]: "bg-emerald-400/80",
  [HealthTone.Warn]: "bg-amber-400/80",
  [HealthTone.Critical]: "bg-rose-400/80",
};

export const BackendObservabilitySection: React.FC<
  BackendObservabilitySectionProps
> = ({
  telemetry,
  loading,
  error,
  timeWindow,
  exportingDiag,
  logFile,
  onChangeTimeWindow,
  onRefresh,
  onExportDiagnostics,
}) => {
  const { t } = useI18n();
  const hasData = hasAnyBackendTelemetry(telemetry);

  const maxProviderRuns = useMemo(() => {
    if (!telemetry || telemetry.byProvider.length === 0) return 1;
    return Math.max(1, ...telemetry.byProvider.map((p) => p.runCount));
  }, [telemetry]);

  const windowOptions: Array<{ id: TelemetryTimeWindow; label: string }> = [
    { id: TelemetryTimeWindow.Day, label: t("settings.diagnostics.window24h") },
    { id: TelemetryTimeWindow.Week, label: t("settings.diagnostics.window7d") },
    { id: TelemetryTimeWindow.Month, label: t("settings.diagnostics.window30d") },
    { id: TelemetryTimeWindow.All, label: t("settings.diagnostics.windowAll") },
  ];

  const renderRateBar = (rate: number) => {
    const tone = getHealthTone(rate);
    const widthPct = rate > 0 ? clampPercentWidth(rate) : 0;
    return (
      <div className="space-y-1">
        <div className="flex items-center justify-between text-[11px]">
          <span className="text-slate-400">
            {t("settings.diagnostics.failureRate")}
          </span>
          <span
            className={`px-1.5 py-0.2 rounded border text-[10.5px] font-mono tabular-nums ${TONE_BADGE_CLASS[tone]}`}
          >
            {formatRatePercent(rate)}
          </span>
        </div>
        <div className="h-1.5 rounded-full bg-tint overflow-hidden">
          <div
            className={`h-full rounded-full transition-all ${TONE_BAR_CLASS[tone]}`}
            style={{ width: `${widthPct}%` }}
          />
        </div>
      </div>
    );
  };

  return (
    <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle space-y-4">
      {/* Header & Controls */}
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-1.5 text-[13px] font-medium text-slate-100">
          <Activity className="w-3.5 h-3.5 text-sky-400" />
          <span>{t("settings.diagnostics.sectionTitle")}</span>
        </div>

        <div className="flex items-center gap-2 flex-wrap">
          {/* Time Window Segmented Control */}
          <div
            role="group"
            aria-label={t("settings.diagnostics.timeWindowLabel")}
            className="inline-flex items-center gap-0.5 p-0.5 rounded-lg bg-canvas border border-line-subtle"
          >
            {windowOptions.map((opt) => {
              const active = timeWindow === opt.id;
              return (
                <button
                  key={opt.id}
                  type="button"
                  onClick={() => onChangeTimeWindow(opt.id)}
                  className={`px-2 py-1 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
                    active
                      ? "bg-sky-500/20 text-sky-200 border border-sky-400/30"
                      : "text-slate-400 hover:text-slate-200 border border-transparent"
                  }`}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>

          <button
            type="button"
            disabled={loading}
            onClick={onRefresh}
            title={t("settings.diagnostics.refreshBtn")}
            className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer disabled:opacity-40 transition-colors"
          >
            {loading ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin" />
            ) : (
              <RefreshCw className="w-3.5 h-3.5" />
            )}
            <span>{t("settings.diagnostics.refreshBtn")}</span>
          </button>

          <button
            type="button"
            disabled={exportingDiag}
            onClick={onExportDiagnostics}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[11.5px] font-medium text-sky-200 bg-sky-500/15 hover:bg-sky-500/25 border border-sky-400/25 cursor-pointer disabled:opacity-40 transition-colors"
          >
            <Download className="w-3.5 h-3.5" />
            {exportingDiag
              ? t("settings.diagnostics.exporting")
              : t("settings.diagnostics.exportBtn")}
          </button>
        </div>
      </div>

      {error && (
        <div className="rounded-lg bg-rose-500/10 border border-rose-400/25 px-3 py-2 text-[11.5px] text-rose-200">
          {t("settings.diagnostics.loadFailed", { error })}
        </div>
      )}

      {telemetry && hasData ? (
        <div className="space-y-3.5">
          {/* Top Overview Strip */}
          <div className="grid grid-cols-2 sm:grid-cols-4 gap-2.5">
            <div className="px-3 py-2.5 rounded-xl bg-field border border-line-subtle">
              <p className="text-[11px] text-slate-500">
                {t("settings.diagnostics.totalRuns")}
              </p>
              <p className="text-[15px] font-semibold text-slate-100 mt-1 tabular-nums">
                {telemetry.totalRuns}
                <span className="text-[10.5px] font-normal text-slate-500 ml-1">
                  ({telemetry.successRuns}✓/{telemetry.errorRuns}✗)
                </span>
              </p>
            </div>
            <div className="px-3 py-2.5 rounded-xl bg-field border border-line-subtle">
              <p className="text-[11px] text-slate-500">
                {t("settings.diagnostics.totalTokens")}
              </p>
              <p className="text-[15px] font-semibold text-indigo-200 mt-1 tabular-nums">
                {formatTokensCompact(telemetry.totalTokens)}
              </p>
              <p className="text-[10px] text-slate-500 tabular-nums mt-0.5">
                {t("settings.diagnostics.tokenSplit", {
                  input: formatTokensCompact(telemetry.totalInputTokens),
                  output: formatTokensCompact(telemetry.totalOutputTokens),
                })}
              </p>
            </div>
            <div className="px-3 py-2.5 rounded-xl bg-field border border-line-subtle">
              <p className="text-[11px] text-slate-500">
                {t("settings.diagnostics.avgDuration")}
              </p>
              <p className="text-[15px] font-semibold text-emerald-200 mt-1 tabular-nums">
                {formatDurationCompact(telemetry.avgDurationMs)}
              </p>
              <p className="text-[10px] text-slate-500 tabular-nums mt-0.5">
                {t("settings.diagnostics.totalDurationLabel", {
                  duration: formatDurationCompact(telemetry.totalDurationMs),
                })}
              </p>
            </div>
            <div className="px-3 py-2.5 rounded-xl bg-field border border-line-subtle">
              <p className="text-[11px] text-slate-500">
                {t("settings.diagnostics.mcpCalls")}
              </p>
              <p className="text-[15px] font-semibold text-sky-200 mt-1 tabular-nums">
                {telemetry.mcpTools.totalCalls}
                <span className="text-[10.5px] font-normal text-slate-500 ml-1">
                  ({formatRatePercent(telemetry.mcpTools.failureRate)})
                </span>
              </p>
              <p className="text-[10px] text-slate-500 tabular-nums mt-0.5">
                {t("settings.diagnostics.avgShort", {
                  duration: formatDurationCompact(
                    telemetry.mcpTools.avgDurationMs
                  ),
                })}
              </p>
            </div>
          </div>

          {/* Three Execution Plane Cards: Master / Worker / MCP */}
          <div className="grid grid-cols-1 md:grid-cols-3 gap-2.5">
            {/* Master Orchestrator Plane */}
            <div className="p-3 rounded-xl bg-field border border-line-subtle space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 text-[12px] font-medium text-slate-200">
                  <Bot className="w-3.5 h-3.5 text-indigo-400" />
                  <span>{t("settings.diagnostics.masterTitle")}</span>
                </div>
                <span className="text-[11px] font-mono text-slate-400 tabular-nums">
                  {t("settings.diagnostics.turnsCount", {
                    count: telemetry.master.totalTurns,
                  })}
                </span>
              </div>

              {renderRateBar(telemetry.master.failureRate)}

              <dl className="grid grid-cols-2 gap-x-2 gap-y-1.5 text-[11px]">
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.outcomes")}
                  </dt>
                  <dd className="text-slate-200 font-mono tabular-nums">
                    {telemetry.master.successTurns}✓ /{" "}
                    {telemetry.master.errorTurns}✗ /{" "}
                    {telemetry.master.cancelledTurns}⊘
                  </dd>
                </div>
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.retriesLabel")}
                  </dt>
                  <dd className="text-slate-200 font-mono tabular-nums">
                    {telemetry.master.totalRetries}
                  </dd>
                </div>
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.latencyAvgMax")}
                  </dt>
                  <dd className="text-slate-200 font-mono tabular-nums">
                    {formatDurationCompact(telemetry.master.avgDurationMs)} /{" "}
                    {formatDurationCompact(telemetry.master.maxDurationMs)}
                  </dd>
                </div>
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.tokensShort")}
                  </dt>
                  <dd className="text-indigo-200 font-mono tabular-nums">
                    {formatTokensCompact(telemetry.master.totalTokens)}
                  </dd>
                </div>
              </dl>
            </div>

            {/* Worker Execution Plane */}
            <div className="p-3 rounded-xl bg-field border border-line-subtle space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 text-[12px] font-medium text-slate-200">
                  <Cpu className="w-3.5 h-3.5 text-emerald-400" />
                  <span>{t("settings.diagnostics.workerTitle")}</span>
                </div>
                <span className="text-[11px] font-mono text-slate-400 tabular-nums">
                  {t("settings.diagnostics.runsCount", {
                    count: telemetry.worker.totalRuns,
                  })}
                </span>
              </div>

              {renderRateBar(telemetry.worker.failureRate)}

              <dl className="grid grid-cols-2 gap-x-2 gap-y-1.5 text-[11px]">
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.outcomes")}
                  </dt>
                  <dd className="text-slate-200 font-mono tabular-nums">
                    {telemetry.worker.successRuns}✓ /{" "}
                    {telemetry.worker.errorRuns}✗ /{" "}
                    {telemetry.worker.stoppedRuns}⏹
                  </dd>
                </div>
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.latencyAvgMax")}
                  </dt>
                  <dd className="text-slate-200 font-mono tabular-nums">
                    {formatDurationCompact(telemetry.worker.avgDurationMs)} /{" "}
                    {formatDurationCompact(telemetry.worker.maxDurationMs)}
                  </dd>
                </div>
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.stallsLabel")}
                  </dt>
                  <dd
                    className={`font-mono tabular-nums ${
                      telemetry.worker.totalStalls > 0
                        ? "text-amber-300"
                        : "text-slate-200"
                    }`}
                  >
                    {telemetry.worker.totalStalls}
                    {(telemetry.worker.stalledRuns > 0 ||
                      telemetry.worker.autoSettledRuns > 0) && (
                      <span className="text-[10px] text-slate-400 ml-1">
                        ({telemetry.worker.autoSettledRuns}⚡)
                      </span>
                    )}
                  </dd>
                </div>
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.retriesLabel")}
                  </dt>
                  <dd className="text-slate-200 font-mono tabular-nums">
                    {telemetry.worker.totalRetries}
                    {telemetry.worker.retriedRuns > 0 && (
                      <span className="text-[10px] text-slate-400 ml-1">
                        ({telemetry.worker.retriedRuns}r)
                      </span>
                    )}
                  </dd>
                </div>
              </dl>
            </div>

            {/* MCP Tool Call Plane */}
            <div className="p-3 rounded-xl bg-field border border-line-subtle space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 text-[12px] font-medium text-slate-200">
                  <Wrench className="w-3.5 h-3.5 text-sky-400" />
                  <span>{t("settings.diagnostics.mcpTitle")}</span>
                </div>
                <span className="text-[11px] font-mono text-slate-400 tabular-nums">
                  {t("settings.diagnostics.callsCount", {
                    count: telemetry.mcpTools.totalCalls,
                  })}
                </span>
              </div>

              {renderRateBar(telemetry.mcpTools.failureRate)}

              <dl className="grid grid-cols-2 gap-x-2 gap-y-1.5 text-[11px]">
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.outcomes")}
                  </dt>
                  <dd className="text-slate-200 font-mono tabular-nums">
                    {telemetry.mcpTools.successCalls}✓ /{" "}
                    {telemetry.mcpTools.errorCalls}✗
                  </dd>
                </div>
                <div>
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.validationErrors")}
                  </dt>
                  <dd
                    className={`font-mono tabular-nums ${
                      telemetry.mcpTools.validationErrorCalls > 0
                        ? "text-amber-300"
                        : "text-slate-200"
                    }`}
                  >
                    {telemetry.mcpTools.validationErrorCalls}
                  </dd>
                </div>
                <div className="col-span-2">
                  <dt className="text-slate-500">
                    {t("settings.diagnostics.latencyAvgMax")}
                  </dt>
                  <dd className="text-slate-200 font-mono tabular-nums">
                    {formatDurationCompact(telemetry.mcpTools.avgDurationMs)} /{" "}
                    {formatDurationCompact(telemetry.mcpTools.maxDurationMs)}
                  </dd>
                </div>
              </dl>
            </div>
          </div>

          {/* Provider Breakdown Bars */}
          {telemetry.byProvider.length > 0 && (
            <div className="p-3 rounded-xl bg-field border border-line-subtle space-y-2">
              <div className="flex items-center justify-between text-[11.5px] font-medium text-slate-300">
                <span>{t("settings.diagnostics.byProviderTitle")}</span>
                <span className="text-[10.5px] text-slate-500 font-normal">
                  {t("settings.diagnostics.byProviderHint")}
                </span>
              </div>
              <div className="space-y-2">
                {telemetry.byProvider.map((p) => {
                  const barPct = clampPercentWidth(
                    p.runCount / maxProviderRuns
                  );
                  const errRate = p.runCount > 0 ? p.errorCount / p.runCount : 0;
                  const tone = getHealthTone(errRate);
                  return (
                    <div key={p.key} className="space-y-1">
                      <div className="flex items-center justify-between gap-2 text-[11px]">
                        <div className="flex items-center gap-2 min-w-0">
                          <span className="font-mono font-medium text-slate-200 truncate">
                            {p.key}
                          </span>
                          <span className="text-slate-500 tabular-nums">
                            {p.runCount} ({p.successCount}✓/{p.errorCount}✗)
                          </span>
                        </div>
                        <div className="flex items-center gap-2.5 text-slate-400 font-mono tabular-nums shrink-0">
                          <span>{formatTokensCompact(p.totalTokens)} tok</span>
                          <span>{formatDurationCompact(p.avgDurationMs)}</span>
                        </div>
                      </div>
                      <div className="h-1.5 rounded-full bg-tint overflow-hidden">
                        <div
                          className={`h-full rounded-full ${TONE_BAR_CLASS[tone]}`}
                          style={{ width: `${barPct}%` }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {/* MCP Tool Breakdown Table */}
          <McpToolBreakdownTable tools={telemetry.mcpTools.byTool} />
        </div>
      ) : (
        <p className="text-[12px] text-slate-500 py-2">
          {loading
            ? t("settings.diagnostics.loadingTelemetry")
            : t("settings.diagnostics.noRuns")}
        </p>
      )}

      {logFile && (
        <p
          className="text-[11px] text-slate-500 font-mono truncate"
          title={logFile}
        >
          {t("settings.diagnostics.logFile", { path: logFile })}
        </p>
      )}
    </div>
  );
};
