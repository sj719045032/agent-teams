import React, { useMemo } from "react";
import {
  AlertTriangle,
  ArrowUpCircle,
  Download,
  Loader2,
  RefreshCw,
  RotateCcw,
  RotateCw,
} from "lucide-react";
import type { DiagnosticExportResult, TelemetrySummary } from "../../types";
import { useI18n } from "../../i18n";
import {
  AppUpdateStage,
  AppUpdateStatus,
  appUpdater,
  computeDownloadPercent,
  isUpdateBusy,
  useAppUpdater,
} from "../../lib/appUpdater";
import {
  appStoreActions,
  isTeamRunning,
  selectStandaloneTaskCounts,
  useAppStore,
} from "../../store/appStore";
import { BackendObservabilitySection } from "./diagnostics/BackendObservabilitySection";
import { DiagnosticBundlePreview } from "./diagnostics/DiagnosticBundlePreview";
import { FrontendPerfSection } from "./diagnostics/FrontendPerfSection";
import { UiActionStatsSection } from "./diagnostics/UiActionStatsSection";
import { TelemetryTimeWindow } from "./diagnostics/telemetryFormatters";

interface DiagnosticsTabProps {
  telemetry: TelemetrySummary | null;
  telemetryLoading?: boolean;
  telemetryError?: string | null;
  telemetryWindow?: TelemetryTimeWindow;
  exportingDiag: boolean;
  lastExportResult?: DiagnosticExportResult | null;
  lastExportPath?: string | null;
  logFile?: string;
  onChangeTelemetryWindow?: (next: TelemetryTimeWindow) => void;
  onRefreshTelemetry?: () => void;
  onExportDiagnostics: () => Promise<void>;
  onResetMaster: () => Promise<void>;
}

