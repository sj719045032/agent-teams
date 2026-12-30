import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../i18n";
import { ThemeProvider } from "../theme";
import {
  AttentionApprovalKind,
  AttentionCategory,
  AttentionPrimaryAction,
  createAppStore,
  selectAttentionBadgeCount,
  selectAttentionCounts,
  selectAttentionGroups,
  selectAttentionInbox,
  selectAttentionItemsByCategory,
  selectHasUrgentAttention,
} from "../store/appStore";
import {
  createBackendBridge,
  doesTaskUpdateAffectAttention,
  type BackendBridgeApi,
} from "../hooks/useBackendBridge";
import { TopBar, resolveTopBarMenuToggle } from "../components/TopBar";
import { AttentionInboxDrawer } from "../components/AttentionInboxDrawer";
import { resolveSlideDrawerZIndexClass } from "../components/SlideDrawer";
import topBarSource from "../components/TopBar.tsx?raw";
import appSource from "../App.tsx?raw";
import type {
  AttentionInboxSnapshot,
  AttentionItem,
  PendingApproval,
  Task,
} from "../types";

function makeAttentionItem(
  overrides: Partial<AttentionItem> & Pick<AttentionItem, "id" | "category">
): AttentionItem {
  return {
    priority:
      overrides.category === AttentionCategory.PendingApproval
        ? 0
        : overrides.category === AttentionCategory.VerificationExhausted
        ? 1
        : 2,
    primaryAction:
      overrides.category === AttentionCategory.PendingApproval
        ? AttentionPrimaryAction.ResolveApproval
        : overrides.category === AttentionCategory.VerificationExhausted
        ? AttentionPrimaryAction.InspectVerification
        : AttentionPrimaryAction.ReviewAndDeliver,
    projectId: "proj-1",
    projectName: "agent-teams",
    title: `Item ${overrides.id}`,
    summary: "Summary",
    diffFilesCount: 0,
    diffAdditions: 0,
    diffDeletions: 0,
    verifyRetriesUsed: 0,
    maxAutoVerifyRetries: 2,
    hasVerifyCommand: true,
    canMergeLocally: false,
    canCreatePr: false,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_001_000,
    ...overrides,
  };
}

function makeSampleSnapshot(): AttentionInboxSnapshot {
  const approvalItem = makeAttentionItem({
    id: "approval:apr-1",
    category: AttentionCategory.PendingApproval,
    approvalId: "apr-1",
    approvalKind: AttentionApprovalKind.Approval,
    taskId: "task-wait",
    title: "Run integration tests",
    summary: "cargo test --workspace",
    detail: "Execute workspace test suite",
    provider: "claude",
  });
  const questionItem = makeAttentionItem({
    id: "approval:apr-q",
    category: AttentionCategory.PendingApproval,
    approvalId: "apr-q",
    approvalKind: AttentionApprovalKind.Question,
    taskId: "task-q",
    title: "Select rollout strategy",
    summary: "Choose target rollout tier",
    provider: "agy",
  });
  const gateItem = makeAttentionItem({
    id: "approval:apr-gate",
    category: AttentionCategory.PendingApproval,
    approvalId: "apr-gate",
    approvalKind: AttentionApprovalKind.WorkflowGate,
    taskId: "task-release",
    workflowRunId: "wf-1",
    workflowStepId: "step-3",
    title: "Release v0.2.0",
    summary: "Confirm signed tag push",
    provider: "agy",
  });
  const verifyExhaustedItem = makeAttentionItem({
    id: "verify:task-fail",
    category: AttentionCategory.VerificationExhausted,
    taskId: "task-fail",
    teamId: "team-1",
    teamTitle: "Review Team",
    memberName: "coder",
    title: "Fix auth token refresh",
    summary: "pnpm test && cargo test",
    detail: "AssertionError: expected 200 to be 401",
    provider: "codex",
    branchName: "fix/auth-refresh",
    diffFilesCount: 3,
    diffAdditions: 42,
    diffDeletions: 8,
    verifyRetriesUsed: 2,
    maxAutoVerifyRetries: 2,
    latestReceiptPassed: false,
    latestReceiptExitCode: 1,
    latestReceiptCommand: "pnpm test && cargo test",
  });
  const readyDeliveryItem = makeAttentionItem({
    id: "deliver:task-ready",
    category: AttentionCategory.ReadyForDelivery,
    taskId: "task-ready",
    title: "Add Attention Inbox drawer",
    summary: "Implemented Needs Attention inbox and TopBar badge.",
    provider: "agy",
    branchName: "feat/attention-inbox",
    diffFilesCount: 6,
    diffAdditions: 320,
    diffDeletions: 15,
    latestReceiptPassed: true,
    latestReceiptExitCode: 0,
    latestReceiptCommand: "pnpm test",
    canMergeLocally: true,
    canCreatePr: true,
  });

  return {
    counts: {
      total: 5,
      pendingApprovals: 3,
      verificationExhausted: 1,
      readyForDelivery: 1,
    },
    items: [
      approvalItem,
      questionItem,
      gateItem,
      verifyExhaustedItem,
      readyDeliveryItem,
    ],
  };
}

