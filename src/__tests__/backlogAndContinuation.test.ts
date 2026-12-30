import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  appStoreActions,
  createAppStore,
  selectBacklogItems,
  selectContinuationsForTrigger,
  selectOpenBacklogItems,
} from "../store/appStore";
import { BacklogWidget } from "../components/widgets/BacklogWidget";
import { TaskFollowupComposer } from "../components/task-drawer/TaskFollowupComposer";
import {
  computeLatestSingletonOwners,
  getWidgetLifecycle,
  isRegisteredWidgetType,
} from "../components/widgets/widgetDirectives";
import {
  createBackendBridge,
  type BackendBridgeApi,
} from "../hooks/useBackendBridge";
import type { BacklogItem, PendingContinuation } from "../types";

const SAMPLE_ITEMS: BacklogItem[] = [
  {
    id: "bl-p2-open",
    projectId: "proj-1",
    projectName: "agent-teams",
    title: "清理旧文档链接",
    description: "",
    status: "pending",
    priority: "p2",
    userCommitment: "用户拍板：低优收尾",
    linkedTaskId: null,
    linkedTeamId: null,
    linkedWorkflowRunId: null,
    sortOrder: 0,
    createdAt: 1_700_000_001_000,
    updatedAt: 1_700_000_001_000,
    completedAt: null,
  },
  {
    id: "bl-p0-active",
    projectId: "proj-1",
    projectName: "agent-teams",
    title: "实现项目待办与动态续推",
    description: "防噪音写入 + 运行中补挂续推",
    status: "in_progress",
    priority: "p0",
    userCommitment: "用户拍板：本轮核心目标",
    linkedTaskId: "task-1",
    linkedTeamId: "team-1",
    linkedWorkflowRunId: null,
    sortOrder: 0,
    createdAt: 1_700_000_002_000,
    updatedAt: 1_700_000_003_000,
    completedAt: null,
  },
  {
    id: "bl-done",
    projectId: "proj-1",
    projectName: "agent-teams",
    title: "重构 Orchestrator P1",
    description: "",
    status: "done",
    priority: "p1",
    userCommitment: "用户拍板：已完成",
    linkedTaskId: null,
    linkedTeamId: null,
    linkedWorkflowRunId: null,
    sortOrder: 0,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_004_000,
    completedAt: 1_700_000_004_000,
  },
];

const SAMPLE_CONTINUATIONS: PendingContinuation[] = [
  {
    id: "cont-1",
    sessionId: "sess-1",
    triggerIds: ["task-1"],
    goal: "完成后自动跑验证门禁并合入 main",
    backlogItemId: "bl-p0-active",
    createdAt: 1_700_000_010_000,
    updatedAt: 1_700_000_010_000,
  },
  {
    id: "cont-2",
    sessionId: "sess-1",
    triggerIds: ["team:team-1", "task-2"],
    goal: "两边完成后一起回归验证",
    backlogItemId: null,
    createdAt: 1_700_000_011_000,
    updatedAt: 1_700_000_011_000,
  },
];

afterEach(() => {
  appStoreActions.resetStore();
});