export const DiagnosticsTab: React.FC<DiagnosticsTabProps> = ({
  telemetry,
  telemetryLoading = false,
  telemetryError = null,
  telemetryWindow = TelemetryTimeWindow.All,
  exportingDiag,
  lastExportResult = null,
  lastExportPath = null,
  logFile,
  onChangeTelemetryWindow,
  onRefreshTelemetry,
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
  const updateBusy = isUpdateBusy(updater.status, updater.relaunching);
  const isDownloadError =
    updater.status === AppUpdateStatus.Error &&
    updater.failedStage === AppUpdateStage.Download &&
    Boolean(updater.latestVersion);
  const isRelaunchError =
    updater.status === AppUpdateStatus.Error &&
    updater.failedStage === AppUpdateStage.Relaunch;

  const handleDownloadUpdate = async () => {
    const res = await appUpdater.downloadAndInstall();
    if (!res.ok) {
      appStoreActions.pushToast({
        type: "error",
        text: t("updater.statusDownloadError", { error: res.error }),
      });
    }
  };

  const handleRelaunchUpdate = async () => {
    const res = await appUpdater.relaunchApp();
    if (!res.ok) {
      appStoreActions.pushToast({
        type: "error",
        text: t("updater.statusRelaunchError", { error: res.error }),
      });
    }
  };

  return (
    <>
      {/* Software Update Row */}
      <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle space-y-2.5">
        <div className="flex items-center justify-between gap-3 flex-wrap">
          <div className="min-w-0">
            <div className="flex items-center gap-2 text-[13px] font-medium text-slate-100">
              <ArrowUpCircle className="w-3.5 h-3.5 text-indigo-400" />
              <span>{t("updater.sectionTitle")}</span>
              <span className="px-1.5 py-0.5 rounded bg-tint font-mono text-[10.5px] text-slate-300">
                v{updater.currentVersion}
              </span>
            </div>
            <p
              className={`text-[11.5px] mt-0.5 break-words ${
                updater.status === AppUpdateStatus.Error
                  ? "text-rose-300"
                  : "text-slate-400"
              }`}
            >
              {updater.status === AppUpdateStatus.Checking
                ? t("updater.statusChecking")
                : updater.status === AppUpdateStatus.UpToDate
                ? t("updater.statusUpToDate")
                : updater.status === AppUpdateStatus.Available
                ? t("updater.statusAvailable", {
                    version: updater.latestVersion ?? "",
                  })
                : updater.status === AppUpdateStatus.Downloading
                ? downloadPct !== null
                  ? t("updater.badgeDownloadingPct", { pct: downloadPct })
                  : t("updater.badgeDownloading")
                : updater.status === AppUpdateStatus.Ready
                ? t("updater.statusReady", {
                    version: updater.latestVersion ?? "",
                  })
                : updater.status === AppUpdateStatus.Error
                ? updater.failedStage === AppUpdateStage.Download
                  ? t("updater.statusDownloadError", {
                      error: updater.error ?? "",
                    })
                  : updater.failedStage === AppUpdateStage.Relaunch
                  ? t("updater.statusRelaunchError", {
                      error: updater.error ?? "",
                    })
                  : t("updater.statusError", { error: updater.error ?? "" })
                : t("updater.sectionDesc")}
            </p>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            {(updater.status === AppUpdateStatus.Available ||
              isDownloadError) && (
              <button
                type="button"
                disabled={updateBusy}
                onClick={() => void handleDownloadUpdate()}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 cursor-pointer disabled:opacity-45 transition-colors"
              >
                <Download className="w-3.5 h-3.5" />
                {isDownloadError
                  ? t("updater.retryDownloadBtn")
                  : t("updater.downloadBtn")}
              </button>
            )}

            {(updater.status === AppUpdateStatus.Ready || isRelaunchError) && (
              <button
                type="button"
                disabled={updater.relaunching}
                onClick={() => void handleRelaunchUpdate()}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-emerald-600 hover:bg-emerald-500 cursor-pointer disabled:opacity-50 transition-colors"
              >
                {updater.relaunching ? (
                  <Loader2 className="w-3.5 h-3.5 animate-spin" />
                ) : (
                  <RotateCw className="w-3.5 h-3.5" />
                )}
                {updater.relaunching
                  ? t("updater.relaunchingBtn")
                  : isRelaunchError
                  ? t("updater.retryRelaunchBtn")
                  : activeWorkCount > 0
                  ? t("updater.relaunchAnywayBtn")
                  : t("updater.relaunchBtn")}
              </button>
            )}

            {updater.status !== AppUpdateStatus.Available &&
              updater.status !== AppUpdateStatus.Downloading &&
              updater.status !== AppUpdateStatus.Ready && (
                <button
                  type="button"
                  disabled={updateBusy}
                  onClick={() =>
                    void appUpdater.checkForUpdates({ silent: false })
                  }
                  className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 cursor-pointer disabled:opacity-40 transition-colors"
                >
                  {updateBusy ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  ) : (
                    <RefreshCw className="w-3.5 h-3.5" />
                  )}
                  {t("updater.checkBtn")}
                </button>
              )}
          </div>
        </div>

        {(updater.status === AppUpdateStatus.Ready || isRelaunchError) &&
          activeWorkCount > 0 && (
            <div className="rounded-lg bg-amber-500/[0.08] border border-amber-400/25 px-3 py-1.5 flex items-center gap-2 text-[11.5px] text-amber-200">
              <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0" />
              <span>
                {t("updater.runningTasksWarning", { count: activeWorkCount })}
              </span>
            </div>
          )}
      </div>

      {/* Backend Observability (Master / Worker / MCP / Providers) */}
      <BackendObservabilitySection
        telemetry={telemetry}
        loading={telemetryLoading}
        error={telemetryError}
        timeWindow={telemetryWindow}
        exportingDiag={exportingDiag}
        logFile={logFile}
        onChangeTimeWindow={(next) => onChangeTelemetryWindow?.(next)}
        onRefresh={() => onRefreshTelemetry?.()}
        onExportDiagnostics={onExportDiagnostics}
      />

      {/* Exported Sanitized Diagnostics Bundle Snapshot */}
      {lastExportResult ? (
        <DiagnosticBundlePreview result={lastExportResult} />
      ) : (
        lastExportPath && (
          <p
            className="text-[11px] text-emerald-300/90 font-mono truncate px-1"
            title={lastExportPath}
          >
            {lastExportPath}
          </p>
        )
      )}

      {/* Client-side Performance & Error Boundary Telemetry */}
      <FrontendPerfSection />

      {/* Local UI Button Click Telemetry */}
      <UiActionStatsSection />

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
