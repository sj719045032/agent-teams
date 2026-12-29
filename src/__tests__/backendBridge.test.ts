import { describe, expect, it, vi } from "vitest";
import {
  createBackendBridge,
  type BackendBridgeApi,
  type BackendBridgeOptions,
} from "../hooks/useBackendBridge";
import {
  createAppStore,
  DEFAULT_SETTINGS,
  selectLatestVerification,
} from "../store/appStore";
import type {
  AppSettings,
  ApprovalResolvedEvent,
  HealthStatus,
  MasterBusyEvent,
  MasterContextUsage,
  MasterMessage,
  MasterRuntimeState,
  MasterStreamEvent,
  MasterTraceEvent,
  PendingApproval,
  Project,
  SkillDef,
  Task,
  TaskEvent,
  TaskStreamEvent,
  TaskVerificationUpdatedEvent,
  TeamDetail,
  UiActionEvent,
  VerificationReceipt,
  WorkflowRun,
  WorkflowRunUpdatedEvent,
} from "../types";

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason?: unknown) => void;
}

function createDeferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeProject(id: string, name = `proj-${id}`): Project {
  return {
    id,
    name,
    path: `/workspace/${name}`,
    description: "",
    defaultMode: "turbo",
    initScript: null,
    defaultInstructions: "",
    createdAt: 1_700_000_000_000,
  };
}

function makeTask(id: string, overrides: Partial<Task> = {}): Task {
  return {
    id,
    projectId: "proj-1",
    projectName: "proj-1",
    title: overrides.title ?? `Task ${id}`,
    prompt: "Do work",
    status: overrides.status ?? "running",
    mode: "turbo",
    model: "gemini-4-hydrogen-low",
    isolationType: "worktree",
    workdir: `/workspace/wt-${id}`,
    branchName: `agent/${id}`,
    baseBranch: "main",
    agyConversationId: null,
    latestStepText: overrides.latestStepText ?? "init",
    finalSummary: null,
    errorMessage: null,
    waitingReason: null,
    totalTokens: 0,
    diffFilesCount: 0,
    diffAdditions: 0,
    diffDeletions: 0,
    teamId: null,
    memberName: "",
    lastActivityAt: 1_700_000_001_000,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_001_000,
    ...overrides,
  };
}

function makeMessage(id: string, content: string): MasterMessage {
  return {
    id,
    role: "assistant",
    content,
    relatedTaskIds: [],
    createdAt: 1_700_000_000_000,
  };
}

function makeTeam(
  id: string,
  status: TeamDetail["team"]["status"] = "active"
): TeamDetail {
  return {
    team: {
      id,
      title: `Team ${id}`,
      goal: "Ship feature",
      status,
      maxHandoffRounds: 4,
      handoffRoundsUsed: 0,
      createdAt: 1_700_000_000_000,
      updatedAt: 1_700_000_001_000,
    },
    members: [],
    messages: [],
  };
}

function makeApproval(
  approvalId: string,
  createdAt = 1_700_000_000_000
): PendingApproval {
  return {
    approvalId,
    taskId: "task-1",
    projectName: "proj-1",
    taskTitle: "Task 1",
    provider: "agy",
    toolName: "run_command",
    kind: "command",
    title: `Approve ${approvalId}`,
    detail: "pnpm test",
    createdAt,
  };
}

function makeHealth(overrides: Partial<HealthStatus> = {}): HealthStatus {
  return {
    agyFound: true,
    agyPath: "/usr/local/bin/agy",
    mcpReady: true,
    masterConnected: true,
    logFile: "/tmp/app.log",
    warnings: [],
    ...overrides,
  };
}