describe("Project Backlog & Dynamic Continuation UI + Store", () => {
  it("registers backlog as a live-singleton widget type", () => {
    expect(isRegisteredWidgetType("backlog")).toBe(true);
    expect(getWidgetLifecycle("backlog")).toBe("live-singleton");

    const owners = computeLatestSingletonOwners([
      { id: "m1", role: "assistant", uiCards: [{ type: "backlog" }] },
      { id: "m2", role: "assistant", uiCards: [{ type: "backlog" }] },
    ]);
    expect(owners).toEqual({ backlog: "m2" });
  });

  it("orders backlog items by open status then priority (P0 -> P1 -> P2) and filters by project", () => {
    const open = selectOpenBacklogItems(SAMPLE_ITEMS, "proj-1");
    expect(open.map((i) => i.id)).toEqual(["bl-p0-active", "bl-p2-open"]);

    const withClosed = selectBacklogItems(SAMPLE_ITEMS, "proj-1", true);
    expect(withClosed.map((i) => i.id)).toEqual([
      "bl-p0-active",
      "bl-p2-open",
      "bl-done",
    ]);

    expect(selectContinuationsForTrigger(SAMPLE_CONTINUATIONS, "task-1")).toHaveLength(1);
    expect(
      selectContinuationsForTrigger(SAMPLE_CONTINUATIONS, "team:team-1")
    ).toHaveLength(1);
    expect(
      selectContinuationsForTrigger(SAMPLE_CONTINUATIONS, "missing")
    ).toHaveLength(0);
  });

  it("renders BacklogWidget with committed items, priorities, commitment basis, and actions", () => {
    appStoreActions.setBacklogItems(SAMPLE_ITEMS);

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(BacklogWidget, {
          card: { type: "backlog" },
          ctx: {
            onInspectTask: () => {},
            onOpenTeamBoard: () => {},
            onPromptMaster: () => {},
          } as never,
        }),
      })
    );

    expect(html).toContain("项目待办账本");
    expect(html).toContain("实现项目待办与动态续推");
    expect(html).toContain("清理旧文档链接");
    expect(html).not.toContain("重构 Orchestrator P1"); // closed hidden by default
    expect(html).toContain("拍板依据：用户拍板：本轮核心目标");
    expect(html).toContain("交总控推进");
    expect(html).toContain("标记完成");
  });

  it("does not render a manual continuation attach banner above TaskFollowupComposer", () => {
    appStoreActions.setPendingContinuations(SAMPLE_CONTINUATIONS);

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskFollowupComposer, {
          isRunning: true,
          isSteerMode: false,
          steerKeyHeld: false,
          queuedFollowups: [],
          steeringFollowupId: null,
          followupInput: "",
          sendingFollowup: false,
          imageAttachments: {
            attachments: [],
            attachmentIds: [],
            uploading: false,
            error: null,
            canAddMore: true,
            draggingOver: false,
            pickImages: async () => {},
            addFiles: async () => {},
            addPaths: async () => {},
            handlePaste: () => {},
            removeAttachment: () => {},
            clearAttachments: () => {},
            clearError: () => {},
            dropHandlers: {
              onDragEnter: () => {},
              onDragOver: () => {},
              onDragLeave: () => {},
              onDrop: () => {},
            },
          },
          onFollowupInputChange: () => {},
          onSendFollowup: async () => {},
          onSteerQueuedNow: async () => {},
          onCancelQueuedFollowup: async () => {},
        }),
      })
    );

    expect(html).not.toContain("continuation-banner");
    expect(html).not.toContain("补挂后续目标");
    expect(html).not.toContain("运行中可随时补挂后续衔接目标");
    expect(html).toContain("<textarea");
  });

  it("hydrates and live-syncs backlogItems and pendingContinuations via backendBridge", async () => {
    const store = createAppStore();
    const handlers: {
      emitBacklog?: (items: BacklogItem[]) => void;
      emitContinuations?: (items: PendingContinuation[]) => void;
    } = {};
    const noopUnsub = async () => () => {};

    const mockApi: BackendBridgeApi = {
      listProjects: async () => [],
      listTasks: async () => [],
      listMasterMessages: async () => [],
      getMasterRuntimeState: async () => ({
        busy: false,
        statusText: "",
        stream: { active: false, role: "assistant", text: "" },
        trace: { active: false, steps: [] },
      }),
      getSettings: async () => store.getState().settings,
      listAvailableModels: async () => [],
      detectProviders: async () => [],
      listSkills: async () => [],
      checkHealth: async () => ({
        agyFound: true,
        agyPath: "agy",
        mcpReady: true,
        masterConnected: true,
        logFile: "",
        warnings: [],
      }),
      listPendingApprovals: async () => [],
      listTeams: async () => [],
      listBacklogItems: async () => [SAMPLE_ITEMS[0]],
      listPendingContinuations: async () => [SAMPLE_CONTINUATIONS[0]],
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
      onBacklogUpdated: async (cb) => {
        handlers.emitBacklog = cb;
        return () => {
          handlers.emitBacklog = undefined;
        };
      },
      onContinuationsUpdated: async (cb) => {
        handlers.emitContinuations = cb;
        return () => {
          handlers.emitContinuations = undefined;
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

    await bridge.start();
    await Promise.resolve();
    expect(store.getState().backlogItems).toHaveLength(1);
    expect(store.getState().pendingContinuations).toHaveLength(1);

    handlers.emitBacklog?.(SAMPLE_ITEMS);
    handlers.emitContinuations?.(SAMPLE_CONTINUATIONS);
    expect(store.getState().backlogItems).toHaveLength(3);
    expect(store.getState().pendingContinuations).toHaveLength(2);

    bridge.dispose();
  });
});
