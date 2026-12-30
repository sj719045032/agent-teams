import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../i18n";
import {
  appStoreActions,
  createAppStore,
  selectTaskCiState,
} from "../store/appStore";
import {
  createBackendBridge,
  type BackendBridgeApi,
} from "../hooks/useBackendBridge";
import { CiStatusBadge } from "../components/CiStatusBadge";
import { TaskArtifactDrawer } from "../components/TaskArtifactDrawer";
import { InlineTaskCard } from "../components/InlineTaskCard";
import type { Task, TaskCiState, TaskCiUpdatedEvent } from "../types";

function makeCiState(overrides: Partial<TaskCiState> = {}): TaskCiState {
  return {
    taskId: "task-ci-1",
    prUrl: "https://github.com/acme/repo/pull/88",
    headSha: "a1b2c3d4e5f67890",
    status: "failing",
    totalChecks: 3,
    passedChecks: 2,
    failedChecks: 1,
    pendingChecks: 0,
    failedCheckNames: ["CI / cargo-test"],
    failureSummary: "Failed checks: CI / cargo-test\n\ntest_foo FAILED",
    runId: "99887766",
    healBlockedReason: null,
    healAttemptsForSha: 0,
    lastHealedSha: null,
    checkedAt: 1_700_000_000_000,
    updatedAt: 1_700_000_000_000,
    ...overrides,
  };
}

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: "task-ci-1",
    projectId: "proj-1",
    projectName: "agent-teams",
    title: "PR with CI checks",
    prompt: "Implement feature",
    status: "done",
    mode: "auto",
    model: "gemini-4-hydrogen-low",
    provider: "agy",
    isolationType: "worktree",
    workdir: "/workspace/wt-ci",
    branchName: "feat/ci-sensing",
    baseBranch: "main",
    prUrl: "https://github.com/acme/repo/pull/88",
    agyConversationId: "conv-1",
    latestStepText: "Done",
    finalSummary: "Ready for PR.",
    errorMessage: null,
    waitingReason: null,
    totalTokens: 500,
    diffFilesCount: 2,
    diffAdditions: 20,
    diffDeletions: 4,
    lastActivityAt: 1_700_000_002_000,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_002_000,
    ...overrides,
  };
}

afterEach(() => {
  appStoreActions.resetStore();
});