function makeSampleApprovals(): PendingApproval[] {
  return [
    {
      approvalId: "apr-1",
      taskId: "task-wait",
      projectName: "agent-teams",
      taskTitle: "Run integration tests",
      provider: "claude",
      toolName: "Bash",
      kind: "command",
      interactionType: "approval",
      title: "cargo test --workspace",
      detail: "Execute workspace test suite",
      createdAt: 1_700_000_000_000,
    },
    {
      approvalId: "apr-q",
      taskId: "task-q",
      projectName: "agent-teams",
      taskTitle: "Select rollout strategy",
      provider: "agy",
      toolName: "ask_question",
      kind: "question",
      interactionType: "question",
      title: "Choose target rollout tier",
      detail: "Pick canary or full",
      questions: [
        {
          id: "q1",
          header: "Rollout",
          question: "Which rollout channel should we target?",
          options: [
            { id: "canary", label: "Canary 10%", description: "Safe staged rollout" },
            { id: "prod", label: "Full 100%", description: "Immediate release" },
          ],
          multiSelect: false,
          allowOther: false,
          isSecret: false,
        },
      ],
      createdAt: 1_700_000_000_100,
    },
    {
      approvalId: "apr-gate",
      taskId: "task-release",
      projectName: "agent-teams",
      taskTitle: "Release v0.2.0",
      provider: "agy",
      toolName: "workflow_gate",
      kind: "workflow_gate",
      interactionType: "workflow_gate",
      workflowRunId: "wf-1",
      workflowStepId: "step-3",
      title: "Confirm signed tag push",
      detail: "All checks passed.",
      gateMetadata: {
        runbookName: "Release Desktop",
        targetVersion: "v0.2.0",
        irreversible: true,
        commitCommand: "pnpm run release:local -- --create-tag",
      },
      createdAt: 1_700_000_000_200,
    },
  ];
}

function makeTask(id: string, overrides: Partial<Task> = {}): Task {
  return {
    id,
    projectId: "proj-1",
    projectName: "agent-teams",
    title: `Task ${id}`,
    prompt: "Do work",
    status: "done",
    mode: "auto",
    model: "",
    provider: "agy",
    isolationType: "worktree",
    workdir: `/tmp/${id}`,
    branchName: `feat/${id}`,
    baseBranch: "main",
    agyConversationId: null,
    latestStepText: "done",
    finalSummary: "Finished",
    errorMessage: null,
    waitingReason: null,
    totalTokens: 0,
    diffFilesCount: 2,
    diffAdditions: 20,
    diffDeletions: 4,
    teamId: null,
    memberName: "",
    lastActivityAt: 1_700_000_000_000,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_001_000,
    ...overrides,
  };
}

