import { describe, expect, it, vi } from "vitest";
import {
  AppUpdateStage,
  AppUpdateStatus,
  CHECK_TIMEOUT_MS,
  DOWNLOAD_TIMEOUT_MS,
  computeDownloadPercent,
  createAppUpdater,
  formatByteSize,
  formatUpdaterError,
  shouldShowUpdateBadge,
  type UpdaterAdapter,
} from "../lib/appUpdater";

function createMockAdapter(
  overrides: Partial<UpdaterAdapter> = {}
): UpdaterAdapter {
  return {
    isTauri: () => true,
    isDev: () => false,
    getVersion: vi.fn(async () => "0.1.3"),
    check: vi.fn(async () => null),
    relaunch: vi.fn(async () => {}),
    logEvent: vi.fn(),
    ...overrides,
  };
}

describe("appUpdater", () => {
  it("computes clamped download percentage, byte sizes, and clean error text", () => {
    expect(computeDownloadPercent(0, null)).toBeNull();
    expect(computeDownloadPercent(0, 0)).toBeNull();
    expect(computeDownloadPercent(50, 200)).toBe(25);
    expect(computeDownloadPercent(300, 200)).toBe(100);

    expect(formatByteSize(0)).toBe("0 B");
    expect(formatByteSize(512)).toBe("512 B");
    expect(formatByteSize(2048)).toBe("2.0 KB");
    expect(formatByteSize(5 * 1024 * 1024)).toBe("5.0 MB");

    expect(formatUpdaterError(new Error("TLS handshake failed"))).toBe(
      "TLS handshake failed"
    );
    expect(formatUpdaterError("signature mismatch")).toBe("signature mismatch");
    expect(formatUpdaterError({ message: "permission denied" })).toBe(
      "permission denied"
    );
    expect(formatUpdaterError({})).toBe("Unknown updater error");
  });

  it("handles available -> download progress -> ready -> relaunch flow with timeouts and logging", async () => {
    const downloadAndInstall = vi.fn(async (cb) => {
      cb?.({ event: "Started", data: { contentLength: 1000 } });
      cb?.({ event: "Progress", data: { chunkLength: 400 } });
      cb?.({ event: "Progress", data: { chunkLength: 600 } });
      cb?.({ event: "Finished" });
    });
    const closeHandle = vi.fn(async () => {});
    const relaunch = vi.fn(async () => {});
    const check = vi.fn(async () => ({
      version: "0.1.4",
      body: "Added Skill System v2 and Git PR lifecycle.",
      downloadAndInstall,
      close: closeHandle,
    }));
    const logEvent = vi.fn();
    const adapter = createMockAdapter({
      check,
      relaunch,
      logEvent,
    });

    const updater = createAppUpdater(adapter);
    const checkRes = await updater.checkForUpdates();
    expect(checkRes).toEqual({ ok: true });
    expect(check).toHaveBeenCalledWith({ timeout: CHECK_TIMEOUT_MS });

    expect(updater.getState().status).toBe(AppUpdateStatus.Available);
    expect(updater.getState().latestVersion).toBe("0.1.4");
    expect(updater.getState().releaseNotes).toContain("Skill System v2");
    expect(shouldShowUpdateBadge(updater.getState())).toBe(true);

    const downloadRes = await updater.downloadAndInstall();
    expect(downloadRes).toEqual({ ok: true });
    expect(downloadAndInstall).toHaveBeenCalledWith(expect.any(Function), {
      timeout: DOWNLOAD_TIMEOUT_MS,
    });
    expect(updater.getState().status).toBe(AppUpdateStatus.Ready);
    expect(updater.getState().downloadedBytes).toBe(1000);
    expect(updater.getState().totalBytes).toBe(1000);
    expect(updater.getState().failedStage).toBeNull();
    // Installed Rust Update handle is released once Ready
    expect(closeHandle).toHaveBeenCalledTimes(1);

    const relaunchRes = await updater.relaunchApp();
    expect(relaunchRes).toEqual({ ok: true });
    expect(relaunch).toHaveBeenCalledTimes(1);
    expect(logEvent).toHaveBeenCalled();
  });

  it("swallows errors on silent background check but surfaces errors on manual check", async () => {
    const logEvent = vi.fn();
    const adapter = createMockAdapter({
      check: vi.fn(async () => {
        throw new Error("404 Not Found");
      }),
      logEvent,
    });

    const updater = createAppUpdater(adapter);
    const silentRes = await updater.checkForUpdates({ silent: true });
    expect(silentRes.ok).toBe(false);
    expect(updater.getState().status).toBe(AppUpdateStatus.Idle);
    expect(updater.getState().error).toBeNull();
    expect(shouldShowUpdateBadge(updater.getState())).toBe(false);

    const manualRes = await updater.checkForUpdates({ silent: false });
    expect(manualRes).toEqual({
      ok: false,
      error: "404 Not Found",
      stage: AppUpdateStage.Check,
    });
    expect(updater.getState().status).toBe(AppUpdateStatus.Error);
    expect(updater.getState().failedStage).toBe(AppUpdateStage.Check);
    expect(updater.getState().error).toContain("404 Not Found");
    // Manual check failure without a discovered version should not show TopBar badge
    expect(shouldShowUpdateBadge(updater.getState())).toBe(false);
    expect(logEvent).toHaveBeenCalledWith(
      "error",
      AppUpdateStage.Check,
      expect.stringContaining("404 Not Found")
    );
  });

  it("keeps UpdateBadge visible and actionable when downloadAndInstall fails, and allows retry", async () => {
    let attempt = 0;
    const downloadAndInstall = vi.fn(async () => {
      attempt += 1;
      if (attempt === 1) {
        throw "Failed to verify minisign signature";
      }
    });
    const logEvent = vi.fn();
    const adapter = createMockAdapter({
      check: vi.fn(async () => ({
        version: "0.1.4",
        body: "Release notes for v0.1.4",
        downloadAndInstall,
      })),
      logEvent,
    });

    const updater = createAppUpdater(adapter);
    await updater.checkForUpdates();

    const failRes = await updater.downloadAndInstall();
    expect(failRes).toEqual({
      ok: false,
      error: "Failed to verify minisign signature",
      stage: AppUpdateStage.Download,
    });
    const errState = updater.getState();
    expect(errState.status).toBe(AppUpdateStatus.Error);
    expect(errState.failedStage).toBe(AppUpdateStage.Download);
    expect(errState.error).toBe("Failed to verify minisign signature");
    expect(errState.latestVersion).toBe("0.1.4");
    expect(errState.releaseNotes).toBe("Release notes for v0.1.4");
    expect(shouldShowUpdateBadge(errState)).toBe(true);
    expect(logEvent).toHaveBeenCalledWith(
      "error",
      AppUpdateStage.Download,
      expect.stringContaining("Failed to verify minisign signature")
    );

    const retryRes = await updater.downloadAndInstall();
    expect(retryRes).toEqual({ ok: true });
    expect(updater.getState().status).toBe(AppUpdateStatus.Ready);
    expect(updater.getState().error).toBeNull();
    expect(updater.getState().failedStage).toBeNull();
  });

  it("re-checks automatically on retry after a stale resource error and closes replaced handles", async () => {
    const closeFirst = vi.fn(async () => {});
    const firstDownload = vi.fn(async () => {
      throw new Error("Invalid resource id 42");
    });
    const secondDownload = vi.fn(async () => {});

    const check = vi
      .fn()
      .mockResolvedValueOnce({
        version: "0.1.4",
        body: "First handle",
        downloadAndInstall: firstDownload,
        close: closeFirst,
      })
      .mockResolvedValueOnce({
        version: "0.1.4",
        body: "Refreshed handle",
        downloadAndInstall: secondDownload,
      });

    const updater = createAppUpdater(createMockAdapter({ check }));
    await updater.checkForUpdates();

    const firstRes = await updater.downloadAndInstall();
    expect(firstRes.ok).toBe(false);
    expect(closeFirst).toHaveBeenCalledTimes(1);

    // Retry should NOT silently no-op; it re-checks and downloads with the fresh handle
    const secondRes = await updater.downloadAndInstall();
    expect(secondRes).toEqual({ ok: true });
    expect(check).toHaveBeenCalledTimes(2);
    expect(secondDownload).toHaveBeenCalledTimes(1);
    expect(updater.getState().status).toBe(AppUpdateStatus.Ready);
  });

  it("surfaces relaunch errors without hiding the badge and prevents concurrent relaunch calls", async () => {
    let rejectRelaunch: ((reason?: unknown) => void) | undefined;
    const relaunch = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise<void>((_resolve, reject) => {
            rejectRelaunch = reject;
          })
      )
      .mockResolvedValueOnce(undefined);

    const adapter = createMockAdapter({
      check: vi.fn(async () => ({
        version: "0.1.4",
        body: "Notes",
        downloadAndInstall: vi.fn(async () => {}),
      })),
      relaunch,
    });

    const updater = createAppUpdater(adapter);
    await updater.checkForUpdates();
    await updater.downloadAndInstall();

    const firstCall = updater.relaunchApp();
    expect(updater.getState().relaunching).toBe(true);
    // Concurrent call while relaunching is ignored
    await updater.relaunchApp();
    expect(relaunch).toHaveBeenCalledTimes(1);

    if (!rejectRelaunch) {
      throw new Error("expected rejectRelaunch to be captured");
    }
    rejectRelaunch(new Error("OS restart blocked"));
    const failRes = await firstCall;
    expect(failRes).toEqual({
      ok: false,
      error: "OS restart blocked",
      stage: AppUpdateStage.Relaunch,
    });
    expect(updater.getState().status).toBe(AppUpdateStatus.Error);
    expect(updater.getState().failedStage).toBe(AppUpdateStage.Relaunch);
    expect(updater.getState().relaunching).toBe(false);
    expect(shouldShowUpdateBadge(updater.getState())).toBe(true);

    const retryRes = await updater.relaunchApp();
    expect(retryRes).toEqual({ ok: true });
    expect(relaunch).toHaveBeenCalledTimes(2);
  });

  it("keeps badge visible during re-check after error and blocks concurrent download/relaunch while checking", async () => {
    let resolveRecheck: ((val: null) => void) | undefined;
    const downloadAndInstall = vi.fn(async () => {
      throw new Error("temporary network drop");
    });
    const relaunch = vi.fn(async () => {});
    const check = vi
      .fn()
      .mockResolvedValueOnce({
        version: "0.1.4",
        body: "Notes",
        downloadAndInstall,
      })
      .mockImplementationOnce(
        () =>
          new Promise<null>((resolve) => {
            resolveRecheck = resolve;
          })
      );

    const updater = createAppUpdater(createMockAdapter({ check, relaunch }));

    // Initial check before any latestVersion is known keeps TopBar clean
    expect(
      shouldShowUpdateBadge({
        status: AppUpdateStatus.Checking,
        latestVersion: null,
        failedStage: null,
      })
    ).toBe(false);

    await updater.checkForUpdates();
    await updater.downloadAndInstall();
    expect(updater.getState().status).toBe(AppUpdateStatus.Error);

    // Start re-check from error state -> status becomes Checking, latestVersion stays "0.1.4"
    const recheckPromise = updater.checkForUpdates({ silent: false });
    expect(updater.getState().status).toBe(AppUpdateStatus.Checking);
    expect(shouldShowUpdateBadge(updater.getState())).toBe(true);

    // Concurrent downloadAndInstall / relaunchApp during Checking must be ignored (no race)
    await updater.downloadAndInstall();
    await updater.relaunchApp();
    expect(downloadAndInstall).toHaveBeenCalledTimes(1);
    expect(relaunch).not.toHaveBeenCalled();

    if (!resolveRecheck) {
      throw new Error("expected resolveRecheck to be captured");
    }
    resolveRecheck(null);
    await recheckPromise;

    expect(updater.getState().status).toBe(AppUpdateStatus.UpToDate);
    expect(shouldShowUpdateBadge(updater.getState())).toBe(false);
  });
});
