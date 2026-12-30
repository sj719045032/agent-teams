import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ErrorBoundary } from "../components/ErrorBoundary";
import {
  DEFAULT_SLOW_IPC_THRESHOLD_MS,
  FrontendAnomalyKind,
  LONG_RUNNING_IPC_THRESHOLD_MS,
  MAX_ANOMALY_EVENTS,
  MAX_ERROR_EVENTS,
  createFrontendTelemetry,
  frontendTelemetry,
  getIpcSlowThresholdMs,
} from "../lib/frontendTelemetry";
import { useFrontendTelemetrySelector } from "../hooks/useFrontendObservability";

afterEach(() => {
  frontendTelemetry.clear();
});

describe("frontendTelemetry store", () => {
  it("tracks IPC call latency, failure rates, and command sorting", () => {
    let now = 1_700_000_000_000;
    const store = createFrontendTelemetry({ now: () => now });

    store.recordIpcCall({ command: "list_tasks", durationMs: 40, ok: true });
    store.recordIpcCall({ command: "list_tasks", durationMs: 80, ok: true });
    store.recordIpcCall({
      command: "get_task_diff",
      durationMs: 1850,
      ok: true,
    });
    store.recordIpcCall({
      command: "deliver_task",
      durationMs: 2500,
      ok: false,
      error: new Error("Verification receipt missing"),
    });

    const snap = store.getSnapshot();
    expect(snap.totalIpcCalls).toBe(4);
    expect(snap.ipcErrorCount).toBe(1);
    expect(snap.slowIpcCount).toBe(1); // deliver_task uses long-running threshold (10s), get_task_diff exceeds 1.5s
    expect(snap.ipcFailureRate).toBeCloseTo(0.25);
    expect(snap.maxIpcDurationMs).toBe(2500);

    // Commands with errors rank first, then slow commands, then fast commands
    expect(snap.ipcByCommand.map((c) => c.command)).toEqual([
      "deliver_task",
      "get_task_diff",
      "list_tasks",
    ]);
    expect(snap.ipcByCommand[0].lastError).toContain(
      "Verification receipt missing"
    );
    expect(snap.ipcByCommand[2].avgDurationMs).toBe(60);
    expect(snap.anomalies.map((a) => a.kind)).toEqual([
      FrontendAnomalyKind.IpcError,
      FrontendAnomalyKind.SlowIpc,
    ]);
  });

  it("applies interactive vs long-running thresholds and rate-limits severe slow IPC alerts", () => {
    let now = 1_700_000_000_000;
    const store = createFrontendTelemetry({
      now: () => now,
      alertCooldownMs: 30_000,
    });
    const alerts: string[] = [];
    const unsubscribe = store.onAnomalyAlert((evt) => {
      alerts.push(`${evt.kind}:${evt.source}`);
    });

    expect(getIpcSlowThresholdMs("list_tasks")).toBe(
      DEFAULT_SLOW_IPC_THRESHOLD_MS
    );
    for (const longCmd of [
      "send_master_message",
      "dispatch_task",
      "cleanup_task_worktree",
      "disband_team",
      "get_task_git_context",
    ]) {
      expect(getIpcSlowThresholdMs(longCmd)).toBe(
        LONG_RUNNING_IPC_THRESHOLD_MS
      );
    }

    // Long-running command at 5s is neither slow nor alert-worthy
    store.recordIpcCall({
      command: "send_master_message",
      durationMs: 5000,
      ok: true,
    });
    expect(alerts).toEqual([]);

    // Interactive command at 3500ms triggers severe alert
    store.recordIpcCall({
      command: "list_projects",
      durationMs: 3500,
      ok: true,
    });
    expect(alerts).toEqual(["slow_ipc:list_projects"]);

    // Repeated call within cooldown does not spam toast alert
    now += 10_000;
    store.recordIpcCall({
      command: "list_projects",
      durationMs: 4100,
      ok: true,
    });
    expect(alerts).toEqual(["slow_ipc:list_projects"]);

    // After cooldown expires, alert fires again
    now += 35_000;
    store.recordIpcCall({
      command: "list_projects",
      durationMs: 3800,
      ok: true,
    });
    expect(alerts).toEqual(["slow_ipc:list_projects", "slow_ipc:list_projects"]);

    unsubscribe();
  });

  it("measures resolved and rejected promises transparently via trackIpcInvoke", async () => {
    let perf = 100;
    const store = createFrontendTelemetry({ perfNow: () => perf });

    const value = await store.trackIpcInvoke("check_health", async () => {
      perf += 45;
      return { ok: true };
    });
    expect(value).toEqual({ ok: true });

    await expect(
      store.trackIpcInvoke("save_settings", async () => {
        perf += 120;
        throw new Error("disk full");
      })
    ).rejects.toThrow("disk full");

    const snap = store.getSnapshot();
    expect(snap.totalIpcCalls).toBe(2);
    expect(snap.ipcErrorCount).toBe(1);
    expect(snap.ipcByCommand[0].command).toBe("save_settings");
    expect(snap.ipcByCommand[0].maxDurationMs).toBe(120);
  });

  it("avoids subscriber notification loops on fast render commits while surfacing slow renders immediately", () => {
    const store = createFrontendTelemetry({ slowRenderThresholdMs: 50 });
    const listener = vi.fn();
    const unsub = store.subscribe(listener);

    // Fast commits mark dirty without firing subscriber notifications
    store.recordRenderTiming({ id: "MasterWorkspace", actualDurationMs: 8.4 });
    store.recordRenderTiming({ id: "MasterWorkspace", actualDurationMs: 12.6 });
    expect(listener).not.toHaveBeenCalled();

    // Explicit flush publishes accumulated fast commits
    store.flush();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(store.getSnapshot().totalRenderCommits).toBe(2);
    expect(store.getSnapshot().slowRenderCount).toBe(0);

    // Slow commit triggers immediate anomaly + notification
    store.recordRenderTiming({
      id: "MasterWorkspace",
      actualDurationMs: 74.2,
      phase: "update",
    });
    expect(listener).toHaveBeenCalledTimes(2);
    const snap = store.getSnapshot();
    expect(snap.slowRenderCount).toBe(1);
    expect(snap.maxRenderDurationMs).toBe(74.2);
    expect(snap.anomalies[0].kind).toBe(FrontendAnomalyKind.SlowRender);
    expect(snap.anomalies[0].source).toBe("MasterWorkspace");

    unsub();
  });

  it("caps error and anomaly ring buffers and resets cleanly on clear()", () => {
    const store = createFrontendTelemetry();
    for (let i = 0; i < MAX_ANOMALY_EVENTS + 10; i++) {
      store.recordError({
        kind: FrontendAnomalyKind.RuntimeError,
        source: `mod-${i}`,
        error: new Error(`boom ${i}`),
      });
    }

    const snap = store.getSnapshot();
    expect(snap.errors.length).toBe(MAX_ERROR_EVENTS);
    expect(snap.anomalies.length).toBe(MAX_ANOMALY_EVENTS);
    expect(snap.errors[0].message).toBe(`boom ${MAX_ANOMALY_EVENTS + 9}`);

    store.clear();
    const cleared = store.getSnapshot();
    expect(cleared.totalIpcCalls).toBe(0);
    expect(cleared.totalRenderCommits).toBe(0);
    expect(cleared.errorCount).toBe(0);
    expect(cleared.anomalies).toEqual([]);
  });

  it("records render errors into frontendTelemetry when ErrorBoundary catches", () => {
    const onError = vi.fn();
    const boundary = new ErrorBoundary({
      boundaryName: "SettingsModal",
      onError,
      children: React.createElement("div"),
    });

    const err = new Error("broken chart props");
    boundary.componentDidCatch(err, {
      componentStack: "\n    at BackendObservabilitySection\n    at SettingsModal",
    });

    expect(onError).toHaveBeenCalledTimes(1);
    const snap = frontendTelemetry.getSnapshot();
    expect(snap.errorCount).toBe(1);
    expect(snap.errors[0].kind).toBe(FrontendAnomalyKind.RenderError);
    expect(snap.errors[0].source).toBe("SettingsModal");
    expect(snap.errors[0].message).toBe("broken chart props");
    expect(snap.errors[0].stackPreview).toContain("BackendObservabilitySection");
  });

  it("defers snapshot rebuilding when unsubscribed and avoids tearing existing subscribers on subscribe()", () => {
    const store = createFrontendTelemetry();

    // Unsubscribed hot path: records multiple calls, then materializes cleanly on first subscribe
    store.recordIpcCall({ command: "list_tasks", durationMs: 12, ok: true });
    store.recordIpcCall({
      command: "list_tasks",
      durationMs: 20,
      ok: false,
      error: undefined,
    });

    const listenerA = vi.fn();
    const unsubA = store.subscribe(listenerA);
    const snapAfterSubA = store.getSnapshot();
    expect(snapAfterSubA.totalIpcCalls).toBe(2);
    expect(snapAfterSubA.ipcByCommand[0].lastError).toBe("undefined");

    // Fast render marks dirty without notifying listenerA
    store.recordRenderTiming({ id: "MasterWorkspace", actualDurationMs: 5 });
    expect(listenerA).not.toHaveBeenCalled();

    // Adding listenerB while listenerA is active must NOT silently mutate snapshot
    const listenerB = vi.fn();
    const unsubB = store.subscribe(listenerB);
    expect(store.getSnapshot()).toBe(snapAfterSubA);
    expect(listenerA).not.toHaveBeenCalled();

    // Explicit flush publishes consistently to every active subscriber
    store.flush();
    expect(listenerA).toHaveBeenCalledTimes(1);
    expect(listenerB).toHaveBeenCalledTimes(1);
    expect(store.getSnapshot().totalRenderCommits).toBe(1);

    unsubA();
    unsubB();
  });

  it("exposes selective snapshots via useFrontendTelemetrySelector without subscribing to unrelated fields", () => {
    const store = createFrontendTelemetry();
    const Probe: React.FC = () => {
      const hasErrors = useFrontendTelemetrySelector(
        (s) => s.errorCount > 0,
        Object.is,
        store
      );
      return React.createElement("span", null, hasErrors ? "ERR" : "OK");
    };

    expect(renderToStaticMarkup(React.createElement(Probe))).toBe(
      "<span>OK</span>"
    );

    // IPC calls alone do not flip errorCount > 0
    store.recordIpcCall({ command: "list_tasks", durationMs: 10, ok: true });
    expect(renderToStaticMarkup(React.createElement(Probe))).toBe(
      "<span>OK</span>"
    );

    // Frontend render/runtime error flips selector
    store.recordError({
      kind: FrontendAnomalyKind.RuntimeError,
      source: "test",
      error: new Error("boom"),
    });
    expect(renderToStaticMarkup(React.createElement(Probe))).toBe(
      "<span>ERR</span>"
    );
  });

  it("renders dismissible fixed overlay fallback when ErrorBoundary overlay + onDismiss are set", () => {
    const onDismiss = vi.fn();
    const boundary = new ErrorBoundary({
      boundaryName: "SettingsModal",
      overlay: true,
      fallbackTitle: "Overlay crashed",
      retryLabel: "Retry",
      dismissLabel: "Close",
      onDismiss,
      children: React.createElement("div", null, "ok"),
    });
    boundary.state = { hasError: true, message: "bad modal state" };

    const html = renderToStaticMarkup(boundary.render() as React.ReactElement);
    expect(html).toContain("fixed inset-0");
    expect(html).toContain("Overlay crashed");
    expect(html).toContain("bad modal state");
    expect(html).toContain("Retry");
    expect(html).toContain("Close");

    // Verify dismiss handler resets state and notifies parent
    const setStateSpy = vi.spyOn(boundary, "setState").mockImplementation(() => {});
    (boundary as unknown as { handleDismiss: () => void }).handleDismiss();
    expect(setStateSpy).toHaveBeenCalledWith({ hasError: false, message: "" });
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });
});
