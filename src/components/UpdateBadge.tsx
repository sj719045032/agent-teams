import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertTriangle,
  ArrowUpCircle,
  Download,
  Loader2,
  RefreshCw,
  RotateCw,
  X,
} from "lucide-react";
import {
  AppUpdateStage,
  AppUpdateStatus,
  appUpdater,
  computeDownloadPercent,
  formatByteSize,
  isUpdateBusy,
  shouldShowUpdateBadge,
  useAppUpdater,
  type AppUpdateState,
} from "../lib/appUpdater";
import {
  appStoreActions,
  isTeamRunning,
  selectStandaloneTaskCounts,
  useAppStore,
} from "../store/appStore";
import { useI18n } from "../i18n";
import { MarkdownBlock } from "./MarkdownBlock";

const UPDATE_POPOVER_WIDTH = 340;
const UPDATE_POPOVER_MARGIN = 12;
const UPDATE_POPOVER_OFFSET_Y = 8;

export interface UpdatePopoverPosition {
  top: number;
  left: number;
  width: number;
}

export function computeUpdatePopoverPosition(
  triggerRect: { right: number; bottom: number },
  viewport: { width: number; height: number },
  preferredWidth = UPDATE_POPOVER_WIDTH
): UpdatePopoverPosition {
  const safeViewportWidth = Math.max(
    viewport.width,
    UPDATE_POPOVER_MARGIN * 2 + 240
  );
  const width = Math.min(
    preferredWidth,
    Math.max(240, safeViewportWidth - UPDATE_POPOVER_MARGIN * 2)
  );
  const maxLeft = safeViewportWidth - width - UPDATE_POPOVER_MARGIN;
  const left = Math.max(
    UPDATE_POPOVER_MARGIN,
    Math.min(triggerRect.right - width, maxLeft)
  );
  const maxTop = Math.max(UPDATE_POPOVER_MARGIN, viewport.height - 160);
  const top = Math.max(
    UPDATE_POPOVER_MARGIN,
    Math.min(triggerRect.bottom + UPDATE_POPOVER_OFFSET_Y, maxTop)
  );
  return { top, left, width };
}

export interface UpdatePopoverCardProps {
  updater: AppUpdateState;
  activeWorkCount: number;
  onClose: () => void;
  onDownload: () => void;
  onRelaunch: () => void;
  onRecheck: () => void;
}

