import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowUpCircle,
  Download,
  Loader2,
  RotateCw,
  X,
} from "lucide-react";
import {
  AppUpdateStatus,
  appUpdater,
  computeDownloadPercent,
  formatByteSize,
  isUpdateBadgeVisible,
  useAppUpdater,
} from "../lib/appUpdater";
import {
  isTeamRunning,
  selectStandaloneTaskCounts,
  useAppStore,
} from "../store/appStore";
import { useI18n } from "../i18n";
import { MarkdownBlock } from "./MarkdownBlock";

/**
 * Minimalist TopBar update indicator.
 * Renders NOTHING when up-to-date/idle so the header stays completely clean.
 * Appears only when an update is available, downloading, or ready to relaunch.
 */
export const UpdateBadge: React.FC = React.memo(() => {
  const { t } = useI18n();
  const updater = useAppUpdater();
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  const activeWorkCount = useMemo(() => {
    const standaloneRunning = selectStandaloneTaskCounts(tasks).runningCount;
    const runningTeams = teams.filter((team) => isTeamRunning(team)).length;
    return standaloneRunning + runningTeams;
  }, [tasks, teams]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  if (!isUpdateBadgeVisible(updater.status)) {
    return null;
  }

  const pct = computeDownloadPercent(
    updater.downloadedBytes,
    updater.totalBytes
  );
  const isReady = updater.status === AppUpdateStatus.Ready;
  const isDownloading = updater.status === AppUpdateStatus.Downloading;

  return (
    <div ref={rootRef} className="relative">
      <button
        type="button"
        onClick={() => setOpen((prev) => !prev)}
        className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium border transition-colors cursor-pointer ${
          isReady
            ? "bg-emerald-500/18 text-emerald-200 border-emerald-400/40 hover:bg-emerald-500/28"
            : "bg-indigo-500/18 text-indigo-200 border-indigo-400/35 hover:bg-indigo-500/28"
        }`}
      >
        {isDownloading ? (
          <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-300" />
        ) : isReady ? (
          <RotateCw className="w-3.5 h-3.5 text-emerald-300" />
        ) : (
          <ArrowUpCircle className="w-3.5 h-3.5 text-indigo-300" />
        )}
        <span>
          {isDownloading
            ? pct !== null
              ? t("updater.badgeDownloadingPct", { pct })
              : t("updater.badgeDownloading")
            : isReady
            ? t("updater.badgeReady")
            : t("updater.badgeAvailable", {
                version: updater.latestVersion ?? "",
              })}
        </span>
      </button>

      {open && (
        <div className="absolute right-0 top-full mt-2 w-[340px] max-w-[90vw] rounded-2xl bg-card-header border border-line-strong shadow-[0_18px_56px_rgba(0,0,0,0.72)] p-4 z-40 space-y-3">
          <div className="flex items-start justify-between gap-2">
            <div>
              <div className="text-[13px] font-semibold text-slate-100 flex items-center gap-1.5">
                <ArrowUpCircle className="w-4 h-4 text-indigo-400" />
                <span>
                  {t("updater.popoverTitle", {
                    version: updater.latestVersion ?? "",
                  })}
                </span>
              </div>
              <p className="text-[11px] text-slate-400 font-mono mt-0.5">
                v{updater.currentVersion} → v{updater.latestVersion}
              </p>
            </div>
            <button
              type="button"
              onClick={() => setOpen(false)}
              className="p-1 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>

          {updater.releaseNotes && (
            <div className="rounded-xl bg-chrome border border-line-subtle px-3 py-2 max-h-44 overflow-y-auto">
              <MarkdownBlock
                content={updater.releaseNotes}
                density="compact"
                className="text-slate-300"
              />
            </div>
          )}

          {isDownloading && (
            <div className="space-y-1.5">
              <div className="h-1.5 rounded-full bg-tint-strong overflow-hidden">
                <div
                  className="h-full bg-gradient-to-r from-indigo-500 to-sky-400 transition-all duration-200"
                  style={{ width: `${pct ?? 35}%` }}
                />
              </div>
              <div className="flex items-center justify-between text-[11px] text-slate-400 font-mono tabular-nums">
                <span>{t("updater.downloadingDetail")}</span>
                <span>
                  {updater.totalBytes
                    ? `${formatByteSize(updater.downloadedBytes)} / ${formatByteSize(
                        updater.totalBytes
                      )}`
                    : formatByteSize(updater.downloadedBytes)}
                </span>
              </div>
            </div>
          )}

          {isReady && activeWorkCount > 0 && (
            <div className="rounded-xl bg-amber-500/[0.09] border border-amber-400/30 px-3 py-2 flex items-start gap-2 text-[11.5px] text-amber-200 leading-relaxed">
              <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0 mt-0.5" />
              <span>
                {t("updater.runningTasksWarning", { count: activeWorkCount })}
              </span>
            </div>
          )}

          <div className="flex items-center justify-end gap-2 pt-0.5">
            <button
              type="button"
              onClick={() => setOpen(false)}
              className="px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-200 hover:bg-tint transition-colors cursor-pointer"
            >
              {t("updater.laterBtn")}
            </button>

            {updater.status === AppUpdateStatus.Available && (
              <button
                type="button"
                onClick={() => void appUpdater.downloadAndInstall()}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer"
              >
                <Download className="w-3.5 h-3.5" />
                <span>{t("updater.downloadBtn")}</span>
              </button>
            )}

            {isReady && (
              <button
                type="button"
                onClick={() => void appUpdater.relaunchApp()}
                className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium transition-colors cursor-pointer ${
                  activeWorkCount > 0
                    ? "text-amber-100 bg-amber-600/80 hover:bg-amber-500"
                    : "text-white bg-emerald-600 hover:bg-emerald-500"
                }`}
              >
                <RotateCw className="w-3.5 h-3.5" />
                <span>
                  {activeWorkCount > 0
                    ? t("updater.relaunchAnywayBtn")
                    : t("updater.relaunchBtn")}
                </span>
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
});
