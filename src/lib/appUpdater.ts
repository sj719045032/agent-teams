import { useSyncExternalStore } from "react";
import { getVersion } from "@tauri-apps/api/app";
import {
  check,
  type CheckOptions,
  type DownloadEvent,
  type DownloadOptions,
  type Update,
} from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { api } from "./api";

export const AppUpdateStatus = {
  Idle: "idle",
  Checking: "checking",
  UpToDate: "up_to_date",
  Available: "available",
  Downloading: "downloading",
  Ready: "ready",
  Error: "error",
} as const;

export type AppUpdateStatus =
  (typeof AppUpdateStatus)[keyof typeof AppUpdateStatus];

export const AppUpdateStage = {
  Check: "check",
  Download: "download",
  Relaunch: "relaunch",
} as const;

export type AppUpdateStage =
  (typeof AppUpdateStage)[keyof typeof AppUpdateStage];

export type AppUpdateActionResult =
  | { ok: true }
  | { ok: false; error: string; stage: AppUpdateStage };

export const CHECK_TIMEOUT_MS = 20_000;
export const DOWNLOAD_TIMEOUT_MS = 300_000;

export function isUpdateBusy(
  status: AppUpdateStatus,
  relaunching = false
): boolean {
  return (
    status === AppUpdateStatus.Checking ||
    status === AppUpdateStatus.Downloading ||
    relaunching
  );
}

export function isUpdateActionable(status: AppUpdateStatus): boolean {
  return (
    status === AppUpdateStatus.Available || status === AppUpdateStatus.Ready
  );
}

export function isUpdateBadgeVisible(
  status: AppUpdateStatus,
  latestVersion?: string | null,
  failedStage?: AppUpdateStage | null
): boolean {
  if (
    status === AppUpdateStatus.Available ||
    status === AppUpdateStatus.Downloading ||
    status === AppUpdateStatus.Ready
  ) {
    return true;
  }
  if (status === AppUpdateStatus.Checking) {
    return Boolean(latestVersion);
  }
  if (status === AppUpdateStatus.Error) {
    return (
      failedStage === AppUpdateStage.Download ||
      failedStage === AppUpdateStage.Relaunch ||
      Boolean(latestVersion)
    );
  }
  return false;
}

export function shouldShowUpdateBadge(
  state: Pick<AppUpdateState, "status" | "latestVersion" | "failedStage">
): boolean {
  return isUpdateBadgeVisible(
    state.status,
    state.latestVersion,
    state.failedStage
  );
}

export interface AppUpdateState {
  status: AppUpdateStatus;
  currentVersion: string;
  latestVersion: string | null;
  releaseNotes: string;
  downloadedBytes: number;
  totalBytes: number | null;
  error: string | null;
  failedStage: AppUpdateStage | null;
  relaunching: boolean;
}

export interface UpdaterHandle {
  version: string;
  body?: string;
  downloadAndInstall: (
    onEvent?: (progress: DownloadEvent) => void,
    options?: DownloadOptions
  ) => Promise<void>;
  close?: () => Promise<void>;
}

export interface UpdaterAdapter {
  isTauri: () => boolean;
  isDev: () => boolean;
  getVersion: () => Promise<string>;
  check: (options?: CheckOptions) => Promise<UpdaterHandle | null>;
  relaunch: () => Promise<void>;
  logEvent?: (
    level: "info" | "warn" | "error",
    stage: AppUpdateStage,
    message: string
  ) => void;
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function formatUpdaterError(err: unknown): string {
  if (err instanceof Error && err.message.trim()) {
    return err.message.trim();
  }
  if (typeof err === "string" && err.trim()) {
    return err.trim();
  }
  if (err && typeof err === "object") {
    const maybeMessage = (err as { message?: unknown }).message;
    if (typeof maybeMessage === "string" && maybeMessage.trim()) {
      return maybeMessage.trim();
    }
    try {
      const json = JSON.stringify(err);
      if (json && json !== "{}") return json;
    } catch {
      // fall through
    }
  }
  return "Unknown updater error";
}

export function computeDownloadPercent(
  downloadedBytes: number,
  totalBytes: number | null
): number | null {
  if (!totalBytes || totalBytes <= 0) return null;
  const pct = Math.round((downloadedBytes / totalBytes) * 100);
  return Math.max(0, Math.min(100, pct));
}

export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  return `${(kb / 1024).toFixed(1)} MB`;
}

function isStaleResourceError(message: string): boolean {
  return /\b(resource|rid)\b/i.test(message);
}

