import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  BUILTIN_WORKSPACE_PROJECT_ID,
  DEFAULT_SETTINGS,
  MAX_TOASTS,
  appStore,
  createAppStore,
  createSelectorSnapshot,
  formatTaskProjectLabel,
  isTeamRunning,
  isWorkspaceTask,
  resolveMessageEntities,
  selectActiveTeams,
  selectActiveWorkflowRuns,
  selectDisbandedTeams,
  selectFilteredTeams,
  selectLatestVerification,
  selectProjectActiveWorkMap,
  selectStandaloneTaskCounts,
  selectStandaloneTasks,
  selectTaskVerifications,
  selectWorkflowRunById,
  selectWorkflowRuns,
  shallowEqual,
  useAppStore,
} from "../store/appStore";
import type {
  MasterMessage,
  PendingApproval,
  Project,
  Task,
  TeamDetail,
  VerificationReceipt,
  WorkflowRun,
} from "../types";

function makeProject(overrides: Partial<Project> = {}): Project {
  return {
    id: overrides.id ?? "proj-1",
    name: overrides.name ?? "agent-teams",
    path: overrides.path ?? "/workspace/agent-teams",
    description: overrides.description ?? "Desktop orchestrator",
    defaultMode: overrides.defaultMode ?? "turbo",
    initScript: overrides.initScript ?? null,
    defaultInstructions: overrides.defaultInstructions ?? "",
    createdAt: overrides.createdAt ?? 1_700_000_000_000,
  };
}

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-1",
    projectId: overrides.projectId ?? "proj-1",
    projectName: overrides.projectName ?? "agent-teams",
    title: overrides.title ?? "Implement store",
    prompt: overrides.prompt ?? "Build centralized store",
    status: overrides.status ?? "running",
    mode: overrides.mode ?? "turbo",
    model: overrides.model ?? "gemini-4-hydrogen-low",
    isolationType: overrides.isolationType ?? "worktree",
    workdir: overrides.workdir ?? "/workspace/wt-1",
    branchName: overrides.branchName ?? "agent/task-1",
    baseBranch: overrides.baseBranch ?? "main",
    agyConversationId: overrides.agyConversationId ?? null,
    latestStepText: overrides.latestStepText ?? "Starting...",
    finalSummary: overrides.finalSummary ?? null,
    errorMessage: overrides.errorMessage ?? null,
    waitingReason: overrides.waitingReason ?? null,
    totalTokens: overrides.totalTokens ?? 0,
    diffFilesCount: overrides.diffFilesCount ?? 0,
    diffAdditions: overrides.diffAdditions ?? 0,
    diffDeletions: overrides.diffDeletions ?? 0,
    teamId: overrides.teamId ?? null,
    memberName: overrides.memberName ?? "",
    lastActivityAt: overrides.lastActivityAt ?? 1_700_000_001_000,
    createdAt: overrides.createdAt ?? 1_700_000_000_000,
    updatedAt: overrides.updatedAt ?? 1_700_000_001_000,
  };
}

