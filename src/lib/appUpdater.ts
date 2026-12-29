import { useSyncExternalStore } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { check, type DownloadEvent, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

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

export function isUpdateBusy(status: AppUpdateStatus): boolean {
  return (
    status === AppUpdateStatus.Checking ||
    status === AppUpdateStatus.Downloading
  );
}

export function isUpdateActionable(status: AppUpdateStatus): boolean {
  return (
    status === AppUpdateStatus.Available || status === AppUpdateStatus.Ready
  );
}

export function isUpdateBadgeVisible(status: AppUpdateStatus): boolean {
  return (
    status === AppUpdateStatus.Available ||
    status === AppUpdateStatus.Downloading ||
    status === AppUpdateStatus.Ready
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
}

export interface UpdaterAdapter {
  isTauri: () => boolean;
  isDev: () => boolean;
  getVersion: () => Promise<string>;
  check: () => Promise<Pick<Update, "version" | "body" | "downloadAndInstall"> | null>;
  relaunch: () => Promise<void>;
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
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

const DEFAULT_ADAPTER: UpdaterAdapter = {
  isTauri: isTauriRuntime,
  isDev: () =>
    Boolean(
      (import.meta as unknown as { env?: { DEV?: boolean } }).env?.DEV
    ),
  getVersion: () => getVersion(),
  check: () => check(),
  relaunch: () => relaunch(),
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
  };

  let pendingUpdate: Pick<Update, "version" | "body" | "downloadAndInstall"> | null =
    null;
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

  const getState = () => state;

  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };

  const checkForUpdates = async (options?: { silent?: boolean }) => {
    const silent = Boolean(options?.silent);
    if (isUpdateBusy(state.status)) {
      return;
    }

    if (!adapter.isTauri()) {
      if (!silent) {
        setState({
          status: AppUpdateStatus.Error,
          error: "Updater is only available inside the desktop app.",
        });
      }
      return;
    }

    setState({ status: AppUpdateStatus.Checking, error: null });
    try {
      const update = await adapter.check();
      if (update) {
        pendingUpdate = update;
        setState({
          status: AppUpdateStatus.Available,
          latestVersion: update.version,
          releaseNotes: (update.body ?? "").trim(),
          downloadedBytes: 0,
          totalBytes: null,
          error: null,
        });
      } else {
        pendingUpdate = null;
        setState({
          status: AppUpdateStatus.UpToDate,
          latestVersion: null,
          releaseNotes: "",
          downloadedBytes: 0,
          totalBytes: null,
          error: null,
        });
      }
    } catch (e) {
      if (silent) {
        setState({ status: AppUpdateStatus.Idle, error: null });
      } else {
        setState({
          status: AppUpdateStatus.Error,
          error: e instanceof Error ? e.message : String(e),
        });
      }
    }
  };

  const downloadAndInstall = async () => {
    if (!pendingUpdate || state.status === AppUpdateStatus.Downloading) return;
    setState({
      status: AppUpdateStatus.Downloading,
      downloadedBytes: 0,
      totalBytes: null,
      error: null,
    });
    try {
      let downloaded = 0;
      let total: number | null = null;
      await pendingUpdate.downloadAndInstall((event: DownloadEvent) => {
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
      });
      setState({ status: AppUpdateStatus.Ready, error: null });
    } catch (e) {
      setState({
        status: AppUpdateStatus.Error,
        error: e instanceof Error ? e.message : String(e),
      });
    }
  };

  const relaunchApp = async () => {
    try {
      await adapter.relaunch();
    } catch (e) {
      setState({
        status: AppUpdateStatus.Error,
        error: e instanceof Error ? e.message : String(e),
      });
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
