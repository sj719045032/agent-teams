/// <reference types="vite/client" />
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  AppUpdateStage,
  AppUpdateStatus,
  type AppUpdateState,
} from "../lib/appUpdater";
import {
  UpdatePopoverCard,
  computeUpdatePopoverPosition,
} from "../components/UpdateBadge";
import topBarSource from "../components/TopBar.tsx?raw";
import updateBadgeSource from "../components/UpdateBadge.tsx?raw";

function makeUpdaterState(
  overrides: Partial<AppUpdateState> = {}
): AppUpdateState {
  return {
    status: AppUpdateStatus.Available,
    currentVersion: "0.1.3",
    latestVersion: "0.1.4",
    releaseNotes: "## Highlights\n- Improved update popover reliability",
    downloadedBytes: 0,
    totalBytes: null,
    error: null,
    failedStage: null,
    relaunching: false,
    ...overrides,
  };
}

function renderPopover(
  state: AppUpdateState,
  options: { locale?: "zh-CN" | "en-US"; activeWorkCount?: number } = {}
): string {
  const noop = () => {};
  return renderToStaticMarkup(
    React.createElement(I18nProvider, {
      initialLocale: options.locale ?? "zh-CN",
      children: React.createElement(UpdatePopoverCard, {
        updater: state,
        activeWorkCount: options.activeWorkCount ?? 0,
        onClose: noop,
        onDownload: noop,
        onRelaunch: noop,
        onRecheck: noop,
      }),
    })
  );
}