describe("appStore", () => {
  beforeEach(() => {
    appStore.resetStore();
  });

  it("initializes with complete workbench default state", () => {
    const state = appStore.getState();

    expect(state.projects).toEqual([]);
    expect(state.tasks).toEqual([]);
    expect(state.masterMessages).toEqual([]);
    expect(state.settings).toEqual(DEFAULT_SETTINGS);
    expect(state.health).toBeNull();
    expect(state.availableModels).toEqual([]);
    expect(state.masterBusy).toBe(false);
    expect(state.masterStatusText).toBe("");
    expect(state.masterStream).toEqual({
      active: false,
      role: "assistant",
      text: "",
    });
    expect(state.masterTrace).toEqual({ active: false, steps: [] });
    expect(state.taskStreams).toEqual({});
    expect(state.toasts).toEqual([]);
    expect(state.previewFile).toBeNull();
  });

  it("updates core workbench slices cleanly", () => {
    const proj = makeProject();
    const msg: MasterMessage = {
      id: "msg-1",
      role: "assistant",
      content: "Ready",
      relatedTaskIds: ["task-1"],
      createdAt: 1_700_000_002_000,
    };

    appStore.setProjects([proj]);
    appStore.setMasterMessages([msg]);
    appStore.patchSettings({ masterModel: "claude-opus-4", stallTimeoutMinutes: 12 });
    appStore.setHealth({
      agyFound: true,
      agyPath: "/usr/local/bin/agy",
      mcpReady: true,
      masterConnected: true,
      logFile: "/tmp/app.log",
      warnings: [],
    });
    appStore.setAvailableModels([{ id: "m1", label: "Model 1" }]);
    appStore.setMasterBusy(true, "Planning tasks...");
    appStore.setMasterStream({ active: true, role: "assistant", text: "Hello" });
    appStore.setMasterTrace({
      active: true,
      steps: [{ id: "s1", title: "Dispatch worker", status: "running" }],
    });
    appStore.setTaskStream({ taskId: "task-1", active: true, text: "chunk-1" });
    appStore.setPreviewFile({ path: "/tmp/a.md", baseDir: "/tmp" });

    const state = appStore.getState();
    expect(state.projects).toEqual([proj]);
    expect(state.masterMessages).toEqual([msg]);
    expect(state.settings.masterModel).toBe("claude-opus-4");
    expect(state.settings.stallTimeoutMinutes).toBe(12);
    expect(state.health?.agyFound).toBe(true);
    expect(state.availableModels).toEqual([{ id: "m1", label: "Model 1" }]);
    expect(state.masterBusy).toBe(true);
    expect(state.masterStatusText).toBe("Planning tasks...");
    expect(state.masterStream.text).toBe("Hello");
    expect(state.masterTrace.steps).toHaveLength(1);
    expect(state.taskStreams["task-1"]).toBe("chunk-1");
    expect(state.previewFile).toEqual({ path: "/tmp/a.md", baseDir: "/tmp" });

    // Turning off task stream cleans up its key
    appStore.setTaskStream({ taskId: "task-1", active: false, text: "" });
    expect("task-1" in appStore.getState().taskStreams).toBe(false);

    // Clearing masterBusy clears statusText by default
    appStore.setMasterBusy(false);
    expect(appStore.getState().masterBusy).toBe(false);
    expect(appStore.getState().masterStatusText).toBe("");
  });

  describe("upsertTask incremental merge & task lifecycle", () => {
    it("prepends new tasks and merges updates to existing tasks in place", () => {
      const t1 = makeTask({ id: "t1", title: "Task 1", status: "queued" });
      const t2 = makeTask({ id: "t2", title: "Task 2", status: "running" });

      appStore.setTasks([t1, t2]);

      // New task is prepended
      const t3 = makeTask({ id: "t3", title: "Task 3", status: "queued" });
      appStore.upsertTask(t3);
      expect(appStore.getState().tasks.map((t) => t.id)).toEqual(["t3", "t1", "t2"]);

      // Existing task is updated in-place without reordering
      const t1Updated = makeTask({
        ...t1,
        status: "done",
        finalSummary: "All tests green",
        diffFilesCount: 3,
        diffAdditions: 120,
        diffDeletions: 14,
      });
      appStore.upsertTask(t1Updated);

      const tasks = appStore.getState().tasks;
      expect(tasks.map((t) => t.id)).toEqual(["t3", "t1", "t2"]);
      expect(tasks[1].status).toBe("done");
      expect(tasks[1].finalSummary).toBe("All tests green");
      expect(tasks[1].diffFilesCount).toBe(3);

      // Identical upsert does not notify listeners or mutate reference
      const listener = vi.fn();
      const unsub = appStore.subscribe(listener);
      const prevTasksRef = appStore.getState().tasks;
      appStore.upsertTask({ ...t1Updated });
      expect(listener).not.toHaveBeenCalled();
      expect(appStore.getState().tasks).toBe(prevTasksRef);
      unsub();
    });

    it("supports partial patchTask and cleans up taskStreams on removeTask", () => {
      const t1 = makeTask({ id: "t1", totalTokens: 100, latestStepText: "Step 1" });
      appStore.setTasks([t1]);
      appStore.setTaskStream({ taskId: "t1", active: true, text: "streaming..." });

      appStore.patchTask("t1", { totalTokens: 450, latestStepText: "Step 2" });
      expect(appStore.getState().tasks[0].totalTokens).toBe(450);
      expect(appStore.getState().tasks[0].latestStepText).toBe("Step 2");
      expect(appStore.getState().tasks[0].title).toBe(t1.title);

      appStore.removeTask("t1");
      expect(appStore.getState().tasks).toEqual([]);
      expect(appStore.getState().taskStreams).toEqual({});
    });
  });

  describe("toast queue", () => {
    it("pushes, dismisses, caps at MAX_TOASTS, and clears toasts", () => {
      const id1 = appStore.pushToast({ type: "info", text: "Loaded" });
      const id2 = appStore.pushToast({ type: "success", text: "Saved" });

      expect(appStore.getState().toasts).toHaveLength(2);
      expect(appStore.getState().toasts.map((t) => t.id)).toEqual([id1, id2]);

      appStore.dismissToast(id1);
      expect(appStore.getState().toasts.map((t) => t.id)).toEqual([id2]);

      // Exceed MAX_TOASTS: oldest items should be evicted
      for (let i = 0; i < MAX_TOASTS + 2; i++) {
        appStore.pushToast({ id: `t-${i}`, type: "info", text: `Toast ${i}` });
      }
      const queued = appStore.getState().toasts;
      expect(queued).toHaveLength(MAX_TOASTS);
      expect(queued[0].id).toBe("t-2");
      expect(queued[queued.length - 1].id).toBe(`t-${MAX_TOASTS + 1}`);

      appStore.clearToasts();
      expect(appStore.getState().toasts).toEqual([]);
    });
  });

  describe("selectors, shallow equality & React 19 integration", () => {
    it("shallowEqual compares primitives, arrays, and plain objects accurately", () => {
      expect(shallowEqual(1, 1)).toBe(true);
      expect(shallowEqual(NaN, NaN)).toBe(true);
      expect(shallowEqual({ a: 1, b: "x" }, { a: 1, b: "x" })).toBe(true);
      expect(shallowEqual({ a: 1, b: "x" }, { a: 1, b: "y" })).toBe(false);
      expect(shallowEqual([1, 2, 3], [1, 2, 3])).toBe(true);
      expect(shallowEqual([1, 2], [1, 2, 3])).toBe(false);
      expect(shallowEqual(null, {})).toBe(false);
    });

    it("triggers subscribeSelector only when selected slice actually changes", () => {
      const store = createAppStore();
      const onBusySlice = vi.fn();

      const unsub = store.subscribeSelector(
        (s) => ({ busy: s.masterBusy, text: s.masterStatusText }),
        onBusySlice
      );

      // Unrelated updates must not fire selector listener
      store.setPreviewFile({ path: "/tmp/x.md" });
      store.pushToast({ type: "info", text: "unrelated" });
      expect(onBusySlice).not.toHaveBeenCalled();

      // Relevant update fires listener once with (next, prev)
      store.setMasterBusy(true, "Thinking");
      expect(onBusySlice).toHaveBeenCalledTimes(1);
      expect(onBusySlice).toHaveBeenCalledWith(
        { busy: true, text: "Thinking" },
        { busy: false, text: "" }
      );

      // Same values again must not fire
      store.setMasterBusy(true, "Thinking");
      expect(onBusySlice).toHaveBeenCalledTimes(1);

      unsub();
    });

    it("createSelectorSnapshot preserves object reference across unrelated mutations", () => {
      const store = createAppStore();
      const getSnapshot = createSelectorSnapshot(
        store.getState,
        (s) => ({
          busy: s.masterBusy,
          previewPath: s.previewFile?.path ?? null,
        })
      );

      const first = getSnapshot();
      store.pushToast({ type: "success", text: "Toast only" });
      const afterUnrelated = getSnapshot();
      expect(afterUnrelated).toBe(first);

      store.setPreviewFile({ path: "/tmp/doc.md" });
      const afterRelated = getSnapshot();
      expect(afterRelated).not.toBe(first);
      expect(afterRelated).toEqual({ busy: false, previewPath: "/tmp/doc.md" });
    });

    it("useAppStore reads selected slices cleanly inside React 19 components including prop-dependent selectors", () => {
      appStore.setMasterBusy(true, "Syncing");
      appStore.setTasks([
        makeTask({ id: "t-1", title: "Alpha", status: "running" }),
        makeTask({ id: "t-2", title: "Beta", status: "done" }),
      ]);

      const Probe: React.FC<{ targetId: string }> = ({ targetId }) => {
        const summary = useAppStore((s) => ({
          busy: s.masterBusy,
          statusText: s.masterStatusText,
          taskTitle: s.tasks.find((t) => t.id === targetId)?.title ?? "none",
        }));
        return React.createElement(
          "div",
          null,
          `${summary.busy}:${summary.statusText}:${summary.taskTitle}`
        );
      };

      expect(
        renderToStaticMarkup(React.createElement(Probe, { targetId: "t-1" }))
      ).toBe("<div>true:Syncing:Alpha</div>");
      expect(
        renderToStaticMarkup(React.createElement(Probe, { targetId: "t-2" }))
      ).toBe("<div>true:Syncing:Beta</div>");
    });
  });

  describe("resetStore", () => {
    it("restores all fields to defaults and notifies subscribers", () => {
      appStore.setProjects([makeProject()]);
      appStore.setTasks([makeTask()]);
      appStore.setMasterBusy(true, "Working");
      appStore.pushToast({ type: "error", text: "Boom" });
      appStore.setPreviewFile({ path: "/tmp/readme.md", baseDir: "/tmp" });

      const listener = vi.fn();
      const unsub = appStore.subscribe(listener);

      appStore.resetStore();
      expect(listener).toHaveBeenCalledTimes(1);

      const state = appStore.getState();
      expect(state.projects).toEqual([]);
      expect(state.tasks).toEqual([]);
      expect(state.masterBusy).toBe(false);
      expect(state.masterStatusText).toBe("");
      expect(state.toasts).toEqual([]);
      expect(state.previewFile).toBeNull();
      expect(state.settings).toEqual(DEFAULT_SETTINGS);

      unsub();
    });
  });

  describe("teams, approvals, and canonical selectors", () => {
    it("separates standalone tasks from team members and computes accurate counts", () => {
      const tasks: Task[] = [
        makeTask({ id: "solo-run", status: "running", teamId: null }),
        makeTask({ id: "solo-wait", status: "waiting_input", teamId: undefined }),
        makeTask({ id: "solo-done", status: "done", teamId: null }),
        makeTask({
          id: "team-m1",
          status: "running",
          teamId: "team-1",
          memberName: "reader-agy",
        }),
        makeTask({
          id: "team-m2",
          status: "standby",
          teamId: "team-1",
          memberName: "reviewer-claude",
        }),
      ];

      expect(selectStandaloneTasks(tasks).map((t) => t.id)).toEqual([
        "solo-run",
        "solo-wait",
        "solo-done",
      ]);
      expect(selectStandaloneTaskCounts(tasks)).toEqual({
        runningCount: 1,
        attentionCount: 1,
      });
    });

    it("manages pending approval queue ordering and active team filtering", () => {
      const store = createAppStore();
      const mkApproval = (id: string, createdAt: number): PendingApproval => ({
        approvalId: id,
        taskId: "t1",
        projectName: "demo",
        taskTitle: "Check",
        provider: "agy",
        toolName: "Bash",
        kind: "command",
        title: "Run tests",
        detail: "pnpm test",
        interactionType: "approval",
        questions: [],
        createdAt,
      });

      store.upsertPendingApproval(mkApproval("a2", 200));
      store.upsertPendingApproval(mkApproval("a1", 100));
      expect(store.getState().pendingApprovals.map((a) => a.approvalId)).toEqual([
        "a1",
        "a2",
      ]);

      store.removePendingApproval("a1");
      expect(store.getState().pendingApprovals.map((a) => a.approvalId)).toEqual([
        "a2",
      ]);

      const mkTeam = (id: string, status: TeamDetail["team"]["status"]): TeamDetail => ({
        team: {
          id,
          title: id,
          goal: "",
          status,
          maxHandoffRounds: 8,
          handoffRoundsUsed: 0,
          createdAt: 1,
          updatedAt: 1,
        },
        members: [],
        messages: [],
      });

      store.setTeams([
        mkTeam("t-active", "active"),
        mkTeam("t-completed", "completed"),
        mkTeam("t-disbanded", "disbanded"),
      ]);
      expect(selectActiveTeams(store.getState().teams).map((t) => t.team.id)).toEqual([
        "t-active",
        "t-completed",
      ]);
      expect(selectDisbandedTeams(store.getState().teams).map((t) => t.team.id)).toEqual([
        "t-disbanded",
      ]);
    });

    it("filters and sorts teams consistently across active, running, done, all, and project filters", () => {
      const mkDetail = (
        id: string,
        status: TeamDetail["team"]["status"],
        updatedAt: number,
        members: Task[]
      ): TeamDetail => ({
        team: {
          id,
          title: id,
          goal: "",
          status,
          maxHandoffRounds: 8,
          handoffRoundsUsed: 1,
          createdAt: 1,
          updatedAt,
        },
        members,
        messages: [],
      });

      const teams: TeamDetail[] = [
        mkDetail("team-completed", "completed", 300, [
          makeTask({ id: "m1", projectId: "p1", projectName: "agent-teams", status: "done", teamId: "team-completed" }),
        ]),
        mkDetail("team-running", "active", 200, [
          makeTask({ id: "m2", projectId: "p1", projectName: "agent-teams", status: "running", teamId: "team-running" }),
          makeTask({ id: "m3", projectId: "p1", projectName: "agent-teams", status: "standby", teamId: "team-running" }),
        ]),
        mkDetail("team-paused", "paused", 100, [
          makeTask({ id: "m4", projectId: "p2", projectName: "web", status: "error", teamId: "team-paused" }),
        ]),
        mkDetail("team-disbanded", "disbanded", 400, [
          makeTask({ id: "m5", projectId: "p1", projectName: "agent-teams", status: "running", teamId: "team-disbanded" }),
        ]),
      ];

      expect(isTeamRunning(teams[1])).toBe(true);
      expect(isTeamRunning(teams[3])).toBe(false);

      expect(selectFilteredTeams(teams, "active").map((t) => t.team.id)).toEqual([
        "team-paused",
        "team-running",
        "team-completed",
      ]);
      expect(selectFilteredTeams(teams, "running").map((t) => t.team.id)).toEqual([
        "team-running",
      ]);
      expect(selectFilteredTeams(teams, "done").map((t) => t.team.id)).toEqual([
        "team-completed",
      ]);
      expect(selectFilteredTeams(teams, "all").map((t) => t.team.id)).toEqual([
        "team-paused",
        "team-running",
        "team-completed",
        "team-disbanded",
      ]);
      expect(
        selectFilteredTeams(teams, "active", "web").map((t) => t.team.id)
      ).toEqual(["team-paused"]);
    });

    it("resolves explicit team:<id> refs and collapses member tasks into deduplicated teams", () => {
      const solo = makeTask({ id: "solo-1", title: "Solo Audit", teamId: null });
      const m1 = makeTask({ id: "m1", title: "Cross Repo", teamId: "team-1", memberName: "chain-analyst" });
      const m2 = makeTask({ id: "m2", title: "Cross Repo", teamId: "team-1", memberName: "demo-analyst" });
      const orphanMember = makeTask({ id: "m-orphan", title: "Orphan", teamId: "missing-team" });

      const detail: TeamDetail = {
        team: {
          id: "team-1",
          title: "Cross Repo Analysis",
          goal: "Compare two repos",
          status: "completed",
          handoffRoundsUsed: 2,
          maxHandoffRounds: 8,
          createdAt: 10,
          updatedAt: 20,
        },
        members: [m1, m2],
        messages: [],
      };

      const taskMap = new Map<string, Task>([
        [solo.id, solo],
        [m1.id, m1],
        [m2.id, m2],
        [orphanMember.id, orphanMember],
      ]);
      const teamMap = new Map<string, TeamDetail>([[detail.team.id, detail]]);

      // Explicit team:<id> (team convergence auto-report)
      const byExplicit = resolveMessageEntities(["team:team-1"], taskMap, teamMap);
      expect(byExplicit.teams.map((d) => d.team.id)).toEqual(["team-1"]);
      expect(byExplicit.tasks).toEqual([]);

      // Legacy member task IDs collapse into a single TeamDetail
      const byMembers = resolveMessageEntities(["m1", "m2"], taskMap, teamMap);
      expect(byMembers.teams.map((d) => d.team.id)).toEqual(["team-1"]);
      expect(byMembers.tasks).toEqual([]);

      // Mixed standalone + team + orphan fallback
      const mixed = resolveMessageEntities(
        ["team:team-1", "m1", "solo-1", "m-orphan", "team:nonexistent"],
        taskMap,
        teamMap
      );
      expect(mixed.teams.map((d) => d.team.id)).toEqual(["team-1"]);
      expect(mixed.tasks.map((t) => t.id)).toEqual(["solo-1", "m-orphan"]);

      // Live + disbanded coexistence suppresses the disbanded remnant cleanly
      const disbanded: TeamDetail = {
        team: {
          id: "team-old",
          title: "Old Disbanded Team",
          goal: "",
          status: "disbanded",
          handoffRoundsUsed: 0,
          maxHandoffRounds: 8,
          createdAt: 1,
          updatedAt: 2,
        },
        members: [],
        messages: [],
      };
      teamMap.set(disbanded.team.id, disbanded);
      const replaced = resolveMessageEntities(
        ["team:team-old", "team:team-1"],
        taskMap,
        teamMap
      );
      expect(replaced.teams.map((d) => d.team.id)).toEqual(["team-1"]);

      // Historical message referencing ONLY a disbanded team still resolves it
      const historicalOnly = resolveMessageEntities(["team:team-old"], taskMap, teamMap);
      expect(historicalOnly.teams.map((d) => d.team.id)).toEqual(["team-old"]);
    });

    it("identifies built-in workspace tasks strictly by projectId and formats localized labels", () => {
      const wsTask = makeTask({
        id: "ws-1",
        projectId: BUILTIN_WORKSPACE_PROJECT_ID,
        projectName: "General",
      });
      const userTaskNamedGeneral = makeTask({
        id: "user-1",
        projectId: "proj-custom",
        projectName: "General",
      });

      expect(isWorkspaceTask(wsTask)).toBe(true);
      expect(isWorkspaceTask(userTaskNamedGeneral)).toBe(false);
      expect(formatTaskProjectLabel(wsTask, "通用")).toBe("通用");
      expect(formatTaskProjectLabel(wsTask, "General")).toBe("General");
      expect(formatTaskProjectLabel(userTaskNamedGeneral, "通用")).toBe("General");
    });

    it("manages workflowRuns and verificationsByTask state and selectors", () => {
      const store = createAppStore();

      expect(store.getState().settings.defaultAutonomyLevel).toBe("milestone");
      expect(store.getState().settings.maxAutoVerifyRetries).toBe(2);
      expect(store.getState().settings.maxAutoOrchestratorHops).toBe(5);
      expect(store.getState().settings.autoSettleStalledTools).toBe(true);

      const mkRun = (
        id: string,
        projectId: string,
        status: WorkflowRun["status"],
        updatedAt: number
      ): WorkflowRun => ({
        id,
        projectId,
        sessionId: null,
        goal: `Goal ${id}`,
        autonomyLevel: "milestone",
        status,
        currentStepIndex: 0,
        maxHops: 5,
        hopsUsed: 0,
        checkpointPolicy: "milestone",
        runbookId: null,
        createdAt: 100,
        updatedAt,
        steps: [],
      });

      store.upsertWorkflowRun(mkRun("wf-done", "p1", "completed", 300));
      store.upsertWorkflowRun(mkRun("wf-run", "p1", "running", 200));
      store.upsertWorkflowRun(mkRun("wf-gate", "p2", "awaiting_gate", 400));

      expect(selectWorkflowRuns(store.getState().workflowRuns).map((r) => r.id)).toEqual([
        "wf-gate",
        "wf-done",
        "wf-run",
      ]);
      expect(
        selectWorkflowRuns(store.getState().workflowRuns, "p1").map((r) => r.id)
      ).toEqual(["wf-done", "wf-run"]);
      expect(
        selectActiveWorkflowRuns(store.getState().workflowRuns).map((r) => r.id)
      ).toEqual(["wf-gate", "wf-run"]);
      expect(selectWorkflowRunById(store.getState().workflowRuns, "wf-run")?.goal).toBe(
        "Goal wf-run"
      );

      store.removeWorkflowRun("wf-done");
      expect(store.getState().workflowRuns.map((r) => r.id)).toEqual([
        "wf-gate",
        "wf-run",
      ]);

      const mkReceipt = (
        id: string,
        taskId: string,
        passed: boolean,
        createdAt: number
      ): VerificationReceipt => ({
        id,
        taskId,
        workdir: "/tmp/wt",
        headCommitSha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        worktreeTreeHash: "1111111111111111111111111111111111111111",
        command: "pnpm test",
        passed,
        exitCode: passed ? 0 : 1,
        durationMs: 500,
        outputTail: passed ? "ok" : "err",
        createdAt,
      });

      expect(selectLatestVerification(store.getState().verificationsByTask, "t1")).toBeNull();
      store.upsertVerificationReceipt(mkReceipt("r1", "t1", false, 1000));
      store.upsertVerificationReceipt(mkReceipt("r2", "t1", true, 2000));
      expect(selectLatestVerification(store.getState().verificationsByTask, "t1")?.id).toBe(
        "r2"
      );
      expect(
        selectTaskVerifications(store.getState().verificationsByTask, "t1").map((r) => r.id)
      ).toEqual(["r2", "r1"]);

      store.setTaskVerifications("t1", [mkReceipt("r3", "t1", true, 3000)]);
      expect(selectLatestVerification(store.getState().verificationsByTask, "t1")?.id).toBe(
        "r3"
      );
    });

    it("computes unified per-project active work counts across standalone tasks and collaborative teams", () => {
      const mkDetail = (
        id: string,
        status: TeamDetail["team"]["status"],
        members: Task[]
      ): TeamDetail => ({
        team: {
          id,
          title: id,
          goal: "",
          status,
          maxHandoffRounds: 8,
          handoffRoundsUsed: 1,
          createdAt: 1,
          updatedAt: 2,
        },
        members,
        messages: [],
      });

      // Standalone tasks on p1: running + queued + waiting_input count; done/error/stopped/archived/standby do not
      const soloRunning = makeTask({ id: "s-run", projectId: "p1", status: "running" });
      const soloQueued = makeTask({ id: "s-q", projectId: "p1", status: "queued" });
      const soloWaiting = makeTask({ id: "s-wait", projectId: "p1", status: "waiting_input" });
      const soloDone = makeTask({ id: "s-done", projectId: "p1", status: "done" });
      const soloError = makeTask({ id: "s-err", projectId: "p1", status: "error" });
      const soloStopped = makeTask({ id: "s-stop", projectId: "p1", status: "stopped" });
      const soloArchived = makeTask({ id: "s-arch", projectId: "p1", status: "archived" });
      const soloStandby = makeTask({ id: "s-sb", projectId: "p1", status: "standby" });

      // Active single-project team on p1 with 2 parallel running members + 1 standby member -> counts as 1 team (not 2 or 3)
      const t1m1 = makeTask({ id: "t1-m1", projectId: "p1", status: "running", teamId: "team-active-p1", memberName: "coder-1" });
      const t1m2 = makeTask({ id: "t1-m2", projectId: "p1", status: "running", teamId: "team-active-p1", memberName: "coder-2" });
      const t1m3 = makeTask({ id: "t1-m3", projectId: "p1", status: "standby", teamId: "team-active-p1", memberName: "reviewer" });

      // Active cross-repo team spanning p2 (done during handoff) and p3 (standby awaiting wake) -> counts as 1 team on both p2 and p3
      const t2m1 = makeTask({ id: "t2-m1", projectId: "p2", status: "done", teamId: "team-cross", memberName: "frontend" });
      const t2m2 = makeTask({ id: "t2-m2", projectId: "p3", status: "standby", teamId: "team-cross", memberName: "backend" });

      // Paused team on p4 with no live members -> 0
      const t3m1 = makeTask({ id: "t3-m1", projectId: "p4", status: "error", teamId: "team-paused-idle", memberName: "coder" });
      const t3m2 = makeTask({ id: "t3-m2", projectId: "p4", status: "standby", teamId: "team-paused-idle", memberName: "reviewer" });

      // Paused team on p5 whose member just resumed in `tasks` before `teams` refreshed -> counts as 1 immediately
      const t4m1Stale = makeTask({ id: "t4-m1", projectId: "p5", status: "stopped", teamId: "team-paused-resuming", memberName: "coder" });
      const t4m1Live = makeTask({ id: "t4-m1", projectId: "p5", status: "running", teamId: "team-paused-resuming", memberName: "coder" });

      // Completed team on p4 -> 0
      const t5m1 = makeTask({ id: "t5-m1", projectId: "p4", status: "done", teamId: "team-completed", memberName: "coder" });

      // Disbanded team on p4 even with stale `running` member in both `teams` and `tasks` -> 0
      const t6m1 = makeTask({ id: "t6-m1", projectId: "p4", status: "running", teamId: "team-disbanded", memberName: "coder" });

      // Unloaded / not-yet-hydrated team present only in `tasks` (2 live members on p6 -> deduplicated to 1)
      const orphanLive1 = makeTask({ id: "o-1", projectId: "p6", status: "running", teamId: "team-unloaded", memberName: "a" });
      const orphanLive2 = makeTask({ id: "o-2", projectId: "p6", status: "waiting_input", teamId: "team-unloaded", memberName: "b" });
      const orphanDone = makeTask({ id: "o-3", projectId: "p4", status: "done", teamId: "team-unloaded-done", memberName: "c" });

      // Active team present only in `teams` (members not yet in `tasks`) on p7 -> counts as 1
      const teamOnlyMember = makeTask({ id: "to-1", projectId: "p7", status: "queued", teamId: "team-only", memberName: "coder" });

      const tasks: Task[] = [
        soloRunning,
        soloQueued,
        soloWaiting,
        soloDone,
        soloError,
        soloStopped,
        soloArchived,
        soloStandby,
        t1m1,
        t1m2,
        t1m3,
        t2m1,
        t2m2,
        t3m1,
        t3m2,
        t4m1Live,
        t5m1,
        t6m1,
        orphanLive1,
        orphanLive2,
        orphanDone,
      ];

      const teams: TeamDetail[] = [
        mkDetail("team-active-p1", "active", [t1m1, t1m2, t1m3]),
        mkDetail("team-cross", "active", [t2m1, t2m2]),
        mkDetail("team-paused-idle", "paused", [t3m1, t3m2]),
        mkDetail("team-paused-resuming", "paused", [t4m1Stale]),
        mkDetail("team-completed", "completed", [t5m1]),
        mkDetail("team-disbanded", "disbanded", [t6m1]),
        mkDetail("team-only", "active", [teamOnlyMember]),
      ];

      const map = selectProjectActiveWorkMap(tasks, teams);

      expect(map.get("p1")).toEqual({
        activeTaskCount: 3,
        activeTeamCount: 1,
        totalActiveCount: 4,
      });
      expect(map.get("p2")).toEqual({
        activeTaskCount: 0,
        activeTeamCount: 1,
        totalActiveCount: 1,
      });
      expect(map.get("p3")).toEqual({
        activeTaskCount: 0,
        activeTeamCount: 1,
        totalActiveCount: 1,
      });
      expect(map.get("p4")).toBeUndefined();
      expect(map.get("p5")).toEqual({
        activeTaskCount: 0,
        activeTeamCount: 1,
        totalActiveCount: 1,
      });
      expect(map.get("p6")).toEqual({
        activeTaskCount: 0,
        activeTeamCount: 1,
        totalActiveCount: 1,
      });
      expect(map.get("p7")).toEqual({
        activeTaskCount: 0,
        activeTeamCount: 1,
        totalActiveCount: 1,
      });
    });
  });
});
