import React, { useMemo } from "react";
import {
  Activity,
  AlertTriangle,
  ArrowUpCircle,
  Download,
  Loader2,
  RefreshCw,
  RotateCcw,
  RotateCw,
} from "lucide-react";
import type { TelemetrySummary } from "../../types";
import { useI18n } from "../../i18n";
import {
  appUpdater,
  computeDownloadPercent,
  useAppUpdater,
} from "../../lib/appUpdater";
import {
  isTeamRunning,
  selectStandaloneTaskCounts,
  useAppStore,
} from "../../store/appStore";

interface DiagnosticsTabProps {
  telemetry: TelemetrySummary | null;
  exportingDiag: boolean;
  lastExportPath: string | null;
  logFile?: string;
  onExportDiagnostics: () => Promise<void>;
  onResetMaster: () => Promise<void>;
}

function formatDurationCompact(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0s";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(1)}s`;
  const mins = Math.floor(secs / 60);
  const rem = Math.round(secs % 60);
  return `${mins}m ${rem}s`;
}

function formatTokensCompact(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return "0";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(2)}M`;
  if (tokens >= 1_000) return `${(tokens / 1_000).toFixed(1)}K`;
  return String(Math.round(tokens));
}

export const DiagnosticsTab: React.FC<DiagnosticsTabProps> = ({
  telemetry,
  exportingDiag,
  lastExportPath,
  logFile,
  onExportDiagnostics,
  onResetMaster,
}) => {
  const { t } = useI18n();
  const updater = useAppUpdater();
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const activeWorkCount = useMemo(() => {
    const standaloneRunning = selectStandaloneTaskCounts(tasks).runningCount;
    const runningTeams = teams.filter((team) => isTeamRunning(team)).length;
    return standaloneRunning + runningTeams;
  }, [tasks, teams]);
  const downloadPct = computeDownloadPercent(
    updater.downloadedBytes,
    updater.totalBytes
  );

  return (
    <>
      {/* Software Update Row */}
      <div className="p-4 rounded-xl bg-white/[0.025] border border-white/[0.07] space-y-2.5">
        <div className="flex items-center justify-between gap-3 flex-wrap">
          <div className="min-w-0">
            <div className="flex items-center gap-2 text-[13px] font-medium text-slate-100">
              <ArrowUpCircle className="w-3.5 h-3.5 text-indigo-400" />
              <span>{t("updater.sectionTitle")}</span>
              <span className="px-1.5 py-0.5 rounded bg-white/[0.06] font-mono text-[10.5px] text-slate-300">
                v{updater.currentVersion}
              </span>
            </div>
            <p className="text-[11.5px] text-slate-400 mt-0.5">
              {updater.status === "checking"
                ? t("updater.statusChecking")
                : updater.status === "up_to_date"
                ? t("updater.statusUpToDate")
                : updater.status === "available"
                ? t("updater.statusAvailable", {
                    version: updater.latestVersion ?? "",
                  })
                : updater.status === "downloading"
                ? downloadPct !== null
                  ? t("updater.badgeDownloadingPct", { pct: downloadPct })
                  : t("updater.badgeDownloading")
                : updater.status === "ready"
                ? t("updater.statusReady", {
                    version: updater.latestVersion ?? "",
                  })
                : updater.status === "error"
                ? t("updater.statusError", { error: updater.error ?? "" })
                : t("updater.sectionDesc")}
            </p>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            {updater.status === "available" ? (
              <button
                type="button"
                onClick={() => void appUpdater.downloadAndInstall()}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 cursor-pointer transition-colors"
              >
                <Download className="w-3.5 h-3.5" />
                {t("updater.downloadBtn")}
              </button>
            ) : updater.status === "ready" ? (
              <button
                type="button"
                onClick={() => void appUpdater.relaunchApp()}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-emerald-600 hover:bg-emerald-500 cursor-pointer transition-colors"
              >
                <RotateCw className="w-3.5 h-3.5" />
                {activeWorkCount > 0
                  ? t("updater.relaunchAnywayBtn")
                  : t("updater.relaunchBtn")}
              </button>
            ) : (
              <button
                type="button"
                disabled={
                  updater.status === "checking" ||
                  updater.status === "downloading"
                }
                onClick={() => void appUpdater.checkForUpdates({ silent: false })}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 cursor-pointer disabled:opacity-40 transition-colors"
              >
                {updater.status === "checking" ||
                updater.status === "downloading" ? (
                  <Loader2 className="w-3.5 h-3.5 animate-spin" />
                ) : (
                  <RefreshCw className="w-3.5 h-3.5" />
                )}
                {t("updater.checkBtn")}
              </button>
            )}
          </div>
        </div>

        {updater.status === "ready" && activeWorkCount > 0 && (
          <div className="rounded-lg bg-amber-500/[0.08] border border-amber-400/25 px-3 py-1.5 flex items-center gap-2 text-[11.5px] text-amber-200">
            <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0" />
            <span>
              {t("updater.runningTasksWarning", { count: activeWorkCount })}
            </span>
          </div>
        )}
      </div>

      {/* Telemetry & Diagnostics Bundle */}
      <div className="p-4 rounded-xl bg-white/[0.025] border border-white/[0.07] space-y-3.5">
        <div className="flex items-center justify-between gap-2 flex-wrap">
          <div className="flex items-center gap-1.5 text-[13px] font-medium text-slate-100">
            <Activity className="w-3.5 h-3.5 text-sky-400" />
            <span>{t("settings.diagnostics.sectionTitle")}</span>
          </div>
          <button
            type="button"
            disabled={exportingDiag}
            onClick={onExportDiagnostics}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-sky-200 bg-sky-500/15 hover:bg-sky-500/25 border border-sky-400/25 cursor-pointer disabled:opacity-40 transition-colors"
          >
            <Download className="w-3.5 h-3.5" />
            {exportingDiag
              ? t("settings.diagnostics.exporting")
              : t("settings.diagnostics.exportBtn")}
          </button>
        </div>

        {telemetry && telemetry.totalRuns > 0 ? (
          <div className="grid grid-cols-3 gap-3">
            <div className="px-3.5 py-3 rounded-xl bg-[#0a0d14] border border-white/[0.06]">
              <p className="text-[11px] text-slate-500">
                {t("settings.diagnostics.totalRuns")}
              </p>
              <p className="text-[16px] font-semibold text-slate-100 mt-1 tabular-nums">
                {telemetry.totalRuns}
                <span className="text-[11px] font-normal text-slate-500 ml-1.5">
                  ({telemetry.successRuns}✓/{telemetry.errorRuns}✗)
                </span>
              </p>
            </div>
            <div className="px-3.5 py-3 rounded-xl bg-[#0a0d14] border border-white/[0.06]">
              <p className="text-[11px] text-slate-500">
                {t("settings.diagnostics.totalTokens")}
              </p>
              <p className="text-[16px] font-semibold text-indigo-200 mt-1 tabular-nums">
                {formatTokensCompact(telemetry.totalTokens)}
              </p>
            </div>
            <div className="px-3.5 py-3 rounded-xl bg-[#0a0d14] border border-white/[0.06]">
              <p className="text-[11px] text-slate-500">
                {t("settings.diagnostics.avgDuration")}
              </p>
              <p className="text-[16px] font-semibold text-emerald-200 mt-1 tabular-nums">
                {formatDurationCompact(telemetry.avgDurationMs)}
              </p>
            </div>
          </div>
        ) : (
          <p className="text-[12px] text-slate-500 py-2">
            {t("settings.diagnostics.noRuns")}
          </p>
        )}

        {lastExportPath && (
          <p
            className="text-[11px] text-emerald-300/90 font-mono truncate"
            title={lastExportPath}
          >
            {lastExportPath}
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

      {/* Reset Master Session (Isolated Maintenance Card) */}
      <div className="p-4 rounded-xl bg-amber-500/[0.04] border border-amber-400/20 flex items-center justify-between gap-4 flex-wrap">
        <div className="min-w-0 flex-1">
          <p className="text-[13px] font-medium text-amber-200">
            {t("settings.resetMaster")}
          </p>
          <p className="text-[11.5px] text-slate-400 mt-0.5 leading-relaxed">
            {t("settings.resetMasterDesc")}
          </p>
        </div>
        <button
          type="button"
          onClick={onResetMaster}
          className="inline-flex items-center gap-1.5 px-3.5 py-2 rounded-xl text-[12px] font-medium text-amber-200 bg-amber-500/15 hover:bg-amber-500/25 border border-amber-400/30 cursor-pointer shrink-0 transition-colors"
        >
          <RotateCcw className="w-3.5 h-3.5" />
          {t("settings.resetMaster")}
        </button>
      </div>
    </>
  );
};