describe("UpdateBadge positioning, layering, and feedback UI", () => {
  it("computes viewport-clamped fixed coordinates aligned to the trigger button", () => {
    const desktopPos = computeUpdatePopoverPosition(
      { right: 1120, bottom: 36 },
      { width: 1280, height: 840 }
    );
    expect(desktopPos).toEqual({
      top: 44,
      left: 780,
      width: 340,
    });

    // Clamps cleanly on narrow/compact windows
    const compactPos = computeUpdatePopoverPosition(
      { right: 200, bottom: 36 },
      { width: 380, height: 560 }
    );
    expect(compactPos.left).toBe(12);
    expect(compactPos.width).toBe(340);
    expect(compactPos.left + compactPos.width).toBeLessThanOrEqual(380 - 12);

    // Clamps width on extra-narrow viewports and top on very short viewports
    const tinyPos = computeUpdatePopoverPosition(
      { right: 290, bottom: 300 },
      { width: 300, height: 220 }
    );
    expect(tinyPos.width).toBe(276);
    expect(tinyPos.left).toBe(12);
    expect(tinyPos.top).toBe(60);
  });

  it("renders release notes and download CTA when an update is available", () => {
    const html = renderPopover(makeUpdaterState());
    expect(html).toContain("发现新版本 v0.1.4");
    expect(html).toContain("v0.1.3 → v0.1.4");
    expect(html).toContain("Improved update popover reliability");
    expect(html).toContain('data-testid="update-download-btn"');
    expect(html).toContain("下载并安装");
  });

  it("renders live downloading progress bar and byte counters", () => {
    const determinateHtml = renderPopover(
      makeUpdaterState({
        status: AppUpdateStatus.Downloading,
        downloadedBytes: 512 * 1024,
        totalBytes: 2 * 1024 * 1024,
      })
    );
    expect(determinateHtml).toContain('data-testid="update-download-progress"');
    expect(determinateHtml).toContain("512.0 KB / 2.0 MB");
    expect(determinateHtml).toContain("width:25%");

    const indeterminateHtml = renderPopover(
      makeUpdaterState({
        status: AppUpdateStatus.Downloading,
        downloadedBytes: 0,
        totalBytes: null,
      })
    );
    expect(indeterminateHtml).toContain("animate-pulse");
  });

  it("renders relaunch CTA, active-work warning, and relaunching loading state", () => {
    const readyHtml = renderPopover(
      makeUpdaterState({ status: AppUpdateStatus.Ready }),
      { activeWorkCount: 2 }
    );
    expect(readyHtml).toContain('data-testid="update-relaunch-btn"');
    expect(readyHtml).toContain("仍要重启更新");
    expect(readyHtml).toContain("当前有 2 个后台任务/小队正在运行");

    const relaunchingHtml = renderPopover(
      makeUpdaterState({ status: AppUpdateStatus.Ready, relaunching: true })
    );
    expect(relaunchingHtml).toContain("正在重启…");
    expect(relaunchingHtml).toContain("disabled");
  });

  it("renders explicit error alert and retry actions for download, relaunch, and check failures", () => {
    const downloadErrHtml = renderPopover(
      makeUpdaterState({
        status: AppUpdateStatus.Error,
        failedStage: AppUpdateStage.Download,
        error: "network timeout",
      })
    );
    expect(downloadErrHtml).toContain('role="alert"');
    expect(downloadErrHtml).toContain('data-testid="update-error-alert"');
    expect(downloadErrHtml).toContain("下载或安装更新失败");
    expect(downloadErrHtml).toContain("network timeout");
    expect(downloadErrHtml).toContain("重试下载");
    expect(downloadErrHtml).toContain("重新检查");

    const relaunchErrHtml = renderPopover(
      makeUpdaterState({
        status: AppUpdateStatus.Error,
        failedStage: AppUpdateStage.Relaunch,
        error: "restart denied",
      }),
      { locale: "en-US" }
    );
    expect(relaunchErrHtml).toContain("Failed to restart app to apply update");
    expect(relaunchErrHtml).toContain("restart denied");
    expect(relaunchErrHtml).toContain("Retry Restart");
    expect(relaunchErrHtml).toContain("Re-check");

    const checkErrHtml = renderPopover(
      makeUpdaterState({
        status: AppUpdateStatus.Error,
        failedStage: AppUpdateStage.Check,
        error: "HTTP 503",
      })
    );
    expect(checkErrHtml).toContain("检查更新失败");
    expect(checkErrHtml).toContain("HTTP 503");
    expect(checkErrHtml).toContain('data-testid="update-recheck-btn"');
    expect(checkErrHtml).not.toContain('data-testid="update-download-btn"');
    expect(checkErrHtml).not.toContain("重试下载");
  });

  it("renders checking indicator during re-check and falls back cleanly when latestVersion is null", () => {
    const checkingHtml = renderPopover(
      makeUpdaterState({
        status: AppUpdateStatus.Checking,
      })
    );
    expect(checkingHtml).toContain('data-testid="update-checking-status"');
    expect(checkingHtml).toContain("正在检查最新版本…");
    expect(checkingHtml).not.toContain('data-testid="update-download-btn"');

    const fallbackTitleHtml = renderPopover(
      makeUpdaterState({
        status: AppUpdateStatus.Error,
        latestVersion: null,
        failedStage: AppUpdateStage.Check,
        error: "offline",
      })
    );
    expect(fallbackTitleHtml).toContain("软件自动更新");
    expect(fallbackTitleHtml).not.toContain("发现新版本 v<");
  });

  it("renders UpdateBadge popover via body portal above SlideDrawer, isolates Escape, and disables Tauri drag region", () => {
    // TopBar right utility cluster must explicitly opt out of Tauri window drag region
    expect(topBarSource).toMatch(
      /data-tauri-drag-region="false"[\s\S]*?<UpdateBadge\s*\/>/
    );
    // UpdateBadge must portal to document.body at z-[9990] so pinned SlideDrawer (z-40/z-50) never occludes it
    expect(updateBadgeSource).toContain("createPortal(");
    expect(updateBadgeSource).toContain("document.body");
    expect(updateBadgeSource).toContain("z-[9990]");
    expect(updateBadgeSource).toContain('data-tauri-drag-region="false"');
    // Escape must be intercepted in capture phase and stop propagation so underlying drawers stay open
    expect(updateBadgeSource).toContain(
      'window.addEventListener("keydown", onKey, true)'
    );
    expect(updateBadgeSource).toContain("e.stopPropagation();");
  });
});