function createMockBridgeHarness(options?: {
  deferListeners?: boolean;
}) {
  const callLog: string[] = [];
  const handlers: {
    tasksUpdated?: (tasks: Task[]) => void;
    taskUpdated?: (task: Task) => void;
    projectsUpdated?: (projects: Project[]) => void;
    masterMessagesUpdated?: (msgs: MasterMessage[]) => void;
    masterBusy?: (evt: MasterBusyEvent) => void;
    masterStream?: (evt: MasterStreamEvent) => void;
    masterTrace?: (evt: MasterTraceEvent) => void;
    masterContextUsage?: (usage: MasterContextUsage) => void;
    healthUpdated?: (h: HealthStatus) => void;
    settingsUpdated?: (s: AppSettings) => void;
    taskStream?: (evt: TaskStreamEvent) => void;
    taskQueuedFollowups?: (evt: { taskId: string; items: import("../types").QueuedTaskFollowup[] }) => void;
    approvalRequested?: (a: PendingApproval) => void;
    approvalResolved?: (evt: ApprovalResolvedEvent) => void;
    teamsUpdated?: (teams: TeamDetail[]) => void;
    skillsChanged?: (skills: SkillDef[]) => void;
    taskVerificationUpdated?: (evt: TaskVerificationUpdatedEvent) => void;
    workflowRunUpdated?: (evt: WorkflowRunUpdatedEvent) => void;
    taskEvent?: (ev: TaskEvent) => void;
    uiAction?: (evt: UiActionEvent) => void;
  } = {};

  const unsubs: Array<ReturnType<typeof vi.fn<() => void>>> = [];
  const listenerDeferreds: Array<Deferred<() => void>> = [];

  const registerListener = <T,>(
    name: string,
    assign: (cb: T) => void
  ): ((cb: T) => Promise<() => void>) => {
    return (cb: T) => {
      callLog.push(`listen:${name}`);
      assign(cb);
      const unsub = vi.fn<() => void>();
      unsubs.push(unsub);
      if (options?.deferListeners) {
        const d = createDeferred<() => void>();
        listenerDeferreds.push(d);
        return d.promise;
      }
      return Promise.resolve(unsub);
    };
  };

  const mockApi: BackendBridgeApi = {
    listProjects: vi.fn(async () => {
      callLog.push("fetch:listProjects");
      return [];
    }),
    listTasks: vi.fn(async () => {
      callLog.push("fetch:listTasks");
      return [];
    }),
    listMasterMessages: vi.fn(async () => {
      callLog.push("fetch:listMasterMessages");
      return [];
    }),
    getMasterRuntimeState: vi.fn(async (): Promise<MasterRuntimeState> => {
      callLog.push("fetch:getMasterRuntimeState");
      return {
        busy: false,
        statusText: "",
        stream: { active: false, role: "assistant", text: "" },
        trace: { active: false, steps: [] },
      };
    }),
    getSettings: vi.fn(async () => {
      callLog.push("fetch:getSettings");
      return { ...DEFAULT_SETTINGS };
    }),
    listAvailableModels: vi.fn(async () => {
      callLog.push("fetch:listAvailableModels");
      return [];
    }),
    detectProviders: vi.fn(async () => {
      callLog.push("fetch:detectProviders");
      return [];
    }),
    listSkills: vi.fn(async () => {
      callLog.push("fetch:listSkills");
      return [];
    }),
    checkHealth: vi.fn(async () => {
      callLog.push("fetch:checkHealth");
      return makeHealth();
    }),
    listPendingApprovals: vi.fn(async () => {
      callLog.push("fetch:listPendingApprovals");
      return [];
    }),
    listTeams: vi.fn(async () => {
      callLog.push("fetch:listTeams");
      return [];
    }),
    listWorkflowRuns: vi.fn(async () => {
      callLog.push("fetch:listWorkflowRuns");
      return [];
    }),

    onTasksUpdated: registerListener("tasks-updated", (cb) => {
      handlers.tasksUpdated = cb;
    }),
    onTaskUpdated: registerListener("task-updated", (cb) => {
      handlers.taskUpdated = cb;
    }),
    onProjectsUpdated: registerListener("projects-updated", (cb) => {
      handlers.projectsUpdated = cb;
    }),
    onMasterMessagesUpdated: registerListener("master-messages-updated", (cb) => {
      handlers.masterMessagesUpdated = cb;
    }),
    onMasterBusy: registerListener("master-busy", (cb) => {
      handlers.masterBusy = cb;
    }),
    onMasterStream: registerListener("master-stream", (cb) => {
      handlers.masterStream = cb;
    }),
    onMasterTrace: registerListener("master-trace", (cb) => {
      handlers.masterTrace = cb;
    }),
    onMasterContextUsage: registerListener("master-context-usage", (cb) => {
      handlers.masterContextUsage = cb;
    }),
    onHealthUpdated: registerListener("health-updated", (cb) => {
      handlers.healthUpdated = cb;
    }),
    onSettingsUpdated: registerListener("settings-updated", (cb) => {
      handlers.settingsUpdated = cb;
    }),
    onTaskStream: registerListener("task-stream", (cb) => {
      handlers.taskStream = cb;
    }),
    onTaskQueuedFollowups: registerListener("task-queued-followups", (cb) => {
      handlers.taskQueuedFollowups = cb;
    }),
    onApprovalRequested: registerListener("approval-requested", (cb) => {
      handlers.approvalRequested = cb;
    }),
    onApprovalResolved: registerListener("approval-resolved", (cb) => {
      handlers.approvalResolved = cb;
    }),
    onTeamsUpdated: registerListener("teams-updated", (cb) => {
      handlers.teamsUpdated = cb;
    }),
    onSkillsChanged: registerListener("skills-changed", (cb) => {
      handlers.skillsChanged = cb;
    }),
    onTaskVerificationUpdated: registerListener(
      "task-verification-updated",
      (cb) => {
        handlers.taskVerificationUpdated = cb;
      }
    ),
    onWorkflowRunUpdated: registerListener("workflow-run-updated", (cb) => {
      handlers.workflowRunUpdated = cb;
    }),
    onTaskEvent: registerListener("task-event", (cb) => {
      handlers.taskEvent = cb;
    }),
    onUiAction: registerListener("ui-action", (cb) => {
      handlers.uiAction = cb;
    }),
  };

  const callbacks: BackendBridgeOptions = {
    onSyncBackendLocale: vi.fn(),
    onTaskEvent: vi.fn(),
    onUiAction: vi.fn(),
    onInitError: vi.fn(),
  };

  const store = createAppStore();

  return {
    api: mockApi,
    callbacks,
    store,
    handlers,
    callLog,
    unsubs,
    listenerDeferreds,
  };
}