describe("attentionSelectors & appStore attentionInbox slice", () => {
  it("uses backend attentionInbox snapshot as single source of truth and groups cleanly", () => {
    const store = createAppStore();
    const snapshot = makeSampleSnapshot();
    store.setAttentionInbox(snapshot);

    const state = store.getState();
    expect(selectAttentionInbox(state)).toBe(snapshot);
    expect(selectAttentionBadgeCount(state)).toBe(5);
    expect(selectAttentionCounts(state)).toEqual({
      total: 5,
      pendingApprovals: 3,
      verificationExhausted: 1,
      readyForDelivery: 1,
    });
    expect(selectHasUrgentAttention(selectAttentionCounts(state))).toBe(true);

    const groups = selectAttentionGroups(snapshot.items);
    expect(groups.pendingApprovals).toHaveLength(3);
    expect(groups.verificationExhausted).toHaveLength(1);
    expect(groups.readyForDelivery).toHaveLength(1);

    expect(
      selectAttentionItemsByCategory(
        snapshot.items,
        AttentionCategory.VerificationExhausted
      ).map((i) => i.id)
    ).toEqual(["verify:task-fail"]);
  });

  it("falls back to pendingApprovals only before initial attentionInbox hydration", () => {
    const store = createAppStore();
    store.setPendingApprovals(makeSampleApprovals());

    const fallback = selectAttentionInbox(store.getState());
    expect(fallback.counts).toEqual({
      total: 3,
      pendingApprovals: 3,
      verificationExhausted: 0,
      readyForDelivery: 0,
    });
    expect(fallback.items.map((i) => i.approvalKind)).toEqual([
      AttentionApprovalKind.Approval,
      AttentionApprovalKind.Question,
      AttentionApprovalKind.WorkflowGate,
    ]);
  });

  it("optimistically removes attention items and recomputes counts accurately", () => {
    const store = createAppStore();
    store.setAttentionInbox(makeSampleSnapshot());

    store.removeAttentionItem("approval:apr-1");
    expect(selectAttentionCounts(store.getState())).toEqual({
      total: 4,
      pendingApprovals: 2,
      verificationExhausted: 1,
      readyForDelivery: 1,
    });

    store.removeAttentionItem("verify:task-fail");
    store.removeAttentionItem("approval:apr-q");
    store.removeAttentionItem("approval:apr-gate");
    expect(selectAttentionCounts(store.getState())).toEqual({
      total: 1,
      pendingApprovals: 0,
      verificationExhausted: 0,
      readyForDelivery: 1,
    });
    expect(selectHasUrgentAttention(selectAttentionCounts(store.getState()))).toBe(
      false
    );
  });
});

