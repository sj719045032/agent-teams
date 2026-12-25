import { describe, expect, it, vi } from "vitest";
import {
  computeDownloadPercent,
  createAppUpdater,
  formatByteSize,
  type UpdaterAdapter,
} from "../lib/appUpdater";

function createMockAdapter(
  overrides: Partial<UpdaterAdapter> = {}
): UpdaterAdapter {
  return {
    isTauri: () => true,
    isDev: () => false,
    getVersion: vi.fn(async () => "0.1.0"),
    check: vi.fn(async () => null),
    relaunch: vi.fn(async () => {}),
    ...overrides,
  };
}

describe("appUpdater", () => {
  it("computes clamped download percentage and human-readable byte sizes", () => {
    expect(computeDownloadPercent(0, null)).toBeNull();
    expect(computeDownloadPercent(0, 0)).toBeNull();
    expect(computeDownloadPercent(50, 200)).toBe(25);
    expect(computeDownloadPercent(300, 200)).toBe(100);

    expect(formatByteSize(0)).toBe("0 B");
    expect(formatByteSize(512)).toBe("512 B");
    expect(formatByteSize(2048)).toBe("2.0 KB");
    expect(formatByteSize(5 * 1024 * 1024)).toBe("5.0 MB");
  });

  it("handles up-to-date, available -> download progress -> ready -> relaunch flow", async () => {
    const downloadAndInstall = vi.fn(async (cb) => {
      cb?.({ event: "Started", data: { contentLength: 1000 } });
      cb?.({ event: "Progress", data: { chunkLength: 400 } });
      cb?.({ event: "Progress", data: { chunkLength: 600 } });
      cb?.({ event: "Finished" });
    });
    const relaunch = vi.fn(async () => {});
    const adapter = createMockAdapter({
      check: vi.fn(async () => ({
        version: "0.2.0",
        body: "Added Skill System v2 and Git PR lifecycle.",
        downloadAndInstall,
      })),
      relaunch,
    });

    const updater = createAppUpdater(adapter);
    await updater.checkForUpdates();

    expect(updater.getState().status).toBe("available");
    expect(updater.getState().latestVersion).toBe("0.2.0");
    expect(updater.getState().releaseNotes).toContain("Skill System v2");

    await updater.downloadAndInstall();
    expect(updater.getState().status).toBe("ready");
    expect(updater.getState().downloadedBytes).toBe(1000);
    expect(updater.getState().totalBytes).toBe(1000);

    await updater.relaunchApp();
    expect(relaunch).toHaveBeenCalledTimes(1);
  });

  it("swallows errors on silent background check but surfaces errors on manual check", async () => {
    const adapter = createMockAdapter({
      check: vi.fn(async () => {
        throw new Error("404 Not Found");
      }),
    });

    const updater = createAppUpdater(adapter);
    await updater.checkForUpdates({ silent: true });
    expect(updater.getState().status).toBe("idle");
    expect(updater.getState().error).toBeNull();

    await updater.checkForUpdates({ silent: false });
    expect(updater.getState().status).toBe("error");
    expect(updater.getState().error).toContain("404 Not Found");
  });
});