const flushMicrotasks = async () => {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
};

describe("backendBridge", () => {
  it("registers ALL event listeners BEFORE invoking any reloadAll hydration fetch", async () => {
    const harness = createMockBridgeHarness({ deferListeners: true });
    const bridge = createBackendBridge(harness.callbacks, {
      api: harness.api,
      store: harness.store,
    });

    const startPromise = bridge.start();
    await flushMicrotasks();

    // All 20 listeners must have been requested, while ZERO hydration calls started yet
    expect(harness.listenerDeferreds).toHaveLength(20);
    expect(harness.api.listProjects).not.toHaveBeenCalled();
    expect(harness.api.listTasks).not.toHaveBeenCalled();
    expect(harness.api.listMasterMessages).not.toHaveBeenCalled();
    expect(harness.api.getSettings).not.toHaveBeenCalled();
    expect(harness.api.listTeams).not.toHaveBeenCalled();
    expect(harness.api.listPendingApprovals).not.toHaveBeenCalled();
    expect(harness.api.listWorkflowRuns).not.toHaveBeenCalled();

    // Resolve first 19 listeners — still must NOT call reloadAll yet
    for (let i = 0; i < 19; i++) {
      harness.listenerDeferreds[i].resolve(harness.unsubs[i]);
    }
    await flushMicrotasks();
    expect(harness.api.listProjects).not.toHaveBeenCalled();
    expect(harness.api.listTasks).not.toHaveBeenCalled();

    // Resolve the 20th and final listener — now reloadAll runs
    harness.listenerDeferreds[19].resolve(harness.unsubs[19]);
    await startPromise;

    const firstFetchIdx = harness.callLog.findIndex((x) =>
      x.startsWith("fetch:")
    );
    const lastListenIdx = harness.callLog.reduce(
      (acc, x, idx) => (x.startsWith("listen:") ? idx : acc),
      -1
    );
    expect(lastListenIdx).toBeGreaterThanOrEqual(15);
    expect(firstFetchIdx).toBeGreaterThan(lastListenIdx);

    bridge.dispose();
  });

  it("does NOT allow in-flight reloadAll snapshots to overwrite newer real-time push events", async () => {
    const harness = createMockBridgeHarness();

    const projectsDef = createDeferred<Project[]>();
    const tasksDef = createDeferred<Task[]>();
    const messagesDef = createDeferred<MasterMessage[]>();
    const settingsDef = createDeferred<AppSettings>();
    const teamsDef = createDeferred<TeamDetail[]>();
    const approvalsDef = createDeferred<PendingApproval[]>();
    const healthDef = createDeferred<HealthStatus>();

    harness.api.listProjects = vi.fn(() => projectsDef.promise);
    harness.api.listTasks = vi.fn(() => tasksDef.promise);
    harness.api.listMasterMessages = vi.fn(() => messagesDef.promise);
    harness.api.getSettings = vi.fn(() => settingsDef.promise);
    harness.api.listTeams = vi.fn(() => teamsDef.promise);
    harness.api.listPendingApprovals = vi.fn(() => approvalsDef.promise);
    harness.api.checkHealth = vi.fn(() => healthDef.promise);

    const bridge = createBackendBridge(harness.callbacks, {
      api: harness.api,
      store: harness.store,
    });

    const startPromise = bridge.start();
    await flushMicrotasks();

    // Push newer real-time events while initial reloadAll() is still in-flight!
    const liveProjects = [makeProject("p-live", "live-repo")];
    const liveTasks = [makeTask("t-live", { status: "done", title: "Live Done" })];
    const liveMessages = [makeMessage("m-live", "Fresh reply")];
    const liveSettings: AppSettings = {
      ...DEFAULT_SETTINGS,
      masterConversationId: "conv-fresh",
      language: "en-US",
    };
    const liveTeams = [makeTeam("team-live", "completed")];
    const liveHealth = makeHealth({ masterConnected: true, warnings: [] });

    harness.store.setMasterStream({
      active: true,
      role: "assistant",
      text: "streaming...",
    });
    harness.store.setMasterTrace({
      active: true,
      steps: [{ id: "s1", title: "Step", status: "running" }],
    });

    harness.handlers.projectsUpdated!(liveProjects);
    harness.handlers.tasksUpdated!(liveTasks);
    harness.handlers.masterMessagesUpdated!(liveMessages);
    harness.handlers.settingsUpdated!(liveSettings);
    harness.handlers.teamsUpdated!(liveTeams);
    harness.handlers.healthUpdated!(liveHealth);
    harness.handlers.approvalRequested!(makeApproval("apr-live", 200));
    harness.handlers.approvalResolved!({
      approvalId: "apr-stale-resolved",
      taskId: "task-1",
      allowed: true,
      allowTask: false,
    });

    // MasterMessagesUpdated should clear active stream/trace
    expect(harness.store.getState().masterStream.active).toBe(false);
    expect(harness.store.getState().masterTrace.active).toBe(false);

    // Now resolve the slow initial hydration snapshots with STALE data
    projectsDef.resolve([makeProject("p-stale", "stale-repo")]);
    tasksDef.resolve([makeTask("t-stale", { status: "running", title: "Stale" })]);
    messagesDef.resolve([makeMessage("m-stale", "Old reply")]);
    settingsDef.resolve({
      ...DEFAULT_SETTINGS,
      masterConversationId: "conv-stale",
      language: "zh-CN",
    });
    teamsDef.resolve([makeTeam("team-stale", "active")]);
    approvalsDef.resolve([
      makeApproval("apr-stale-resolved", 100),
      makeApproval("apr-existing-open", 150),
    ]);
    healthDef.resolve(makeHealth({ masterConnected: false, warnings: ["stale"] }));

    await startPromise;
    await flushMicrotasks();

    const state = harness.store.getState();
    expect(state.projects).toEqual(liveProjects);
    expect(state.tasks).toEqual(liveTasks);
    expect(state.masterMessages).toEqual(liveMessages);
    expect(state.settings).toEqual(liveSettings);
    expect(state.teams).toEqual(liveTeams);
    expect(state.health).toEqual(liveHealth);

    // Stale settings snapshot must NOT revert synced locale back to zh-CN
    expect(harness.callbacks.onSyncBackendLocale).toHaveBeenCalledTimes(1);
    expect(harness.callbacks.onSyncBackendLocale).toHaveBeenCalledWith("en-US");

    // Approvals: resolved approval is NOT resurrected; live approval is preserved; open snapshot approval is retained
    expect(state.pendingApprovals.map((a) => a.approvalId)).toEqual([
      "apr-existing-open",
      "apr-live",
    ]);

    bridge.dispose();
  });

  it("merges incremental onTaskUpdated pushes over slow listTasks snapshots without losing sibling tasks or newer status", async () => {
    const harness = createMockBridgeHarness();
    const tasksDef = createDeferred<Task[]>();
    harness.api.listTasks = vi.fn(() => tasksDef.promise);

    const bridge = createBackendBridge(harness.callbacks, {
      api: harness.api,
      store: harness.store,
    });

    const startPromise = bridge.start();
    await flushMicrotasks();

    // Incremental update arrives for t2 (transitioned to done) and brand-new t3 while listTasks is in-flight
    harness.handlers.taskUpdated!(
      makeTask("t2", { status: "done", latestStepText: "finished live" })
    );
    harness.handlers.taskUpdated!(
      makeTask("t3", { status: "running", title: "Created mid-hydration" })
    );

    // Slow snapshot returns [t1, stale-t2]
    tasksDef.resolve([
      makeTask("t1", { status: "queued" }),
      makeTask("t2", { status: "running", latestStepText: "stale step" }),
    ]);

    await startPromise;

    const tasks = harness.store.getState().tasks;
    expect(tasks.map((t) => t.id)).toEqual(["t3", "t1", "t2"]);
    expect(tasks.find((t) => t.id === "t2")?.status).toBe("done");
    expect(tasks.find((t) => t.id === "t2")?.latestStepText).toBe("finished live");
    expect(tasks.find((t) => t.id === "t1")?.status).toBe("queued");

    bridge.dispose();
  });

  it("ignores stale responses from an earlier overlapping reloadAll epoch", async () => {
    const harness = createMockBridgeHarness();
    const firstProjects = createDeferred<Project[]>();
    const secondProjects = createDeferred<Project[]>();

    let callCount = 0;
    harness.api.listProjects = vi.fn(() => {
      callCount += 1;
      return callCount === 1 ? firstProjects.promise : secondProjects.promise;
    });

    const bridge = createBackendBridge(harness.callbacks, {
      api: harness.api,
      store: harness.store,
    });

    const firstStart = bridge.start();
    await flushMicrotasks();

    // Trigger a newer reloadAll before the first finishes
    const secondReload = bridge.reloadAll();
    await flushMicrotasks();

    secondProjects.resolve([makeProject("p-epoch-2")]);
    await secondReload;
    expect(harness.store.getState().projects.map((p) => p.id)).toEqual([
      "p-epoch-2",
    ]);

    // First reload finally resolves late — must NOT overwrite epoch 2
    firstProjects.resolve([makeProject("p-epoch-1-stale")]);
    await firstStart;
    expect(harness.store.getState().projects.map((p) => p.id)).toEqual([
      "p-epoch-2",
    ]);

    bridge.dispose();
  });

  it("cleans up cleanly if disposed mid-setup before all listeners resolve", async () => {
    const harness = createMockBridgeHarness({ deferListeners: true });
    const bridge = createBackendBridge(harness.callbacks, {
      api: harness.api,
      store: harness.store,
    });

    const startPromise = bridge.start();
    await flushMicrotasks();

    // First 5 listeners resolve before unmount
    for (let i = 0; i < 5; i++) {
      harness.listenerDeferreds[i].resolve(harness.unsubs[i]);
    }
    await flushMicrotasks();

    // Unmount mid-setup
    bridge.dispose();

    // First 5 must already be unsubscribed immediately
    for (let i = 0; i < 5; i++) {
      expect(harness.unsubs[i]).toHaveBeenCalledTimes(1);
    }

    // Remaining listeners resolve AFTER unmount -> each must unsubscribe immediately
    for (let i = 5; i < harness.listenerDeferreds.length; i++) {
      harness.listenerDeferreds[i].resolve(harness.unsubs[i]);
    }
    await startPromise;
    await flushMicrotasks();

    for (let i = 0; i < harness.unsubs.length; i++) {
      expect(harness.unsubs[i]).toHaveBeenCalledTimes(1);
    }

    // reloadAll must NEVER have been called after mid-setup cancel
    expect(harness.api.listProjects).not.toHaveBeenCalled();
    expect(harness.api.listTasks).not.toHaveBeenCalled();

    // Any stray event fired after dispose must be ignored
    harness.handlers.projectsUpdated!([makeProject("p-after-dispose")]);
    expect(harness.store.getState().projects).toEqual([]);
  });

  it("hydrates skills on start and reloads localized skills when settings language changes", async () => {
    const harness = createMockBridgeHarness();
    const zhSkill = {
      id: "audit",
      cmd: "/audit",
      category: "orchestrate" as const,
      categoryLabel: "派活与协作",
      label: "并行只读深度审计",
      desc: "只读排查",
      placeholder: "",
      icon: "shield-check",
      executionMode: "playbook" as const,
      source: "builtin" as const,
      target: "master" as const,
      projectName: null,
      requiresTarget: true,
      autoSend: false,
      directAction: null,
      promptSeed: null,
      aliases: ["audit"],
    };
    const enSkill = {
      ...zhSkill,
      categoryLabel: "Orchestrate & Collaborate",
      label: "Parallel Read-Only Audit",
    };

    vi.mocked(harness.api.listSkills)
      .mockResolvedValueOnce([zhSkill])
      .mockResolvedValueOnce([enSkill]);

    const bridge = createBackendBridge(harness.callbacks, {
      api: harness.api,
      store: harness.store,
    });

    await bridge.start();
    await flushMicrotasks();
    expect(harness.store.getState().skills[0]?.label).toBe("并行只读深度审计");

    harness.handlers.settingsUpdated?.({
      ...DEFAULT_SETTINGS,
      language: "en-US",
    });
    await flushMicrotasks();

    expect(harness.api.listSkills).toHaveBeenCalledTimes(2);
    expect(harness.store.getState().skills[0]?.label).toBe(
      "Parallel Read-Only Audit"
    );

    bridge.dispose();
  });

  it("listens to skills-changed and prevents stale listSkills responses from overwriting newer skills", async () => {
    const harness = createMockBridgeHarness();
    const slowSkills = createDeferred<SkillDef[]>();
    harness.api.listSkills = vi.fn(() => slowSkills.promise);

    const makeSkill = (id: string, label: string): SkillDef => ({
      id,
      cmd: `/${id}`,
      category: "orchestrate",
      categoryLabel: "Orchestrate",
      label,
      desc: "desc",
      placeholder: "",
      icon: "sparkles",
      executionMode: "playbook",
      source: "user",
      target: "master",
      projectName: null,
      requiresTarget: false,
      autoSend: false,
      directAction: null,
      promptSeed: null,
      aliases: [],
    });

    const bridge = createBackendBridge(harness.callbacks, {
      api: harness.api,
      store: harness.store,
    });

    const startPromise = bridge.start();
    await flushMicrotasks();

    // Live skills-changed arrives while initial listSkills() is still in-flight
    const freshSkills = [makeSkill("fresh", "Fresh Live Skill")];
    harness.handlers.skillsChanged!(freshSkills);
    expect(harness.store.getState().skills).toEqual(freshSkills);

    // Slow initial listSkills resolves later -> must be ignored
    slowSkills.resolve([makeSkill("stale", "Stale Skill")]);
    await startPromise;
    await flushMicrotasks();

    expect(harness.store.getState().skills).toEqual(freshSkills);
    bridge.dispose();
  });

  it("backfills live Master runtime state (busy, stream, trace) on reconnect and protects newer push events", async () => {
    const harness = createMockBridgeHarness();
    const runtimeDef = createDeferred<MasterRuntimeState>();
    harness.api.getMasterRuntimeState = vi.fn(() => runtimeDef.promise);

    const bridge = createBackendBridge(harness.callbacks, {
      api: harness.api,
      store: harness.store,
    });

    const startPromise = bridge.start();
    await flushMicrotasks();

    // Backend is mid-turn when frontend reloads/reconnects
    runtimeDef.resolve({
      busy: true,
      statusText: "总控大管家正在调度...",
      stream: { active: true, role: "assistant", text: "正在整理进度..." },
      trace: {
        active: true,
        steps: [{ id: "step-1", title: "读取任务状态", status: "running" }],
      },
    });

    await startPromise;
    await flushMicrotasks();

    const state = harness.store.getState();
    expect(state.masterBusy).toBe(true);
    expect(state.masterStatusText).toBe("总控大管家正在调度...");
    expect(state.masterStream).toEqual({
      active: true,
      role: "assistant",
      text: "正在整理进度...",
    });
    expect(state.masterTrace.active).toBe(true);
    expect(state.masterTrace.steps).toHaveLength(1);

    // Appending a user message does NOT wipe an active stream, while assistant reply DOES
    harness.handlers.masterMessagesUpdated!([
      {
        id: "u1",
        role: "user",
        content: "hello",
        relatedTaskIds: [],
        createdAt: 1,
      },
    ]);
    expect(harness.store.getState().masterStream.active).toBe(true);

    harness.handlers.masterMessagesUpdated!([
      {
        id: "u1",
        role: "user",
        content: "hello",
        relatedTaskIds: [],
        createdAt: 1,
      },
      makeMessage("a1", "done"),
    ]);
    expect(harness.store.getState().masterStream.active).toBe(false);
    expect(harness.store.getState().masterTrace.active).toBe(false);

    // A stale reloadAll() runtime snapshot must NOT overwrite a newer live master-busy push
    const staleRuntimeDef = createDeferred<MasterRuntimeState>();
    harness.api.getMasterRuntimeState = vi.fn(() => staleRuntimeDef.promise);
    const reloadPromise = bridge.reloadAll();
    await flushMicrotasks();

    harness.handlers.masterBusy!({ busy: false, statusText: "" });
    staleRuntimeDef.resolve({
      busy: true,
      statusText: "stale busy",
      stream: { active: false, role: "assistant", text: "" },
      trace: { active: false, steps: [] },
    });
    await reloadPromise;
    await flushMicrotasks();

    expect(harness.store.getState().masterBusy).toBe(false);
    expect(harness.store.getState().masterStatusText).toBe("");

    bridge.dispose();
  });

  it("handles task-verification-updated, workflow-run-updated, and graceful listWorkflowRuns hydration", async () => {
    const harness = createMockBridgeHarness();
    const wfDef = createDeferred<WorkflowRun[]>();
    harness.api.listWorkflowRuns = vi.fn(() => wfDef.promise);

    const makeRun = (
      id: string,
      status: WorkflowRun["status"],
      updatedAt: number
    ): WorkflowRun => ({
      id,
      projectId: "proj-1",
      sessionId: null,
      goal: `Goal ${id}`,
      autonomyLevel: "milestone",
      status,
      currentStepIndex: 0,
      maxHops: 5,
      hopsUsed: 1,
      checkpointPolicy: "milestone",
      runbookId: null,
      createdAt: 1_700_000_000_000,
      updatedAt,
      steps: [],
    });

    const bridge = createBackendBridge(harness.callbacks, {
      api: harness.api,
      store: harness.store,
    });

    const startPromise = bridge.start();
    await flushMicrotasks();

    // Live workflow-run-updated arrives while initial listWorkflowRuns is in-flight
    const liveRun = makeRun("wf-1", "awaiting_gate", 2000);
    harness.handlers.workflowRunUpdated!({ workflowRun: liveRun });

    // Live task-verification-updated arrives
    const receipt: VerificationReceipt = {
      id: "rcpt-1",
      taskId: "task-1",
      workdir: "/workspace/wt-1",
      headCommitSha: "abc1234",
      worktreeTreeHash: "def5678",
      command: "pnpm test",
      passed: true,
      exitCode: 0,
      durationMs: 2100,
      outputTail: "",
      createdAt: 1_700_000_001_000,
    };
    harness.handlers.taskVerificationUpdated!({
      taskId: "task-1",
      receipt,
    });

    // Stale snapshot resolves later with older wf-1 and sibling wf-2
    wfDef.resolve([
      makeRun("wf-1", "running", 1000),
      makeRun("wf-2", "completed", 1500),
    ]);
    await startPromise;
    await flushMicrotasks();

    const state = harness.store.getState();
    expect(state.workflowRuns.map((r) => `${r.id}:${r.status}`)).toEqual([
      "wf-1:awaiting_gate",
      "wf-2:completed",
    ]);
    expect(selectLatestVerification(state.verificationsByTask, "task-1")).toEqual(
      receipt
    );

    // Gracefully ignores listWorkflowRuns rejection without firing onInitError
    harness.api.listWorkflowRuns = vi.fn(() =>
      Promise.reject(new Error("command not registered"))
    );
    await bridge.reloadAll();
    await flushMicrotasks();
    expect(harness.callbacks.onInitError).not.toHaveBeenCalled();

    bridge.dispose();
  });
});
