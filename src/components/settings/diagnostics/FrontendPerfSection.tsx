import React, { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  ChevronDown,
  ChevronUp,
  Gauge,
  ShieldAlert,
  Trash2,
} from "lucide-react";
import {
  FrontendAnomalyKind,
  frontendTelemetry,
  type FrontendTelemetrySnapshot,
} from "../../../lib/frontendTelemetry";
import { useFrontendTelemetry } from "../../../hooks/useFrontendObservability";
import { formatClock } from "../../../lib/format";
import { useI18n } from "../../../i18n";
import {
  HealthTone,
  formatDurationCompact,
  formatRatePercent,
  getHealthTone,
} from "./telemetryFormatters";

interface FrontendPerfSectionProps {
  /** Optional snapshot override for deterministic testing. */
  snapshotOverride?: FrontendTelemetrySnapshot;
  onClear?: () => void;
}

const ANOMALY_BADGE_CLASS: Record<FrontendAnomalyKind, string> = {
  [FrontendAnomalyKind.SlowIpc]:
    "bg-amber-500/15 text-amber-300 border-amber-400/25",
  [FrontendAnomalyKind.IpcError]:
    "bg-rose-500/15 text-rose-300 border-rose-400/25",
  [FrontendAnomalyKind.SlowRender]:
    "bg-amber-500/15 text-amber-200 border-amber-400/25",
  [FrontendAnomalyKind.RenderError]:
    "bg-rose-500/20 text-rose-200 border-rose-400/35",
  [FrontendAnomalyKind.RuntimeError]:
    "bg-rose-500/20 text-rose-200 border-rose-400/35",
};

const TONE_TEXT_CLASS: Record<HealthTone, string> = {
  [HealthTone.Healthy]: "text-emerald-200",
  [HealthTone.Warn]: "text-amber-200",
  [HealthTone.Critical]: "text-rose-200",
};

const TOP_IPC_LIMIT = 6;
const DEFAULT_ANOMALY_LIMIT = 5;