const DEFAULT_ADAPTER: UpdaterAdapter = {
  isTauri: isTauriRuntime,
  isDev: () =>
    Boolean(
      (import.meta as unknown as { env?: { DEV?: boolean } }).env?.DEV
    ),
  getVersion: () => getVersion(),
  check: (options?: CheckOptions) =>
    check(options) as Promise<Update | null>,
  relaunch: () => relaunch(),
  logEvent: (level, stage, message) => {
    if (!isTauriRuntime()) return;
    void api.logUpdaterEvent(level, stage, message).catch(() => {});
  },
};

export function createAppUpdater(adapter: UpdaterAdapter = DEFAULT_ADAPTER) {
  let state: AppUpdateState = {
    status: AppUpdateStatus.Idle,
    currentVersion: "0.1.0",
    latestVersion: null,
    releaseNotes: "",
    downloadedBytes: 0,
    totalBytes: null,
    error: null,
    failedStage: null,
    relaunching: false,
  };

  let pendingUpdate: UpdaterHandle | null = null;
  let initialized = false;
  let startupTimer: ReturnType<typeof setTimeout> | null = null;
  const listeners = new Set<() => void>();

  const emit = () => {
    for (const fn of listeners) fn();
  };

  const setState = (patch: Partial<AppUpdateState>) => {
    state = { ...state, ...patch };
    emit();
  };

  const log = (
    level: "info" | "warn" | "error",
    stage: AppUpdateStage,
    message: string
  ) => {
    try {
      adapter.logEvent?.(level, stage, message);
    } catch {
      // logging must never break updater flow
    }
  };

  const replacePendingUpdate = (next: UpdaterHandle | null) => {
    const prev = pendingUpdate;
    pendingUpdate = next;
    if (prev && prev !== next) {
      void prev.close?.().catch(() => {});
    }
  };

  const getState = () => state;

  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };

  const checkForUpdates = async (options?: {
    silent?: boolean;
  }): Promise<AppUpdateActionResult> => {
    const silent = Boolean(options?.silent);
    if (isUpdateBusy(state.status, state.relaunching)) {
      return { ok: true };
    }

    if (!adapter.isTauri()) {
      const msg = "Updater is only available inside the desktop app.";
      if (!silent) {
        setState({
          status: AppUpdateStatus.Error,
          failedStage: AppUpdateStage.Check,
          error: msg,
        });
      }
      return { ok: false, error: msg, stage: AppUpdateStage.Check };
    }

    setState({
      status: AppUpdateStatus.Checking,
      error: null,
      failedStage: null,
    });
    log("info", AppUpdateStage.Check, `checking updates (silent=${silent})`);
    try {
      const update = await adapter.check({ timeout: CHECK_TIMEOUT_MS });
      if (update) {
        replacePendingUpdate(update);
        setState({
          status: AppUpdateStatus.Available,
          latestVersion: update.version,
          releaseNotes: (update.body ?? "").trim(),
          downloadedBytes: 0,
          totalBytes: null,
          error: null,
          failedStage: null,
          relaunching: false,
        });
        log(
          "info",
          AppUpdateStage.Check,
          `update available: v${state.currentVersion} -> v${update.version}`
        );
      } else {
        replacePendingUpdate(null);
        setState({
          status: AppUpdateStatus.UpToDate,
          latestVersion: null,
          releaseNotes: "",
          downloadedBytes: 0,
          totalBytes: null,
          error: null,
          failedStage: null,
          relaunching: false,
        });
        log("info", AppUpdateStage.Check, `up to date: v${state.currentVersion}`);
      }
      return { ok: true };
    } catch (e) {
      const msg = formatUpdaterError(e);
      if (silent) {
        log("warn", AppUpdateStage.Check, `silent check failed: ${msg}`);
        setState({
          status: AppUpdateStatus.Idle,
          error: null,
          failedStage: null,
        });
      } else {
        log("error", AppUpdateStage.Check, `manual check failed: ${msg}`);
        setState({
          status: AppUpdateStatus.Error,
          failedStage: AppUpdateStage.Check,
          error: msg,
        });
      }
      return { ok: false, error: msg, stage: AppUpdateStage.Check };
    }
  };

  const downloadAndInstall = async (): Promise<AppUpdateActionResult> => {
    if (isUpdateBusy(state.status, state.relaunching)) {
      return { ok: true };
    }

    if (!adapter.isTauri()) {
      const msg = "Updater is only available inside the desktop app.";
      setState({
        status: AppUpdateStatus.Error,
        failedStage: AppUpdateStage.Download,
        error: msg,
      });
      return { ok: false, error: msg, stage: AppUpdateStage.Download };
    }

    setState({
      status: AppUpdateStatus.Downloading,
      downloadedBytes: 0,
      totalBytes: null,
      error: null,
      failedStage: null,
    });

    try {
      let targetUpdate = pendingUpdate;
      if (!targetUpdate) {
        log(
          "info",
          AppUpdateStage.Download,
          "pending update handle missing; re-checking before download"
        );
        const refreshed = await adapter.check({ timeout: CHECK_TIMEOUT_MS });
        if (!refreshed) {
          replacePendingUpdate(null);
          setState({
            status: AppUpdateStatus.UpToDate,
            latestVersion: null,
            releaseNotes: "",
            downloadedBytes: 0,
            totalBytes: null,
            error: null,
            failedStage: null,
          });
          log(
            "info",
            AppUpdateStage.Download,
            "re-check before download found no newer release"
          );
          return { ok: true };
        }
        replacePendingUpdate(refreshed);
        targetUpdate = refreshed;
        setState({
          latestVersion: refreshed.version,
          releaseNotes: (refreshed.body ?? "").trim(),
        });
      }

      log(
        "info",
        AppUpdateStage.Download,
        `downloading & installing v${targetUpdate.version}`
      );
      let downloaded = 0;
      let total: number | null = null;
      await targetUpdate.downloadAndInstall(
        (event: DownloadEvent) => {
          if (event.event === "Started") {
            total = event.data.contentLength ?? null;
            downloaded = 0;
            setState({ downloadedBytes: 0, totalBytes: total });
          } else if (event.event === "Progress") {
            downloaded += event.data.chunkLength;
            setState({ downloadedBytes: downloaded, totalBytes: total });
          } else if (event.event === "Finished") {
            setState({
              downloadedBytes: total ?? downloaded,
              totalBytes: total,
            });
          }
        },
        { timeout: DOWNLOAD_TIMEOUT_MS }
      );
      replacePendingUpdate(null);
      setState({
        status: AppUpdateStatus.Ready,
        error: null,
        failedStage: null,
        relaunching: false,
      });
      log(
        "info",
        AppUpdateStage.Download,
        `installed v${targetUpdate.version}; ready to relaunch`
      );
      return { ok: true };
    } catch (e) {
      const msg = formatUpdaterError(e);
      if (isStaleResourceError(msg)) {
        replacePendingUpdate(null);
      }
      log("error", AppUpdateStage.Download, `download/install failed: ${msg}`);
      setState({
        status: AppUpdateStatus.Error,
        failedStage: AppUpdateStage.Download,
        error: msg,
        relaunching: false,
      });
      return { ok: false, error: msg, stage: AppUpdateStage.Download };
    }
  };

  const relaunchApp = async (): Promise<AppUpdateActionResult> => {
    if (isUpdateBusy(state.status, state.relaunching)) {
      return { ok: true };
    }

    if (!adapter.isTauri()) {
      const msg = "Updater is only available inside the desktop app.";
      setState({
        status: AppUpdateStatus.Error,
        failedStage: AppUpdateStage.Relaunch,
        error: msg,
        relaunching: false,
      });
      return { ok: false, error: msg, stage: AppUpdateStage.Relaunch };
    }

    setState({
      relaunching: true,
      error: null,
      failedStage: null,
    });
    log(
      "info",
      AppUpdateStage.Relaunch,
      `relaunching to apply v${state.latestVersion ?? "unknown"}`
    );
    try {
      await adapter.relaunch();
      return { ok: true };
    } catch (e) {
      const msg = formatUpdaterError(e);
      log("error", AppUpdateStage.Relaunch, `relaunch failed: ${msg}`);
      setState({
        status: AppUpdateStatus.Error,
        failedStage: AppUpdateStage.Relaunch,
        relaunching: false,
        error: msg,
      });
      return { ok: false, error: msg, stage: AppUpdateStage.Relaunch };
    }
  };

  const init = () => {
    if (initialized) return;
    initialized = true;
    if (!adapter.isTauri()) return;

    adapter
      .getVersion()
      .then((ver) => {
        if (ver) setState({ currentVersion: ver });
      })
      .catch(() => {});

    // Silent background check ONLY in production desktop builds (skip in `tauri dev`)
    if (!adapter.isDev()) {
      startupTimer = setTimeout(() => {
        startupTimer = null;
        void checkForUpdates({ silent: true });
      }, 4000);
    }
  };

  const dispose = () => {
    if (startupTimer !== null) {
      clearTimeout(startupTimer);
      startupTimer = null;
    }
  };

  return {
    getState,
    subscribe,
    init,
    dispose,
    checkForUpdates,
    downloadAndInstall,
    relaunchApp,
  };
}

export const appUpdater = createAppUpdater();

export function useAppUpdater(): AppUpdateState {
  return useSyncExternalStore(
    appUpdater.subscribe,
    appUpdater.getState,
    appUpdater.getState
  );
}