describe("CI state store & backend bridge propagation", () => {
  it("stores, selects, upserts, and cleans up TaskCiState on removeTask", () => {
    const store = createAppStore();
    const s1 = makeCiState({ taskId: "t1", status: "pending" });
    const s2 = makeCiState({ taskId: "t2", status: "passing", failedChecks: 0, passedChecks: 3 });

    store.setTaskCiStates([s1, s2]);
    expect(selectTaskCiState(store.getState().ciStatesByTask, "t1")?.status).toBe("pending");
    expect(selectTaskCiState(store.getState().ciStatesByTask, "t2")?.status).toBe("passing");

    store.upsertTaskCiState(makeCiState({ taskId: "t1", status: "failing" }));
    expect(selectTaskCiState(store.getState().ciStatesByTask, "t1")?.status).toBe("failing");

    store.removeTask("t1");
    expect(selectTaskCiState(store.getState().ciStatesByTask, "t1")).toBeNull();
    expect(selectTaskCiState(store.getState().ciStatesByTask, "t2")?.status).toBe("passing");
  });

  it("hydrates listTaskCiStates and merges live onTaskCiUpdated events without clobbering newer updates", async () => {
    const store = createAppStore();
    const ciListeners: Array<(evt: TaskCiUpdatedEvent) => void> = [];
    let resolveCiList!: (items: TaskCiState[]) => void;

    const noopUnsub = async () => () => {};
    const mockApi: BackendBridgeApi = {
      listProjects: vi.fn().mockResolvedValue([]),
      listTasks: vi.fn().mockResolvedValue([]),
      listMasterMessages: vi.fn().mockResolvedValue([]),
      getMasterRuntimeState: vi.fn().mockResolvedValue({
        busy: false,
        statusText: "",
        stream: { active: false, role: "assistant", text: "" },
        trace: { active: false, steps: [] },
        contextUsage: null,
      }),
      getSettings: vi.fn().mockResolvedValue(store.getState().settings),
      listAvailableModels: vi.fn().mockResolvedValue([]),
      detectProviders: vi.fn().mockResolvedValue([]),
      listSkills: vi.fn().mockResolvedValue([]),
      checkHealth: vi.fn().mockResolvedValue(null),
      listPendingApprovals: vi.fn().mockResolvedValue([]),
      listTeams: vi.fn().mockResolvedValue([]),
      listTaskCiStates: vi.fn(
        () =>
          new Promise<TaskCiState[]>((resolve) => {
            resolveCiList = resolve;
          })
      ),
      onTasksUpdated: noopUnsub,
      onTaskUpdated: noopUnsub,
      onProjectsUpdated: noopUnsub,
      onMasterMessagesUpdated: noopUnsub,
      onMasterBusy: noopUnsub,
      onMasterStream: noopUnsub,
      onMasterTrace: noopUnsub,
      onMasterContextUsage: noopUnsub,
      onHealthUpdated: noopUnsub,
      onSettingsUpdated: noopUnsub,
      onTaskStream: noopUnsub,
      onTaskQueuedFollowups: noopUnsub,
      onApprovalRequested: noopUnsub,
      onApprovalResolved: noopUnsub,
      onTeamsUpdated: noopUnsub,
      onSkillsChanged: noopUnsub,
      onTaskEvent: noopUnsub,
      onUiAction: noopUnsub,
      onTaskCiUpdated: async (cb) => {
        ciListeners.push(cb);
        return () => {
          const idx = ciListeners.indexOf(cb);
          if (idx >= 0) ciListeners.splice(idx, 1);
        };
      },
    };

    const bridge = createBackendBridge(
      {
        onSyncBackendLocale: () => {},
        onTaskEvent: () => {},
        onUiAction: () => {},
        onInitError: (err) => {
          throw err;
        },
      },
      { api: mockApi, store }
    );

    const startPromise = bridge.start();
    // Wait a microtask for listener attachment & hydration launch
    await new Promise((r) => setTimeout(r, 0));

    // Live CI update arrives BEFORE initial snapshot resolves
    const liveFailing = makeCiState({
      taskId: "t-live",
      status: "failing",
      healBlockedReason: "worktree_dirty",
    });
    for (const cb of ciListeners) {
      cb({ taskId: "t-live", ciState: liveFailing });
    }

    // Stale snapshot resolves with older pending status for t-live + passing for t-old
    resolveCiList([
      makeCiState({ taskId: "t-live", status: "pending", failedChecks: 0 }),
      makeCiState({ taskId: "t-old", status: "passing", failedChecks: 0, passedChecks: 3 }),
    ]);

    await startPromise;
    await new Promise((r) => setTimeout(r, 0));

    // Live delta must win over stale snapshot, while t-old is hydrated cleanly
    expect(selectTaskCiState(store.getState().ciStatesByTask, "t-live")?.status).toBe("failing");
    expect(
      selectTaskCiState(store.getState().ciStatesByTask, "t-live")?.healBlockedReason
    ).toBe("worktree_dirty");
    expect(selectTaskCiState(store.getState().ciStatesByTask, "t-old")?.status).toBe("passing");

    // Live null clear event removes stale CI state immediately (e.g. PR merged/closed)
    for (const cb of ciListeners) {
      cb({ taskId: "t-live", ciState: null });
    }
    expect(selectTaskCiState(store.getState().ciStatesByTask, "t-live")).toBeNull();

    // Transient IPC failure on reloadAll MUST NOT wipe existing ciStatesByTask
    mockApi.listTaskCiStates = vi.fn().mockRejectedValue(new Error("transient ipc error"));
    await bridge.reloadAll();
    await new Promise((r) => setTimeout(r, 0));
    expect(selectTaskCiState(store.getState().ciStatesByTask, "t-old")?.status).toBe("passing");

    bridge.dispose();
  });
});