export const FrontendPerfSection: React.FC<FrontendPerfSectionProps> = ({
  snapshotOverride,
  onClear,
}) => {
  const { t } = useI18n();
  const liveSnapshot = useFrontendTelemetry();
  const snapshot = snapshotOverride ?? liveSnapshot;
  const [showAllAnomalies, setShowAllAnomalies] = useState(false);

  useEffect(() => {
    if (!snapshotOverride) {
      frontendTelemetry.flush();
    }
  }, [snapshotOverride]);

  const ipcTone = getHealthTone(snapshot.ipcFailureRate);
  const topIpcCommands = useMemo(
    () => snapshot.ipcByCommand.slice(0, TOP_IPC_LIMIT),
    [snapshot.ipcByCommand]
  );
  const visibleAnomalies = showAllAnomalies
    ? snapshot.anomalies
    : snapshot.anomalies.slice(0, DEFAULT_ANOMALY_LIMIT);

  const hasSessionActivity =
    snapshot.totalIpcCalls > 0 ||
    snapshot.totalRenderCommits > 0 ||
    snapshot.errorCount > 0 ||
    snapshot.anomalies.length > 0;

  const anomalyLabel = (kind: FrontendAnomalyKind): string => {
    switch (kind) {
      case FrontendAnomalyKind.SlowIpc:
        return t("settings.diagnostics.anomalySlowIpc");
      case FrontendAnomalyKind.IpcError:
        return t("settings.diagnostics.anomalyIpcError");
      case FrontendAnomalyKind.SlowRender:
        return t("settings.diagnostics.anomalySlowRender");
      case FrontendAnomalyKind.RenderError:
        return t("settings.diagnostics.anomalyRenderError");
      case FrontendAnomalyKind.RuntimeError:
        return t("settings.diagnostics.anomalyRuntimeError");
    }
  };

  const handleClear = () => {
    if (onClear) {
      onClear();
    } else {
      frontendTelemetry.clear();
    }
  };

  return (
    <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle space-y-3.5">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="min-w-0">
          <div className="flex items-center gap-1.5 text-[13px] font-medium text-slate-100">
            <Gauge className="w-3.5 h-3.5 text-violet-400" />
            <span>{t("settings.diagnostics.frontendTitle")}</span>
          </div>
          <p className="text-[11px] text-slate-500 mt-0.5">
            {t("settings.diagnostics.frontendDesc")}
          </p>
        </div>

        {hasSessionActivity && (
          <button
            type="button"
            onClick={handleClear}
            className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11px] font-medium text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer transition-colors"
          >
            <Trash2 className="w-3 h-3" />
            {t("settings.diagnostics.clearSessionBtn")}
          </button>
        )}
      </div>

      {/* KPI Strip */}
      <div className="grid grid-cols-2 sm:grid-cols-4 gap-2.5">
        <div className="px-3 py-2.5 rounded-xl bg-field border border-line-subtle">
          <p className="text-[11px] text-slate-500">
            {t("settings.diagnostics.ipcCallsLabel")}
          </p>
          <p
            className={`text-[15px] font-semibold mt-1 tabular-nums ${TONE_TEXT_CLASS[ipcTone]}`}
          >
            {snapshot.totalIpcCalls}
            {snapshot.ipcErrorCount > 0 && (
              <span className="text-[10.5px] font-normal text-rose-300 ml-1">
                ({snapshot.ipcErrorCount}✗)
              </span>
            )}
          </p>
          <p className="text-[10px] text-slate-500 tabular-nums mt-0.5">
            {formatDurationCompact(snapshot.avgIpcDurationMs)} /{" "}
            {formatDurationCompact(snapshot.maxIpcDurationMs)}
          </p>
        </div>

        <div className="px-3 py-2.5 rounded-xl bg-field border border-line-subtle">
          <p className="text-[11px] text-slate-500">
            {t("settings.diagnostics.slowIpcLabel")}
          </p>
          <p
            className={`text-[15px] font-semibold mt-1 tabular-nums ${
              snapshot.slowIpcCount > 0 ? "text-amber-300" : "text-slate-100"
            }`}
          >
            {snapshot.slowIpcCount}
          </p>
          <p className="text-[10px] text-slate-500 tabular-nums mt-0.5">
            {t("settings.diagnostics.failureRateShort", {
              rate: formatRatePercent(snapshot.ipcFailureRate),
            })}
          </p>
        </div>

        <div className="px-3 py-2.5 rounded-xl bg-field border border-line-subtle">
          <p className="text-[11px] text-slate-500">
            {t("settings.diagnostics.renderPerfLabel")}
          </p>
          <p
            className={`text-[15px] font-semibold mt-1 tabular-nums ${
              snapshot.slowRenderCount > 0 ? "text-amber-300" : "text-slate-100"
            }`}
          >
            {snapshot.slowRenderCount}
            <span className="text-[10.5px] font-normal text-slate-500 ml-1">
              / {snapshot.totalRenderCommits}
            </span>
          </p>
          <p className="text-[10px] text-slate-500 tabular-nums mt-0.5">
            {t("settings.diagnostics.maxRenderShort", {
              duration: formatDurationCompact(snapshot.maxRenderDurationMs),
            })}
          </p>
        </div>

        <div className="px-3 py-2.5 rounded-xl bg-field border border-line-subtle">
          <p className="text-[11px] text-slate-500">
            {t("settings.diagnostics.frontendErrorsLabel")}
          </p>
          <p
            className={`text-[15px] font-semibold mt-1 tabular-nums ${
              snapshot.errorCount > 0 ? "text-rose-300" : "text-emerald-200"
            }`}
          >
            {snapshot.errorCount}
          </p>
          <p className="text-[10px] text-slate-500 mt-0.5">
            {snapshot.errorCount === 0
              ? t("settings.diagnostics.healthyBadge")
              : t("settings.diagnostics.attentionBadge")}
          </p>
        </div>
      </div>

      {/* Top IPC Latency / Errors Table */}
      {topIpcCommands.length > 0 && (
        <div className="p-3 rounded-xl bg-field border border-line-subtle space-y-2">
          <span className="text-[11.5px] font-medium text-slate-300">
            {t("settings.diagnostics.ipcTopCommandsTitle")}
          </span>
          <div className="overflow-x-auto">
            <table className="w-full text-left border-collapse text-[11px]">
              <thead>
                <tr className="border-b border-line-subtle text-slate-500">
                  <th className="py-1 pr-2 font-medium">
                    {t("settings.diagnostics.colCommand")}
                  </th>
                  <th className="py-1 px-2 font-medium text-right">
                    {t("settings.diagnostics.colCalls")}
                  </th>
                  <th className="py-1 px-2 font-medium text-right">
                    {t("settings.diagnostics.colSlowErrors")}
                  </th>
                  <th className="py-1 pl-2 font-medium text-right">
                    {t("settings.diagnostics.colLatency")}
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-line-subtle/60">
                {topIpcCommands.map((cmd) => (
                  <tr key={cmd.command} className="text-slate-300">
                    <td className="py-1.5 pr-2 font-mono text-slate-200">
                      {cmd.command}
                    </td>
                    <td className="py-1.5 px-2 text-right font-mono tabular-nums">
                      {cmd.callCount}
                    </td>
                    <td className="py-1.5 px-2 text-right font-mono tabular-nums">
                      <span
                        className={
                          cmd.slowCount > 0 ? "text-amber-300" : "text-slate-500"
                        }
                      >
                        {cmd.slowCount}⏱
                      </span>
                      {" / "}
                      <span
                        className={
                          cmd.errorCount > 0 ? "text-rose-300" : "text-slate-500"
                        }
                      >
                        {cmd.errorCount}✗
                      </span>
                    </td>
                    <td className="py-1.5 pl-2 text-right font-mono tabular-nums text-slate-400">
                      {formatDurationCompact(cmd.avgDurationMs)} /{" "}
                      {formatDurationCompact(cmd.maxDurationMs)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}

      {/* Recent Anomalies & Captured Errors */}
      {visibleAnomalies.length > 0 ? (
        <div className="p-3 rounded-xl bg-field border border-line-subtle space-y-2">
          <div className="flex items-center gap-1.5 text-[11.5px] font-medium text-slate-300">
            <AlertTriangle className="w-3.5 h-3.5 text-amber-400" />
            <span>
              {t("settings.diagnostics.recentAnomaliesTitle", {
                count: snapshot.anomalies.length,
              })}
            </span>
          </div>

          <ul className="space-y-1.5">
            {visibleAnomalies.map((evt) => (
              <li
                key={evt.id}
                className="flex items-start justify-between gap-2 text-[11px] py-1 border-b border-line-subtle/40 last:border-b-0"
              >
                <div className="min-w-0 flex items-start gap-2">
                  <span
                    className={`px-1.5 py-0.5 rounded border text-[10px] font-medium shrink-0 ${ANOMALY_BADGE_CLASS[evt.kind]}`}
                  >
                    {anomalyLabel(evt.kind)}
                  </span>
                  <div className="min-w-0">
                    <p className="font-mono text-slate-200 truncate">
                      {evt.source}
                      {evt.durationMs !== null && (
                        <span className="text-amber-300 ml-1.5">
                          {formatDurationCompact(evt.durationMs)}
                        </span>
                      )}
                    </p>
                    <p className="text-slate-400 text-[10.5px] break-all">
                      {evt.message}
                    </p>
                  </div>
                </div>
                <span className="text-[10px] font-mono text-slate-500 shrink-0 tabular-nums">
                  {formatClock(evt.timestamp)}
                </span>
              </li>
            ))}
          </ul>

          {snapshot.anomalies.length > DEFAULT_ANOMALY_LIMIT && (
            <button
              type="button"
              onClick={() => setShowAllAnomalies((v) => !v)}
              className="inline-flex items-center gap-1 text-[11px] text-violet-300 hover:text-violet-200 cursor-pointer"
            >
              {showAllAnomalies ? (
                <>
                  <ChevronUp className="w-3.5 h-3.5" />
                  {t("settings.diagnostics.showLess")}
                </>
              ) : (
                <>
                  <ChevronDown className="w-3.5 h-3.5" />
                  {t("settings.diagnostics.showAllAnomalies", {
                    count: snapshot.anomalies.length,
                  })}
                </>
              )}
            </button>
          )}
        </div>
      ) : (
        <div className="flex items-center gap-2 text-[11.5px] text-slate-500 px-1">
          <ShieldAlert className="w-3.5 h-3.5 text-emerald-400/70" />
          <span>{t("settings.diagnostics.noFrontendAnomalies")}</span>
        </div>
      )}
    </div>
  );
};