export const UpdatePopoverCard: React.FC<UpdatePopoverCardProps> = ({
  updater,
  activeWorkCount,
  onClose,
  onDownload,
  onRelaunch,
  onRecheck,
}) => {
  const { t } = useI18n();
  const pct = computeDownloadPercent(
    updater.downloadedBytes,
    updater.totalBytes
  );
  const isChecking = updater.status === AppUpdateStatus.Checking;
  const isDownloading = updater.status === AppUpdateStatus.Downloading;
  const isReady = updater.status === AppUpdateStatus.Ready;
  const isError = updater.status === AppUpdateStatus.Error;
  const isCheckError =
    isError && updater.failedStage === AppUpdateStage.Check;
  const isDownloadError =
    isError && updater.failedStage === AppUpdateStage.Download;
  const isRelaunchError =
    isError && updater.failedStage === AppUpdateStage.Relaunch;
  const busy = isUpdateBusy(updater.status, updater.relaunching);
  const popoverHeading = updater.latestVersion
    ? t("updater.popoverTitle", { version: updater.latestVersion })
    : t("updater.sectionTitle");

  return (
    <div className="space-y-3">
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <div className="text-[13px] font-semibold text-slate-100 flex items-center gap-1.5">
            {isError ? (
              <AlertTriangle className="w-4 h-4 text-rose-400 shrink-0" />
            ) : (
              <ArrowUpCircle className="w-4 h-4 text-indigo-400 shrink-0" />
            )}
            <span className="truncate">{popoverHeading}</span>
          </div>
          {updater.latestVersion && (
            <p className="text-[11px] text-slate-400 font-mono mt-0.5">
              v{updater.currentVersion} → v{updater.latestVersion}
            </p>
          )}
        </div>
        <button
          type="button"
          onClick={onClose}
          aria-label={t("common.actions.close")}
          className="p-1 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer shrink-0"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      </div>

      {updater.releaseNotes && (
        <div className="rounded-xl bg-chrome border border-line-subtle px-3 py-2 max-h-44 overflow-y-auto select-text">
          <MarkdownBlock
            content={updater.releaseNotes}
            density="compact"
            className="text-slate-300"
          />
        </div>
      )}

      {isChecking && (
        <div
          data-testid="update-checking-status"
          className="rounded-xl bg-tint-subtle border border-line-subtle px-3 py-2 flex items-center gap-2 text-[11.5px] text-slate-300"
        >
          <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-300 shrink-0" />
          <span>{t("updater.statusChecking")}</span>
        </div>
      )}

      {isDownloading && (
        <div className="space-y-1.5" data-testid="update-download-progress">
          <div className="h-1.5 rounded-full bg-tint-strong overflow-hidden">
            <div
              className={`h-full bg-gradient-to-r from-indigo-500 to-sky-400 transition-all duration-200 ${
                pct === null ? "animate-pulse" : ""
              }`}
              style={{ width: `${pct ?? 40}%` }}
            />
          </div>
          <div className="flex items-center justify-between text-[11px] text-slate-400 font-mono tabular-nums">
            <span>{t("updater.downloadingDetail")}</span>
            <span>
              {updater.totalBytes
                ? `${formatByteSize(updater.downloadedBytes)} / ${formatByteSize(
                    updater.totalBytes
                  )}`
                : updater.downloadedBytes > 0
                ? formatByteSize(updater.downloadedBytes)
                : "…"}
            </span>
          </div>
        </div>
      )}

      {isError && updater.error && (
        <div
          role="alert"
          data-testid="update-error-alert"
          className="rounded-xl bg-rose-500/[0.1] border border-rose-400/35 px-3 py-2 flex items-start gap-2 text-[11.5px] text-rose-200 leading-relaxed select-text"
        >
          <AlertTriangle className="w-3.5 h-3.5 text-rose-400 shrink-0 mt-0.5" />
          <div className="min-w-0 space-y-0.5">
            <p className="font-medium text-rose-100">
              {isRelaunchError
                ? t("updater.relaunchErrorTitle")
                : updater.failedStage === AppUpdateStage.Check
                ? t("updater.checkErrorTitle")
                : t("updater.downloadErrorTitle")}
            </p>
            <p className="text-[11px] text-rose-200/90 break-words font-mono">
              {updater.error}
            </p>
          </div>
        </div>
      )}

      {(isReady || isRelaunchError) && activeWorkCount > 0 && (
        <div className="rounded-xl bg-amber-500/[0.09] border border-amber-400/30 px-3 py-2 flex items-start gap-2 text-[11.5px] text-amber-200 leading-relaxed">
          <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0 mt-0.5" />
          <span>
            {t("updater.runningTasksWarning", { count: activeWorkCount })}
          </span>
        </div>
      )}

      <div className="flex items-center justify-end gap-2 pt-0.5 flex-wrap">
        <button
          type="button"
          onClick={onClose}
          className="px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-200 hover:bg-tint transition-colors cursor-pointer"
        >
          {t("updater.laterBtn")}
        </button>

        {isError && (
          <button
            type="button"
            disabled={busy}
            onClick={onRecheck}
            data-testid="update-recheck-btn"
            className={
              isCheckError
                ? "inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer disabled:opacity-50"
                : "inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer disabled:opacity-45"
            }
          >
            <RefreshCw className="w-3 h-3" />
            <span>{t("updater.recheckBtn")}</span>
          </button>
        )}

        {(updater.status === AppUpdateStatus.Available || isDownloadError) && (
          <button
            type="button"
            disabled={busy}
            onClick={onDownload}
            data-testid="update-download-btn"
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 transition-colors cursor-pointer disabled:opacity-50"
          >
            <Download className="w-3.5 h-3.5" />
            <span>
              {isDownloadError
                ? t("updater.retryDownloadBtn")
                : t("updater.downloadBtn")}
            </span>
          </button>
        )}

        {(isReady || isRelaunchError) && (
          <button
            type="button"
            disabled={updater.relaunching}
            onClick={onRelaunch}
            data-testid="update-relaunch-btn"
            className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium transition-colors cursor-pointer disabled:opacity-60 ${
              activeWorkCount > 0
                ? "text-amber-100 bg-amber-600/80 hover:bg-amber-500"
                : "text-white bg-emerald-600 hover:bg-emerald-500"
            }`}
          >
            {updater.relaunching ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin" />
            ) : (
              <RotateCw className="w-3.5 h-3.5" />
            )}
            <span>
              {updater.relaunching
                ? t("updater.relaunchingBtn")
                : isRelaunchError
                ? t("updater.retryRelaunchBtn")
                : activeWorkCount > 0
                ? t("updater.relaunchAnywayBtn")
                : t("updater.relaunchBtn")}
            </span>
          </button>
        )}
      </div>
    </div>
  );
};

/**
 * Minimalist TopBar update indicator.
 * Renders NOTHING when up-to-date/idle so the header stays completely clean.
 * Appears when an update is available, downloading, ready to relaunch, or failed
 * during download/install/relaunch.
 *
 * Uses a body portal (`z-[9990]`) so the popover never gets occluded behind
 * pinned right-side drawers (`SlideDrawer` at `z-40`/`z-50` vs `TopBar` at `z-30`).
 */
export const UpdateBadge: React.FC = React.memo(() => {
  const { t } = useI18n();
  const updater = useAppUpdater();
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<UpdatePopoverPosition | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popoverRef = useRef<HTMLDivElement>(null);

  const activeWorkCount = useMemo(() => {
    const standaloneRunning = selectStandaloneTaskCounts(tasks).runningCount;
    const runningTeams = teams.filter((team) => isTeamRunning(team)).length;
    return standaloneRunning + runningTeams;
  }, [tasks, teams]);

  const updatePopoverPosition = useCallback(() => {
    if (typeof window === "undefined" || !triggerRef.current) return;
    const rect = triggerRef.current.getBoundingClientRect();
    setPos(
      computeUpdatePopoverPosition(rect, {
        width: window.innerWidth,
        height: window.innerHeight,
      })
    );
  }, []);

  useEffect(() => {
    if (!open) return;
    updatePopoverPosition();
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (
        (target && triggerRef.current?.contains(target)) ||
        (target && popoverRef.current?.contains(target))
      ) {
        return;
      }
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
      }
    };
    const onResize = () => updatePopoverPosition();
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("resize", onResize);
    };
  }, [open, updatePopoverPosition]);

  const visible = shouldShowUpdateBadge(updater);

  useEffect(() => {
    if (!visible && open) {
      setOpen(false);
    }
  }, [visible, open]);

  const handleToggle = useCallback(
    (e: React.MouseEvent<HTMLButtonElement>) => {
      e.stopPropagation();
      if (open) {
        setOpen(false);
        return;
      }
      updatePopoverPosition();
      setOpen(true);
    },
    [open, updatePopoverPosition]
  );

  const handleDownload = useCallback(async () => {
    const res = await appUpdater.downloadAndInstall();
    if (!res.ok) {
      appStoreActions.pushToast({
        type: "error",
        text: t("updater.statusDownloadError", { error: res.error }),
      });
    }
  }, [t]);

  const handleRelaunch = useCallback(async () => {
    const res = await appUpdater.relaunchApp();
    if (!res.ok) {
      appStoreActions.pushToast({
        type: "error",
        text: t("updater.statusRelaunchError", { error: res.error }),
      });
    }
  }, [t]);

  const handleRecheck = useCallback(async () => {
    const res = await appUpdater.checkForUpdates({ silent: false });
    if (!res.ok) {
      appStoreActions.pushToast({
        type: "error",
        text: t("updater.statusError", { error: res.error }),
      });
    } else if (appUpdater.getState().status === AppUpdateStatus.UpToDate) {
      appStoreActions.pushToast({
        type: "info",
        text: t("updater.statusUpToDate"),
      });
    }
  }, [t]);

  if (!visible) {
    return null;
  }

  const pct = computeDownloadPercent(
    updater.downloadedBytes,
    updater.totalBytes
  );
  const isChecking = updater.status === AppUpdateStatus.Checking;
  const isReady = updater.status === AppUpdateStatus.Ready;
  const isDownloading = updater.status === AppUpdateStatus.Downloading;
  const isError = updater.status === AppUpdateStatus.Error;
  const dialogLabel = updater.latestVersion
    ? t("updater.popoverTitle", { version: updater.latestVersion })
    : t("updater.sectionTitle");

  return (
    <div className="relative" data-tauri-drag-region="false">
      <button
        ref={triggerRef}
        type="button"
        data-testid="update-badge-trigger"
        data-tauri-drag-region="false"
        aria-expanded={open}
        aria-haspopup="dialog"
        onClick={handleToggle}
        className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium border transition-colors cursor-pointer ${
          isError
            ? "bg-rose-500/18 text-rose-200 border-rose-400/40 hover:bg-rose-500/28"
            : isReady
            ? "bg-emerald-500/18 text-emerald-200 border-emerald-400/40 hover:bg-emerald-500/28"
            : "bg-indigo-500/18 text-indigo-200 border-indigo-400/35 hover:bg-indigo-500/28"
        }`}
      >
        {isChecking || isDownloading || updater.relaunching ? (
          <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-300" />
        ) : isError ? (
          <AlertTriangle className="w-3.5 h-3.5 text-rose-300" />
        ) : isReady ? (
          <RotateCw className="w-3.5 h-3.5 text-emerald-300" />
        ) : (
          <ArrowUpCircle className="w-3.5 h-3.5 text-indigo-300" />
        )}
        <span>
          {updater.relaunching
            ? t("updater.badgeRelaunching")
            : isChecking
            ? t("updater.badgeChecking")
            : isDownloading
            ? pct !== null
              ? t("updater.badgeDownloadingPct", { pct })
              : t("updater.badgeDownloading")
            : isError
            ? t("updater.badgeError")
            : isReady
            ? t("updater.badgeReady")
            : t("updater.badgeAvailable", {
                version: updater.latestVersion ?? "",
              })}
        </span>
      </button>

      {open &&
        pos &&
        typeof document !== "undefined" &&
        createPortal(
          <div
            ref={popoverRef}
            role="dialog"
            aria-label={dialogLabel}
            data-testid="update-badge-popover"
            data-confirm-popover="true"
            data-tauri-drag-region="false"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => e.stopPropagation()}
            style={{
              position: "fixed",
              top: pos.top,
              left: pos.left,
              width: pos.width,
            }}
            className="z-[9990] max-w-[90vw] rounded-2xl bg-card-header border border-line-strong shadow-[0_18px_48px_rgba(0,0,0,0.75)] p-4 text-slate-200 select-none"
          >
            <UpdatePopoverCard
              updater={updater}
              activeWorkCount={activeWorkCount}
              onClose={() => setOpen(false)}
              onDownload={() => void handleDownload()}
              onRelaunch={() => void handleRelaunch()}
              onRecheck={() => void handleRecheck()}
            />
          </div>,
          document.body
        )}
    </div>
  );
});