describe("CiStatusBadge UI rendering", () => {
  it("renders dirty/shared blocked read-only notice and auto-heal status in zh-CN and en-US", () => {
    const dirtyHtmlZh = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(CiStatusBadge, {
          taskId: "task-ci-1",
          ciStateOverride: makeCiState({
            healBlockedReason: "worktree_dirty",
          }),
        }),
      })
    );
    expect(dirtyHtmlZh).toContain('data-testid="ci-status-badge"');
    expect(dirtyHtmlZh).toContain("CI 失败");
    expect(dirtyHtmlZh).toContain("a1b2c3d");
    expect(dirtyHtmlZh).toContain("工作区有未提交改动");
    expect(dirtyHtmlZh).toContain("CI / cargo-test");
    expect(dirtyHtmlZh).toContain("展开 CI 失败摘要");
    expect(dirtyHtmlZh).toContain('aria-expanded="false"');
    expect(dirtyHtmlZh).toContain('title="CI / cargo-test"');

    const sharedHtmlEn = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(CiStatusBadge, {
          taskId: "task-ci-1",
          ciStateOverride: makeCiState({
            healBlockedReason: "shared_worktree",
          }),
        }),
      })
    );
    expect(sharedHtmlEn).toContain("CI Failing");
    expect(sharedHtmlEn).toContain("Shared worktree");
    expect(sharedHtmlEn).toContain("Show CI failure summary");

    const healedHtmlZh = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(CiStatusBadge, {
          taskId: "task-ci-1",
          ciStateOverride: makeCiState({
            healBlockedReason: null,
            healAttemptsForSha: 1,
            lastHealedSha: "a1b2c3d4e5f67890",
          }),
        }),
      })
    );
    expect(healedHtmlZh).toContain('data-testid="ci-heal-triggered-badge"');
    expect(healedHtmlZh).toContain("已自动触发自愈修复");
  });

  it("hides unknown CI state with zero checks and renders compact pill in InlineTaskCard & TaskArtifactDrawer", () => {
    const unknownHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(CiStatusBadge, {
          taskId: "task-ci-1",
          compact: true,
          ciStateOverride: makeCiState({
            status: "unknown",
            totalChecks: 0,
            passedChecks: 0,
            failedChecks: 0,
          }),
        }),
      })
    );
    expect(unknownHtml).toBe("");

    appStoreActions.upsertTaskCiState(makeCiState({ healBlockedReason: "worktree_dirty" }));
    const task = makeTask();

    const cardHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(InlineTaskCard, {
          task,
          onInspectTask: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onArchiveTask: () => {},
          onQuoteTaskToMaster: () => {},
        }),
      })
    );
    expect(cardHtml).toContain('data-testid="ci-status-badge"');
    expect(cardHtml).toContain("CI 失败");

    const drawerHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskArtifactDrawer, {
          task,
          events: [],
          onClose: () => {},
          onRefreshEvents: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onDeleteTask: () => {},
          onQuoteToMaster: () => {},
        }),
      })
    );
    expect(drawerHtml).toContain('data-testid="ci-heal-blocked-badge"');
    expect(drawerHtml).toContain("CI / cargo-test");

    // Archived / worktree_cleaned tasks MUST NOT render stale CI failure badges or banners
    const archivedTask = makeTask({
      status: "archived",
      isolationType: "worktree_cleaned",
    });
    const archivedCardHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(InlineTaskCard, {
          task: archivedTask,
          onInspectTask: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onArchiveTask: () => {},
          onQuoteTaskToMaster: () => {},
        }),
      })
    );
    expect(archivedCardHtml).not.toContain('data-testid="ci-status-badge"');

    const archivedDrawerHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskArtifactDrawer, {
          task: archivedTask,
          events: [],
          onClose: () => {},
          onRefreshEvents: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onDeleteTask: () => {},
          onQuoteToMaster: () => {},
        }),
      })
    );
    expect(archivedDrawerHtml).not.toContain('data-testid="ci-heal-blocked-badge"');
  });
});