describe("useBackendBridge attention inbox hydration and coalesced refresh", () => {
  it("hydrates getAttentionInbox, handles live attention-inbox-updated, and coalesces event refreshes", async () => {
    const store = createAppStore();
    const initialSnapshot = makeSampleSnapshot();
    const refreshedSnapshot: AttentionInboxSnapshot = {
      counts: {
        total: 1,
        pendingApprovals: 0,
        verificationExhausted: 0,
        readyForDelivery: 1,
      },
      items: [initialSnapshot.items[4]],
    };

    let emitTaskUpdated: ((task: Task) => void) | undefined;
    let emitAttentionUpdated: ((snap: AttentionInboxSnapshot) => void) | undefined;
    const getAttentionInbox = vi
      .fn<() => Promise<AttentionInboxSnapshot>>()
      .mockResolvedValueOnce(initialSnapshot)
      .mockResolvedValueOnce(refreshedSnapshot);

    const mockApi: BackendBridgeApi = {
      listProjects: vi.fn(async () => []),
      listTasks: vi.fn(async () => []),
      listMasterMessages: vi.fn(async () => []),
      getMasterRuntimeState: vi.fn(async () => ({
        busy: false,
        statusText: "",
        stream: { active: false, role: "assistant", text: "" },
        trace: { active: false, steps: [] },
      })),
      getSettings: vi.fn(async () => store.getState().settings),
      listAvailableModels: vi.fn(async () => []),
      detectProviders: vi.fn(async () => []),
      listSkills: vi.fn(async () => []),
      checkHealth: vi.fn(async () => ({
        agyFound: true,
        agyPath: "agy",
        mcpReady: true,
        masterConnected: true,
        logFile: "/tmp/log",
        warnings: [],
      })),
      listPendingApprovals: vi.fn(async () => []),
      listTeams: vi.fn(async () => []),
      getAttentionInbox,
      onTasksUpdated: vi.fn(async () => () => {}),
      onTaskUpdated: vi.fn(async (cb) => {
        emitTaskUpdated = cb;
        return () => {};
      }),
      onProjectsUpdated: vi.fn(async () => () => {}),
      onMasterMessagesUpdated: vi.fn(async () => () => {}),
      onMasterBusy: vi.fn(async () => () => {}),
      onMasterStream: vi.fn(async () => () => {}),
      onMasterTrace: vi.fn(async () => () => {}),
      onMasterContextUsage: vi.fn(async () => () => {}),
      onHealthUpdated: vi.fn(async () => () => {}),
      onSettingsUpdated: vi.fn(async () => () => {}),
      onTaskStream: vi.fn(async () => () => {}),
      onTaskQueuedFollowups: vi.fn(async () => () => {}),
      onApprovalRequested: vi.fn(async () => () => {}),
      onApprovalResolved: vi.fn(async () => () => {}),
      onAttentionInboxUpdated: vi.fn(async (cb) => {
        emitAttentionUpdated = cb;
        return () => {};
      }),
      onTeamsUpdated: vi.fn(async () => () => {}),
      onSkillsChanged: vi.fn(async () => () => {}),
      onTaskEvent: vi.fn(async () => () => {}),
      onUiAction: vi.fn(async () => () => {}),
    };

    const bridge = createBackendBridge(
      {
        onSyncBackendLocale: () => {},
        onTaskEvent: () => {},
        onUiAction: () => {},
        onInitError: () => {},
      },
      { api: mockApi, store }
    );

    vi.useFakeTimers();
    try {
      await bridge.start();
      expect(selectAttentionBadgeCount(store.getState())).toBe(5);
      expect(getAttentionInbox).toHaveBeenCalledTimes(1);

      // Burst of five rapid task/team updates coalesces into a single 250ms debounced refresh
      emitTaskUpdated?.(makeTask("task-1"));
      emitTaskUpdated?.(makeTask("task-2"));
      emitTaskUpdated?.(makeTask("task-3"));
      emitTaskUpdated?.(makeTask("task-4"));
      emitTaskUpdated?.(makeTask("task-5"));
      await vi.advanceTimersByTimeAsync(200);
      expect(getAttentionInbox).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(60);

      expect(getAttentionInbox).toHaveBeenCalledTimes(2);
      expect(selectAttentionBadgeCount(store.getState())).toBe(1);

      // Direct push event immediately updates store
      emitAttentionUpdated?.({
        counts: {
          total: 0,
          pendingApprovals: 0,
          verificationExhausted: 0,
          readyForDelivery: 0,
        },
        items: [],
      });
      expect(selectAttentionBadgeCount(store.getState())).toBe(0);

      bridge.dispose();
    } finally {
      vi.useRealTimers();
    }
  });

  it("ignores slow hydration getAttentionInbox when a newer approval event refresh resolves first", async () => {
    const store = createAppStore();
    let resolveSlowHydration!: (snap: AttentionInboxSnapshot) => void;
    const slowHydrationPromise = new Promise<AttentionInboxSnapshot>((res) => {
      resolveSlowHydration = res;
    });

    const freshSnapshot: AttentionInboxSnapshot = {
      counts: {
        total: 1,
        pendingApprovals: 1,
        verificationExhausted: 0,
        readyForDelivery: 0,
      },
      items: [makeSampleSnapshot().items[0]],
    };
    const staleHydrationSnapshot: AttentionInboxSnapshot = {
      counts: {
        total: 0,
        pendingApprovals: 0,
        verificationExhausted: 0,
        readyForDelivery: 0,
      },
      items: [],
    };

    let emitApprovalRequested: ((approval: PendingApproval) => void) | undefined;
    const getAttentionInbox = vi
      .fn<() => Promise<AttentionInboxSnapshot>>()
      .mockReturnValueOnce(slowHydrationPromise)
      .mockResolvedValueOnce(freshSnapshot);

    const mockApi: BackendBridgeApi = {
      listProjects: vi.fn(async () => []),
      listTasks: vi.fn(async () => []),
      listMasterMessages: vi.fn(async () => []),
      getMasterRuntimeState: vi.fn(async () => ({
        busy: false,
        statusText: "",
        stream: { active: false, role: "assistant", text: "" },
        trace: { active: false, steps: [] },
      })),
      getSettings: vi.fn(async () => store.getState().settings),
      listAvailableModels: vi.fn(async () => []),
      detectProviders: vi.fn(async () => []),
      listSkills: vi.fn(async () => []),
      checkHealth: vi.fn(async () => ({
        agyFound: true,
        agyPath: "agy",
        mcpReady: true,
        masterConnected: true,
        logFile: "/tmp/log",
        warnings: [],
      })),
      listPendingApprovals: vi.fn(async () => []),
      listTeams: vi.fn(async () => []),
      getAttentionInbox,
      onTasksUpdated: vi.fn(async () => () => {}),
      onTaskUpdated: vi.fn(async () => () => {}),
      onProjectsUpdated: vi.fn(async () => () => {}),
      onMasterMessagesUpdated: vi.fn(async () => () => {}),
      onMasterBusy: vi.fn(async () => () => {}),
      onMasterStream: vi.fn(async () => () => {}),
      onMasterTrace: vi.fn(async () => () => {}),
      onMasterContextUsage: vi.fn(async () => () => {}),
      onHealthUpdated: vi.fn(async () => () => {}),
      onSettingsUpdated: vi.fn(async () => () => {}),
      onTaskStream: vi.fn(async () => () => {}),
      onTaskQueuedFollowups: vi.fn(async () => () => {}),
      onApprovalRequested: vi.fn(async (cb) => {
        emitApprovalRequested = cb;
        return () => {};
      }),
      onApprovalResolved: vi.fn(async () => () => {}),
      onAttentionInboxUpdated: vi.fn(async () => () => {}),
      onTeamsUpdated: vi.fn(async () => () => {}),
      onSkillsChanged: vi.fn(async () => () => {}),
      onTaskEvent: vi.fn(async () => () => {}),
      onUiAction: vi.fn(async () => () => {}),
    };

    const bridge = createBackendBridge(
      {
        onSyncBackendLocale: () => {},
        onTaskEvent: () => {},
        onUiAction: () => {},
        onInitError: () => {},
      },
      { api: mockApi, store }
    );

    vi.useFakeTimers();
    try {
      await bridge.start();
      // Arrival of live approval triggers reqSeq #2 after debounce before slow hydration reqSeq #1 resolves
      emitApprovalRequested?.(makeSampleApprovals()[0]);
      await vi.advanceTimersByTimeAsync(300);
      expect(selectAttentionBadgeCount(store.getState())).toBe(1);

      // Slow hydration now finishes with stale empty snapshot — must be discarded
      resolveSlowHydration(staleHydrationSnapshot);
      await Promise.resolve();
      await Promise.resolve();
      expect(selectAttentionBadgeCount(store.getState())).toBe(1);
      expect(selectAttentionInbox(store.getState())).toEqual(freshSnapshot);

      bridge.dispose();
    } finally {
      vi.useRealTimers();
    }
  });

  it("skips attention refresh on streaming running step/token heartbeats and refreshes on state transitions", async () => {
    const runningTask = makeTask("task-stream", {
      status: "running",
      latestStepText: "Reading files...",
      totalTokens: 100,
    });
    const heartbeatTask = {
      ...runningTask,
      latestStepText: "Editing component...",
      totalTokens: 450,
      lastActivityAt: runningTask.lastActivityAt + 5000,
      updatedAt: runningTask.updatedAt + 5000,
    };
    const doneTask = { ...heartbeatTask, status: "done" as const };

    expect(doesTaskUpdateAffectAttention(undefined, runningTask)).toBe(true);
    expect(doesTaskUpdateAffectAttention(runningTask, heartbeatTask)).toBe(false);
    expect(doesTaskUpdateAffectAttention(heartbeatTask, doneTask)).toBe(true);
    expect(
      doesTaskUpdateAffectAttention(doneTask, {
        ...doneTask,
        prUrl: "https://github.com/org/repo/pull/1",
      })
    ).toBe(true);

    const store = createAppStore();
    let emitTaskUpdated: ((task: Task) => void) | undefined;
    const getAttentionInbox = vi.fn(async () => makeSampleSnapshot());

    const mockApi: BackendBridgeApi = {
      listProjects: vi.fn(async () => []),
      listTasks: vi.fn(async () => [runningTask]),
      listMasterMessages: vi.fn(async () => []),
      getMasterRuntimeState: vi.fn(async () => ({
        busy: false,
        statusText: "",
        stream: { active: false, role: "assistant", text: "" },
        trace: { active: false, steps: [] },
      })),
      getSettings: vi.fn(async () => store.getState().settings),
      listAvailableModels: vi.fn(async () => []),
      detectProviders: vi.fn(async () => []),
      listSkills: vi.fn(async () => []),
      checkHealth: vi.fn(async () => ({
        agyFound: true,
        agyPath: "agy",
        mcpReady: true,
        masterConnected: true,
        logFile: "/tmp/log",
        warnings: [],
      })),
      listPendingApprovals: vi.fn(async () => []),
      listTeams: vi.fn(async () => []),
      getAttentionInbox,
      onTasksUpdated: vi.fn(async () => () => {}),
      onTaskUpdated: vi.fn(async (cb) => {
        emitTaskUpdated = cb;
        return () => {};
      }),
      onProjectsUpdated: vi.fn(async () => () => {}),
      onMasterMessagesUpdated: vi.fn(async () => () => {}),
      onMasterBusy: vi.fn(async () => () => {}),
      onMasterStream: vi.fn(async () => () => {}),
      onMasterTrace: vi.fn(async () => () => {}),
      onMasterContextUsage: vi.fn(async () => () => {}),
      onHealthUpdated: vi.fn(async () => () => {}),
      onSettingsUpdated: vi.fn(async () => () => {}),
      onTaskStream: vi.fn(async () => () => {}),
      onTaskQueuedFollowups: vi.fn(async () => () => {}),
      onApprovalRequested: vi.fn(async () => () => {}),
      onApprovalResolved: vi.fn(async () => () => {}),
      onAttentionInboxUpdated: vi.fn(async () => () => {}),
      onTeamsUpdated: vi.fn(async () => () => {}),
      onSkillsChanged: vi.fn(async () => () => {}),
      onTaskEvent: vi.fn(async () => () => {}),
      onUiAction: vi.fn(async () => () => {}),
    };

    const bridge = createBackendBridge(
      {
        onSyncBackendLocale: () => {},
        onTaskEvent: () => {},
        onUiAction: () => {},
        onInitError: () => {},
      },
      { api: mockApi, store }
    );

    vi.useFakeTimers();
    try {
      await bridge.start();
      expect(getAttentionInbox).toHaveBeenCalledTimes(1);

      // Pure streaming progress heartbeat must NOT trigger a backend query
      emitTaskUpdated?.(heartbeatTask);
      await vi.advanceTimersByTimeAsync(300);
      expect(getAttentionInbox).toHaveBeenCalledTimes(1);

      // Transition to done MUST trigger a backend query after debounce
      emitTaskUpdated?.(doneTask);
      await vi.advanceTimersByTimeAsync(300);
      expect(getAttentionInbox).toHaveBeenCalledTimes(2);

      bridge.dispose();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("TopBar attention badge & AttentionInboxDrawer rendering", () => {
  const noop = () => {};
  const asyncNoop = async () => {};

  it("renders TopBar attention badge with count when items exist and hides numeric badge at zero", () => {
    const htmlWithItems = renderToStaticMarkup(
      React.createElement(
        ThemeProvider,
        null,
        React.createElement(I18nProvider, {
          initialLocale: "zh-CN",
          children: React.createElement(TopBar, {
            tasks: [],
            projects: [],
            teams: [],
            runningCount: 0,
            attentionCount: 0,
            attentionCounts: {
              total: 5,
              pendingApprovals: 3,
              verificationExhausted: 1,
              readyForDelivery: 1,
            },
            attentionDrawerOpen: false,
            onToggleAttentionInbox: noop,
            compact: false,
            onToggleCompact: noop,
            onOpenSettings: noop,
            onInspectTask: noop,
            onStopTask: noop,
            onResumeTask: noop,
            onQuickApprove: noop,
            onQuickMerge: noop,
            onArchiveTask: noop,
            onArchiveAllDone: noop,
            onUnarchiveTask: noop,
            onDeleteTask: noop,
            onQuoteTaskToMaster: noop,
            onQuoteProjectToMaster: noop,
            onDeleteProject: noop,
            onPromptMaster: noop,
          }),
        })
      )
    );

    expect(htmlWithItems).toContain('data-testid="topbar-attention-trigger"');
    expect(htmlWithItems).toContain('data-testid="topbar-attention-badge"');
    expect(htmlWithItems).toContain("待我处理");
    expect(htmlWithItems).toContain(">5<");

    const htmlZero = renderToStaticMarkup(
      React.createElement(
        ThemeProvider,
        null,
        React.createElement(I18nProvider, {
          initialLocale: "en-US",
          children: React.createElement(TopBar, {
            tasks: [],
            projects: [],
            teams: [],
            runningCount: 0,
            attentionCount: 0,
            attentionCounts: {
              total: 0,
              pendingApprovals: 0,
              verificationExhausted: 0,
              readyForDelivery: 0,
            },
            attentionDrawerOpen: false,
            onToggleAttentionInbox: noop,
            compact: false,
            onToggleCompact: noop,
            onOpenSettings: noop,
            onInspectTask: noop,
            onStopTask: noop,
            onResumeTask: noop,
            onQuickApprove: noop,
            onQuickMerge: noop,
            onArchiveTask: noop,
            onArchiveAllDone: noop,
            onUnarchiveTask: noop,
            onDeleteTask: noop,
            onQuoteTaskToMaster: noop,
            onQuoteProjectToMaster: noop,
            onDeleteProject: noop,
            onPromptMaster: noop,
          }),
        })
      )
    );

    expect(htmlZero).toContain('data-testid="topbar-attention-trigger"');
    expect(htmlZero).not.toContain('data-testid="topbar-attention-badge"');
    expect(htmlZero).toContain("Inbox");
  });

  it("renders all 3 attention categories with shared gate/question components in zh-CN and en-US", () => {
    const snapshot = makeSampleSnapshot();
    const approvals = makeSampleApprovals();
    const tasks = [makeTask("task-fail"), makeTask("task-ready")];

    const htmlZh = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AttentionInboxDrawer, {
          inbox: snapshot,
          pendingApprovals: approvals,
          tasks,
          onClose: noop,
          onRefresh: asyncNoop,
          onResolveApproval: asyncNoop,
          onInspectTask: noop,
          onOpenTeamBoard: noop,
          onRunVerification: asyncNoop,
          onDeliverTask: asyncNoop,
          onResumeTask: noop,
          onArchiveTask: noop,
          onQuoteTaskToMaster: noop,
        }),
      })
    );

    expect(htmlZh).toContain('data-testid="attention-inbox-drawer"');
    expect(htmlZh).toContain("等待审批 / 提问 / 工作流闸门");
    expect(htmlZh).toContain("验证门禁重试耗尽 · 待人工处理");
    expect(htmlZh).toContain("已完成 · 待验收交付");
    expect(htmlZh).toContain("放行一次");
    expect(htmlZh).toContain('data-testid="workflow-gate-card"');
    expect(htmlZh).toContain("Canary 10%");
    expect(htmlZh).toContain("验证重试耗尽 (2/2)");
    expect(htmlZh).toContain("重新验证");
    expect(htmlZh).toContain("验证并合入");
    // Must never leak internal field/tool names in user-facing UI copy (AGENTS.md §1.6)
    expect(htmlZh).not.toContain("pendingApprovals");
    expect(htmlZh).not.toContain("deliver_task");
    expect(htmlZh).not.toContain("verify_command");

    const htmlEn = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(AttentionInboxDrawer, {
          inbox: snapshot,
          pendingApprovals: approvals,
          tasks,
          onClose: noop,
          onRefresh: asyncNoop,
          onResolveApproval: asyncNoop,
          onInspectTask: noop,
          onOpenTeamBoard: noop,
          onRunVerification: asyncNoop,
          onDeliverTask: asyncNoop,
          onResumeTask: noop,
          onArchiveTask: noop,
          onQuoteTaskToMaster: noop,
        }),
      })
    );

    expect(htmlEn).toContain("Needs Attention");
    expect(htmlEn).toContain("Approvals, Questions &amp; Workflow Gates");
    expect(htmlEn).toContain("Verification Retries Exhausted");
    expect(htmlEn).toContain("Completed · Ready for Review &amp; Delivery");
    expect(htmlEn).toContain("Allow Once");
    expect(htmlEn).toContain("Re-verify");
    expect(htmlEn).toContain("Verify &amp; Merge");
  });

  it("renders clean Inbox Zero empty state when there are no attention items", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AttentionInboxDrawer, {
          inbox: {
            counts: {
              total: 0,
              pendingApprovals: 0,
              verificationExhausted: 0,
              readyForDelivery: 0,
            },
            items: [],
          },
          pendingApprovals: [],
          tasks: [],
          onClose: noop,
          onRefresh: asyncNoop,
          onResolveApproval: asyncNoop,
          onInspectTask: noop,
          onOpenTeamBoard: noop,
          onRunVerification: asyncNoop,
          onDeliverTask: asyncNoop,
          onResumeTask: noop,
          onArchiveTask: noop,
          onQuoteTaskToMaster: noop,
        }),
      })
    );

    expect(html).toContain('data-testid="attention-inbox-empty"');
    expect(html).toContain("已全部清零");
  });

  it("hides verification action and badge on ReadyForDelivery items when project has no verify_command", () => {
    const unconfiguredItem = makeAttentionItem({
      id: "deliver:task-no-verify",
      category: AttentionCategory.ReadyForDelivery,
      taskId: "task-no-verify",
      title: "Docs update without verify command",
      diffFilesCount: 1,
      diffAdditions: 10,
      diffDeletions: 2,
      hasVerifyCommand: false,
      latestReceiptPassed: null,
      canMergeLocally: true,
      canCreatePr: true,
    });

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AttentionInboxDrawer, {
          inbox: {
            counts: {
              total: 1,
              pendingApprovals: 0,
              verificationExhausted: 0,
              readyForDelivery: 1,
            },
            items: [unconfiguredItem],
          },
          pendingApprovals: [],
          tasks: [makeTask("task-no-verify")],
          onClose: noop,
          onRefresh: asyncNoop,
          onResolveApproval: asyncNoop,
          onInspectTask: noop,
          onOpenTeamBoard: noop,
          onRunVerification: asyncNoop,
          onDeliverTask: asyncNoop,
          onResumeTask: noop,
          onArchiveTask: noop,
          onQuoteTaskToMaster: noop,
        }),
      })
    );

    expect(html).toContain("审改动");
    expect(html).toContain('data-testid="attention-overflow-');
    expect(html).not.toContain("运行验证");
    expect(html).not.toContain("尚未验证");
    expect(html).not.toContain("验证并合入");
  });

  it("enforces mutual exclusion and z-index layering between TopBar popovers and right-side drawers", () => {
    // 1. Opening any TopBar dropdown while attention drawer is open closes the drawer
    for (const menu of ["projects", "tasks", "teams"] as const) {
      expect(resolveTopBarMenuToggle(null, menu, true)).toEqual({
        nextMenu: menu,
        shouldCloseAttentionDrawer: true,
      });
      expect(resolveTopBarMenuToggle(null, menu, false)).toEqual({
        nextMenu: menu,
        shouldCloseAttentionDrawer: false,
      });
      expect(resolveTopBarMenuToggle(menu, menu, true)).toEqual({
        nextMenu: null,
        shouldCloseAttentionDrawer: false,
      });
    }
    expect(resolveTopBarMenuToggle("tasks", "projects", true)).toEqual({
      nextMenu: "projects",
      shouldCloseAttentionDrawer: true,
    });

    // 2. TopBar closes open menu when attention drawer opens (both on trigger click & via effect),
    //    and App wires onCloseAttentionInbox into TopBar
    expect(topBarSource).toContain("if (attentionDrawerOpen)");
    expect(topBarSource).toContain("setOpenMenu(null);");
    expect(topBarSource).toContain("onCloseAttentionInbox?.();");
    expect(appSource).toContain(
      "onCloseAttentionInbox={handleCloseAttentionInbox}"
    );

    // 3. Pinned SlideDrawer (z-20 / z-[25]) stays strictly below TopBar (z-30),
    //    while unpinned modal SlideDrawer (z-40 / z-50) stays above TopBar
    expect(resolveSlideDrawerZIndexClass({ pinned: true, stacked: false })).toBe(
      "z-20"
    );
    expect(resolveSlideDrawerZIndexClass({ pinned: true, stacked: true })).toBe(
      "z-[25]"
    );
    expect(resolveSlideDrawerZIndexClass({ pinned: false, stacked: false })).toBe(
      "z-40"
    );
    expect(resolveSlideDrawerZIndexClass({ pinned: false, stacked: true })).toBe(
      "z-50"
    );
    expect(
      resolveSlideDrawerZIndexClass({
        pinned: true,
        stacked: true,
        zIndexClass: "z-[60]",
      })
    ).toBe("z-[60]");

    const pinnedDrawerHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AttentionInboxDrawer, {
          inbox: {
            counts: {
              total: 0,
              pendingApprovals: 0,
              verificationExhausted: 0,
              readyForDelivery: 0,
            },
            items: [],
          },
          pendingApprovals: [],
          tasks: [],
          pinned: true,
          onClose: noop,
          onRefresh: asyncNoop,
          onResolveApproval: asyncNoop,
          onInspectTask: noop,
          onOpenTeamBoard: noop,
          onRunVerification: asyncNoop,
          onDeliverTask: asyncNoop,
          onResumeTask: noop,
          onArchiveTask: noop,
          onQuoteTaskToMaster: noop,
        }),
      })
    );
    expect(pinnedDrawerHtml).toContain("z-20 top-11 bottom-0 right-0");
    expect(topBarSource).toContain("relative z-30");
  });
});
