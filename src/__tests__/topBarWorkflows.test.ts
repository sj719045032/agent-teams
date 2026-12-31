import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  BUILTIN_WORKSPACE_PROJECT_ID,
  appStoreActions,
  createWorkflowProjectLookup,
  resolveWorkflowRunProjects,
  selectActiveWorkflowRuns,
  selectTerminalWorkflowRuns,
  selectWorkflowRunCounts,
  summarizeWorkflowRunProgress,
} from "../store/appStore";
import { TopBar } from "../components/TopBar";
import { WorkflowRunCard } from "../components/WorkflowRunCard";
import {
  TopBarWorkflowsPopover,
  createWorkflowPopoverNavigationHandlers,
  resolveDefaultWorkflowPopoverTab,
  resolveWorkflowPopoverOpenTransition,
} from "../components/topbar/TopBarWorkflowsPopover";
import {
  dispatchWorkflowStepNavigation,
  resolveWorkflowStepTarget,
} from "../utils/workflowDisplay";
import { TopBarProjectsPopover } from "../components/topbar/TopBarProjectsPopover";
import { ProjectsWidget } from "../components/widgets/ProjectsWidget";
import type { WidgetContext } from "../components/widgets/WidgetRegistry";
import type {
  Project,
  Task,
  TeamDetail,
  WorkflowRun,
  WorkflowStep,
} from "../types";

function makeProject(overrides: Partial<Project> = {}): Project {
  return {
    id: overrides.id ?? "p1",
    name: overrides.name ?? "agent-teams",
    path: overrides.path ?? "/workspace/agent-teams",
    description: overrides.description ?? "",
    defaultMode: overrides.defaultMode ?? "auto",
    initScript: overrides.initScript ?? null,
    defaultInstructions: overrides.defaultInstructions ?? "",
    createdAt: overrides.createdAt ?? 1,
    ...overrides,
  };
}

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-1",
    projectId: overrides.projectId ?? "p1",
    projectName: overrides.projectName ?? "agent-teams",
    title: overrides.title ?? "Task",
    prompt: overrides.prompt ?? "Do work",
    status: overrides.status ?? "running",
    mode: overrides.mode ?? "auto",
    model: overrides.model ?? "default",
    provider: overrides.provider ?? "agy",
    isolationType: overrides.isolationType ?? "worktree",
    workdir: overrides.workdir ?? "/tmp/wt",
    branchName: overrides.branchName ?? "feat/test",
    baseBranch: overrides.baseBranch ?? "main",
    agyConversationId: overrides.agyConversationId ?? null,
    latestStepText: overrides.latestStepText ?? "",
    finalSummary: overrides.finalSummary ?? null,
    errorMessage: overrides.errorMessage ?? null,
    waitingReason: overrides.waitingReason ?? null,
    totalTokens: overrides.totalTokens ?? 0,
    diffFilesCount: overrides.diffFilesCount ?? 0,
    diffAdditions: overrides.diffAdditions ?? 0,
    diffDeletions: overrides.diffDeletions ?? 0,
    teamId: overrides.teamId ?? null,
    memberName: overrides.memberName ?? "",
    lastActivityAt: overrides.lastActivityAt ?? 100,
    createdAt: overrides.createdAt ?? 100,
    updatedAt: overrides.updatedAt ?? 100,
    ...overrides,
  };
}

function makeTeam(
  id: string,
  members: Task[],
  status: TeamDetail["team"]["status"] = "active"
): TeamDetail {
  return {
    team: {
      id,
      title: `Team ${id}`,
      goal: "Coordinate cross-repo work",
      status,
      maxHandoffRounds: 8,
      handoffRoundsUsed: 1,
      createdAt: 100,
      updatedAt: 200,
    },
    members,
    messages: [],
  };
}

function makeStep(
  workflowRunId: string,
  stepIndex: number,
  overrides: Partial<WorkflowStep> = {}
): WorkflowStep {
  return {
    id: overrides.id ?? `${workflowRunId}-step-${stepIndex}`,
    workflowRunId,
    stepIndex,
    name: overrides.name ?? `Step ${stepIndex + 1}`,
    kind: overrides.kind ?? "implement",
    status: overrides.status ?? (stepIndex === 0 ? "running" : "pending"),
    linkedTaskId: overrides.linkedTaskId ?? null,
    linkedTeamId: overrides.linkedTeamId ?? null,
    verificationReceiptId: overrides.verificationReceiptId ?? null,
    onFailure: overrides.onFailure ?? "pause",
    retriesUsed: overrides.retriesUsed ?? 0,
    maxRetries: overrides.maxRetries ?? 2,
    command: overrides.command ?? null,
    irreversible: overrides.irreversible ?? false,
    summary: overrides.summary ?? null,
    createdAt: overrides.createdAt ?? 100 + stepIndex,
    updatedAt: overrides.updatedAt ?? 100 + stepIndex,
  };
}

function makeWorkflowRun(overrides: Partial<WorkflowRun> = {}): WorkflowRun {
  const id = overrides.id ?? "wf-1";
  const steps = overrides.steps ?? [
    makeStep(id, 0, { name: "方案调研", kind: "research", status: "running" }),
    makeStep(id, 1, { name: "实现改造", kind: "implement", status: "pending" }),
  ];
  return {
    id,
    projectId: overrides.projectId ?? "p1",
    sessionId: overrides.sessionId ?? "sess-1",
    goal: overrides.goal ?? "多阶段迭代交付",
    autonomyLevel: overrides.autonomyLevel ?? "milestone",
    status: overrides.status ?? "running",
    currentStepIndex: overrides.currentStepIndex ?? 0,
    maxHops: overrides.maxHops ?? 6,
    hopsUsed: overrides.hopsUsed ?? 0,
    checkpointPolicy: overrides.checkpointPolicy ?? "milestone",
    runbookId: overrides.runbookId ?? null,
    createdAt: overrides.createdAt ?? 100,
    updatedAt: overrides.updatedAt ?? 200,
    steps,
  };
}

const dummyWidgetContext: WidgetContext = {
  onInspectTask: () => {},
  onOpenTeamBoard: () => {},
  onStopTask: () => {},
  onResumeTask: () => {},
  onResumeTeam: () => {},
  onDisbandTeam: () => {},
  onQuickApprove: () => {},
  onQuickMerge: () => {},
  onArchiveTask: () => {},
  onArchiveAllDone: () => {},
  onQuoteTaskToMaster: () => {},
  onQuoteProjectToMaster: () => {},
  onDeleteProject: () => {},
  onRegisterRepo: async () => {},
  onPromptMaster: () => {},
};

afterEach(() => {
  appStoreActions.resetStore();
});

describe("Workflow selectors (progress, priority sorting, counts, cross-project attribution)", () => {
  it("resolves 1-based step progress, sorts out-of-order steps, and clamps edge indices", () => {
    const tenSteps = Array.from({ length: 10 }, (_, idx) =>
      makeStep("wf-10", idx, { name: `PR-${idx + 1}` })
    ).reverse();

    const first = summarizeWorkflowRunProgress(
      makeWorkflowRun({ id: "wf-10", currentStepIndex: 0, steps: tenSteps })
    );
    expect(first.currentStepNumber).toBe(1);
    expect(first.totalSteps).toBe(10);
    expect(first.currentStep?.name).toBe("PR-1");

    const clamped = summarizeWorkflowRunProgress(
      makeWorkflowRun({ id: "wf-10", currentStepIndex: 99, steps: tenSteps })
    );
    expect(clamped.currentStepNumber).toBe(10);
    expect(clamped.currentStep?.name).toBe("PR-10");

    const empty = summarizeWorkflowRunProgress(
      makeWorkflowRun({ id: "wf-empty", currentStepIndex: 0, steps: [] })
    );
    expect(empty).toEqual({
      currentStepNumber: 0,
      totalSteps: 0,
      currentStep: null,
    });
  });

  it("prioritizes awaiting_gate > active > paused, separates terminal history, and computes counts", () => {
    const runs = [
      makeWorkflowRun({ id: "wf-done", status: "completed", updatedAt: 900 }),
      makeWorkflowRun({ id: "wf-cancel", status: "cancelled", updatedAt: 800 }),
      makeWorkflowRun({ id: "wf-paused", status: "paused", updatedAt: 700 }),
      makeWorkflowRun({ id: "wf-running", status: "running", updatedAt: 500 }),
      makeWorkflowRun({ id: "wf-verify", status: "verifying", updatedAt: 600 }),
      makeWorkflowRun({ id: "wf-gate", status: "awaiting_gate", updatedAt: 300 }),
    ];

    expect(selectActiveWorkflowRuns(runs).map((r) => r.id)).toEqual([
      "wf-gate",
      "wf-verify",
      "wf-running",
      "wf-paused",
    ]);
    expect(selectTerminalWorkflowRuns(runs).map((r) => r.id)).toEqual([
      "wf-done",
      "wf-cancel",
    ]);
    expect(selectWorkflowRunCounts(runs)).toEqual({
      totalCount: 6,
      activeCount: 4,
      awaitingGateCount: 1,
      runningCount: 2,
      pausedCount: 1,
      terminalCount: 2,
    });
  });

  it("resolves single-repo, cross-repo (via linked tasks/teams), and general workspace workflows", () => {
    const projects = [
      makeProject({ id: "p1", name: "agent-teams" }),
      makeProject({ id: "p2", name: "cbdc-chain" }),
    ];
    const taskRepo2 = makeTask({
      id: "t-p2",
      projectId: "p2",
      projectName: "cbdc-chain",
    });
    const teamCross = makeTeam("tm-cross", [
      makeTask({ id: "m1", projectId: "p1", projectName: "agent-teams", teamId: "tm-cross" }),
      makeTask({ id: "m2", projectId: "p2", projectName: "cbdc-chain", teamId: "tm-cross" }),
    ]);
    const lookup = createWorkflowProjectLookup(projects, [taskRepo2], [teamCross]);

    const single = resolveWorkflowRunProjects(
      makeWorkflowRun({ id: "wf-single", projectId: "p1" }),
      lookup,
      "通用工作区"
    );
    expect(single).toEqual({
      labels: ["agent-teams"],
      isCrossProject: false,
      isGeneralWorkspace: false,
    });

    const crossViaTeam = resolveWorkflowRunProjects(
      makeWorkflowRun({
        id: "wf-cross-team",
        projectId: "p1",
        steps: [
          makeStep("wf-cross-team", 0, { linkedTeamId: "tm-cross" }),
        ],
      }),
      lookup,
      "通用工作区"
    );
    expect(crossViaTeam).toEqual({
      labels: ["agent-teams", "cbdc-chain"],
      isCrossProject: true,
      isGeneralWorkspace: false,
    });

    const workspaceOnly = resolveWorkflowRunProjects(
      makeWorkflowRun({
        id: "wf-ws",
        projectId: BUILTIN_WORKSPACE_PROJECT_ID,
      }),
      lookup,
      "通用工作区"
    );
    expect(workspaceOnly).toEqual({
      labels: ["通用工作区"],
      isCrossProject: false,
      isGeneralWorkspace: true,
    });
  });
});

describe("TopBar progressive disclosure & pure Projects resource view", () => {
  const baseTopBarProps = {
    tasks: [],
    projects: [makeProject({ id: "p1", name: "agent-teams" })],
    teams: [],
    runningCount: 0,
    attentionCount: 0,
    compact: false,
    onToggleCompact: () => {},
    onOpenSettings: () => {},
    onInspectTask: () => {},
    onStopTask: () => {},
    onResumeTask: () => {},
    onQuickApprove: () => {},
    onQuickMerge: () => {},
    onArchiveTask: () => {},
    onArchiveAllDone: () => {},
    onUnarchiveTask: () => {},
    onDeleteTask: () => {},
    onQuoteTaskToMaster: () => {},
    onQuoteProjectToMaster: () => {},
    onDeleteProject: () => {},
    onPromptMaster: () => {},
  };

  it("hides Workflows capsule when there are no workflow runs, and reveals it when runs exist", () => {
    const emptyHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBar, {
          ...baseTopBarProps,
          workflowRuns: [],
        }),
      })
    );
    expect(emptyHtml).not.toContain('data-testid="topbar-workflows-trigger"');
    expect(emptyHtml).not.toContain("topbar-projects-workflow-pill");

    const activeHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBar, {
          ...baseTopBarProps,
          workflowRuns: [makeWorkflowRun({ id: "wf-1", status: "running" })],
        }),
      })
    );
    expect(activeHtml).toContain('data-testid="topbar-workflows-trigger"');
    expect(activeHtml).toContain("工作流 (1)");
    expect(activeHtml).not.toContain("topbar-projects-workflow-pill");

    const compactHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBar, {
          ...baseTopBarProps,
          compact: true,
          workflowRuns: [makeWorkflowRun({ id: "wf-1", status: "running" })],
        }),
      })
    );
    expect(compactHtml).not.toContain('data-testid="topbar-workflows-trigger"');
  });

  it("keeps TopBarProjectsPopover and ProjectsWidget strictly free of workflow badges and tooltips", () => {
    const projects = [
      makeProject({ id: "p1", name: "agent-teams" }),
      makeProject({ id: "p2", name: "cbdc-chain" }),
    ];
    const runs = [
      makeWorkflowRun({
        id: "wf-long",
        projectId: "p2",
        goal: "十步离线根密钥轮换重构迁移",
        status: "awaiting_gate",
        currentStepIndex: 3,
      }),
    ];
    appStoreActions.setProjects(projects);
    appStoreActions.setWorkflowRuns(runs);

    const popoverHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBarProjectsPopover, {
          projects,
          tasks: [],
          teams: [],
          isOpen: true,
          onToggle: () => {},
          onClose: () => {},
          onQuoteProjectToMaster: () => {},
          onDeleteProject: () => {},
          onPromptMaster: () => {},
        }),
      })
    );

    const widgetHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(ProjectsWidget, {
          card: { type: "projects" },
          ctx: dummyWidgetContext,
        }),
      })
    );

    for (const html of [popoverHtml, widgetHtml]) {
      expect(html).not.toContain("topbar-projects-workflow-pill");
      expect(html).not.toContain("project-workflow-badge-");
      expect(html).not.toContain("活跃工作流");
      expect(html).not.toContain("十步离线根密钥轮换重构迁移");
    }
  });
});

describe("TopBarWorkflowsPopover multi-workflow & cross-project presentation", () => {
  it("renders capsule states across awaiting_gate, running, paused, and history-only in zh-CN and en-US", () => {
    const projects = [makeProject({ id: "p1", name: "agent-teams" })];

    const renderTrigger = (
      workflowRuns: WorkflowRun[],
      locale: "zh-CN" | "en-US"
    ) =>
      renderToStaticMarkup(
        React.createElement(I18nProvider, {
          initialLocale: locale,
          children: React.createElement(TopBarWorkflowsPopover, {
            workflowRuns,
            projects,
            tasks: [],
            teams: [],
            isOpen: false,
            onToggle: () => {},
            onClose: () => {},
            onInspectTask: () => {},
            onOpenTeamBoard: () => {},
          }),
        })
      );

    // 1. Awaiting gate highest priority
    const gateZh = renderTrigger(
      [
        makeWorkflowRun({ id: "wf-r", status: "running" }),
        makeWorkflowRun({ id: "wf-g", status: "awaiting_gate" }),
      ],
      "zh-CN"
    );
    expect(gateZh).toContain("工作流 · 1 待确认");
    expect(gateZh).not.toContain("title=");

    const gateEn = renderTrigger(
      [makeWorkflowRun({ id: "wf-g", status: "awaiting_gate" })],
      "en-US"
    );
    expect(gateEn).toContain("Workflows · 1 gate");

    // 2. Running
    expect(
      renderTrigger(
        [
          makeWorkflowRun({ id: "wf-1", status: "running" }),
          makeWorkflowRun({ id: "wf-2", status: "paused" }),
        ],
        "zh-CN"
      )
    ).toContain("工作流 (2)");

    // 3. Paused only
    expect(
      renderTrigger([makeWorkflowRun({ id: "wf-p", status: "paused" })], "zh-CN")
    ).toContain("工作流 (1 暂停)");
    expect(
      renderTrigger([makeWorkflowRun({ id: "wf-p", status: "paused" })], "en-US")
    ).toContain("Workflows (1 paused)");

    // 4. Terminal history only
    expect(
      renderTrigger(
        [makeWorkflowRun({ id: "wf-d", status: "completed" })],
        "zh-CN"
      )
    ).toContain(">工作流<");
    expect(
      renderTrigger(
        [makeWorkflowRun({ id: "wf-d", status: "cancelled" })],
        "en-US"
      )
    ).toContain(">Workflows<");
  });

  it("renders multi-workflow list with cross-project badges, workspace runs, segmented bars, and controls", () => {
    const projects = [
      makeProject({ id: "p1", name: "agent-teams" }),
      makeProject({ id: "p2", name: "cbdc-chain" }),
    ];
    const teamCross = makeTeam("tm-cross", [
      makeTask({ id: "m1", projectId: "p1", projectName: "agent-teams", teamId: "tm-cross" }),
      makeTask({ id: "m2", projectId: "p2", projectName: "cbdc-chain", teamId: "tm-cross" }),
    ]);

    const tenSteps = Array.from({ length: 10 }, (_, idx) =>
      makeStep("wf-cross", idx, {
        name: idx === 3 ? "PR-04: 离线根密钥轮换" : `PR-${idx + 1}`,
        status: idx < 3 ? "passed" : idx === 3 ? "running" : "pending",
        linkedTeamId: idx === 3 ? "tm-cross" : null,
      })
    );

    const wfCross = makeWorkflowRun({
      id: "wf-cross",
      projectId: "p1",
      goal: "跨仓密钥体系重构",
      status: "running",
      currentStepIndex: 3,
      steps: tenSteps,
      updatedAt: 500,
    });
    const wfWorkspace = makeWorkflowRun({
      id: "wf-ws",
      projectId: BUILTIN_WORKSPACE_PROJECT_ID,
      goal: "架构方案多模型对比调研",
      status: "paused",
      currentStepIndex: 0,
      steps: [
        makeStep("wf-ws", 0, {
          name: "多模型调研",
          kind: "research",
          status: "running",
          linkedTaskId: "task-ws-1",
        }),
      ],
      updatedAt: 400,
    });
    const wfHistory = makeWorkflowRun({
      id: "wf-done",
      projectId: "p2",
      goal: "已完成旧发布",
      status: "completed",
      updatedAt: 300,
    });

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBarWorkflowsPopover, {
          workflowRuns: [wfCross, wfWorkspace, wfHistory],
          projects,
          tasks: [],
          teams: [teamCross],
          isOpen: true,
          onToggle: () => {},
          onClose: () => {},
          onInspectTask: () => {},
          onOpenTeamBoard: () => {},
        }),
      })
    );

    expect(html).toContain('data-testid="topbar-workflows-popover"');
    expect(html).toContain("活跃 (2)");
    expect(html).toContain("历史 (1)");
    expect(html).toContain('data-testid="workflow-cross-project-wf-cross"');
    expect(html).toContain("跨项目");
    expect(html).toContain("agent-teams");
    expect(html).toContain("cbdc-chain");
    expect(html).toContain("4/10");
    expect(html).toContain("PR-04: 离线根密钥轮换");
    expect(html).toContain('data-testid="workflow-segments-wf-cross"');
    expect(html).toContain('data-testid="workflow-toggle-steps-wf-cross"');
    expect(html).toContain("展开全部 10 步");
    expect(html).toContain('data-testid="workflow-pause-wf-cross"');
    expect(html).toContain('data-testid="workflow-cancel-wf-cross"');
    // General workspace workflow is preserved and clearly labeled
    expect(html).toContain("架构方案多模型对比调研");
    expect(html).toContain(">通用<");
    expect(html).toContain('data-testid="workflow-resume-wf-ws"');
  });

  it("defaults to history tab when only terminal workflow runs exist", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBarWorkflowsPopover, {
          workflowRuns: [
            makeWorkflowRun({
              id: "wf-old",
              projectId: "p1",
              goal: "历史发版流水线",
              status: "completed",
            }),
          ],
          projects: [makeProject({ id: "p1", name: "agent-teams" })],
          tasks: [],
          teams: [],
          isOpen: true,
          onToggle: () => {},
          onClose: () => {},
          onInspectTask: () => {},
          onOpenTeamBoard: () => {},
        }),
      })
    );

    expect(html).toContain("活跃 (0)");
    expect(html).toContain("历史 (1)");
    expect(html).toContain("历史发版流水线");
    expect(html).toContain("已完成");
  });

  it("resolves default popover tab on open edge only without overriding manual tab switches while open", () => {
    expect(resolveDefaultWorkflowPopoverTab(2, 0)).toBe("active");
    expect(resolveDefaultWorkflowPopoverTab(1, 3)).toBe("active");
    expect(resolveDefaultWorkflowPopoverTab(0, 2)).toBe("history");
    expect(resolveDefaultWorkflowPopoverTab(0, 0)).toBe("active");

    // Rising edge (closed -> open) selects smart default tab
    expect(
      resolveWorkflowPopoverOpenTransition({
        wasOpen: false,
        isOpen: true,
        activeCount: 2,
        terminalCount: 0,
      })
    ).toEqual({ nextTab: "active", clearSearch: false });
    expect(
      resolveWorkflowPopoverOpenTransition({
        wasOpen: false,
        isOpen: true,
        activeCount: 0,
        terminalCount: 2,
      })
    ).toEqual({ nextTab: "history", clearSearch: false });

    // Already open: never overrides user's manual switch to an empty tab
    expect(
      resolveWorkflowPopoverOpenTransition({
        wasOpen: true,
        isOpen: true,
        activeCount: 2,
        terminalCount: 0,
      })
    ).toEqual({ clearSearch: false });
    expect(
      resolveWorkflowPopoverOpenTransition({
        wasOpen: true,
        isOpen: true,
        activeCount: 0,
        terminalCount: 2,
      })
    ).toEqual({ clearSearch: false });

    // Falling edge (open -> closed) clears search without touching tab
    expect(
      resolveWorkflowPopoverOpenTransition({
        wasOpen: true,
        isOpen: false,
        activeCount: 2,
        terminalCount: 0,
      })
    ).toEqual({ clearSearch: true });
  });
});

describe("Workflow popover step click navigation (current step capsule & expanded steps list)", () => {
  it("resolves linked team, linked task, fallback workflowStepId, and unlinked steps deterministically", () => {
    const project = makeProject({ id: "p1", name: "agent-teams" });
    const standaloneTask = makeTask({
      id: "task-impl-1",
      title: "实现点击跳转",
      workflowRunId: "wf-nav",
      workflowStepId: "step-fallback-task",
    });
    const teamMember = makeTask({
      id: "task-member-1",
      teamId: "team-review-1",
      memberName: "reviewer",
      workflowRunId: "wf-nav",
      workflowStepId: "step-fallback-team",
    });
    const team = makeTeam("team-review-1", [teamMember]);
    const lookup = createWorkflowProjectLookup(
      [project],
      [standaloneTask],
      [team]
    );

    const teamStep = makeStep("wf-nav", 0, {
      id: "step-explicit-team",
      linkedTeamId: "team-review-1",
      linkedTaskId: "task-impl-1",
    });
    expect(
      resolveWorkflowStepTarget(teamStep, {
        hasTeamHandler: true,
        hasTaskHandler: true,
        lookup,
      })
    ).toEqual({
      kind: "team",
      teamId: "team-review-1",
      title: "Team team-review-1",
    });

    const taskStep = makeStep("wf-nav", 1, {
      id: "step-explicit-task",
      linkedTaskId: "task-impl-1",
      linkedTeamId: null,
    });
    expect(
      resolveWorkflowStepTarget(taskStep, {
        hasTeamHandler: true,
        hasTaskHandler: true,
        lookup,
      })
    ).toEqual({
      kind: "task",
      taskId: "task-impl-1",
      title: "实现点击跳转",
    });

    // Fallback resolution via task.workflowStepId when step DTO has not yet received linked_* fields
    const fallbackTaskStep = makeStep("wf-nav", 2, {
      id: "step-fallback-task",
      linkedTaskId: null,
      linkedTeamId: null,
    });
    expect(
      resolveWorkflowStepTarget(fallbackTaskStep, {
        hasTeamHandler: true,
        hasTaskHandler: true,
        lookup,
      })
    ).toEqual({
      kind: "task",
      taskId: "task-impl-1",
      title: "实现点击跳转",
    });

    const fallbackTeamStep = makeStep("wf-nav", 3, {
      id: "step-fallback-team",
      linkedTaskId: null,
      linkedTeamId: null,
    });
    expect(
      resolveWorkflowStepTarget(fallbackTeamStep, {
        hasTeamHandler: true,
        hasTaskHandler: true,
        lookup,
      })
    ).toEqual({
      kind: "team",
      teamId: "team-review-1",
      title: "Team team-review-1",
    });

    const unlinkedStep = makeStep("wf-nav", 4, {
      id: "step-unlinked",
      linkedTaskId: null,
      linkedTeamId: null,
    });
    expect(
      resolveWorkflowStepTarget(unlinkedStep, {
        hasTeamHandler: true,
        hasTaskHandler: true,
        lookup,
      })
    ).toBeNull();
  });

  it("closes popover before opening linked task or team drawer on step click", () => {
    const events: string[] = [];
    const handlers = createWorkflowPopoverNavigationHandlers({
      onClose: () => events.push("close"),
      onInspectTask: (taskId) => events.push(`task:${taskId}`),
      onOpenTeamBoard: (teamId) => events.push(`team:${teamId}`),
    });

    expect(
      dispatchWorkflowStepNavigation(
        { kind: "task", taskId: "task-42", title: "调研任务" },
        handlers
      )
    ).toBe(true);
    expect(events).toEqual(["close", "task:task-42"]);

    events.length = 0;
    expect(
      dispatchWorkflowStepNavigation(
        { kind: "team", teamId: "team-7", title: "写审小队" },
        handlers
      )
    ).toBe(true);
    expect(events).toEqual(["close", "team:team-7"]);

    events.length = 0;
    expect(dispatchWorkflowStepNavigation(null, handlers)).toBe(false);
    expect(events).toEqual([]);
  });

  it("renders interactive clickable affordances, hover styles, and tooltips on current step capsule and expanded steps list", () => {
    const project = makeProject({ id: "p1", name: "agent-teams" });
    const linkedTask = makeTask({ id: "task-pr-1", title: "实现基础能力" });
    const linkedTeam = makeTeam("team-pr-4", [
      makeTask({
        id: "m-coder",
        teamId: "team-pr-4",
        memberName: "coder",
      }),
    ]);
    const lookup = createWorkflowProjectLookup(
      [project],
      [linkedTask],
      [linkedTeam]
    );

    const eightSteps = Array.from({ length: 8 }, (_, idx) =>
      makeStep("wf-click", idx, {
        id: `wf-click-step-${idx}`,
        name: `Step ${idx + 1}`,
        status: idx < 3 ? "passed" : idx === 3 ? "running" : "pending",
        linkedTaskId: idx === 0 ? "task-pr-1" : null,
        linkedTeamId: idx === 3 ? "team-pr-4" : null,
      })
    );
    const run = makeWorkflowRun({
      id: "wf-click",
      projectId: "p1",
      goal: "长程 8 步工作流",
      status: "running",
      currentStepIndex: 3,
      steps: eightSteps,
    });

    const summary = resolveWorkflowRunProjects(run, lookup, "通用");

    const htmlZh = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(WorkflowRunCard, {
          run,
          projectSummary: summary,
          stepTargetLookup: lookup,
          density: "popover",
          defaultStepsExpanded: true,
          onControl: () => {},
          onInspectTask: () => {},
          onOpenTeamBoard: () => {},
        }),
      })
    );

    // Current-step capsule is clickable (linked to team-pr-4)
    expect(htmlZh).toContain('data-testid="workflow-current-step-wf-click"');
    const currentStepBtnMatch = htmlZh.match(
      /<button[^>]*data-testid="workflow-current-step-wf-click"[^>]*>/
    );
    expect(currentStepBtnMatch).not.toBeNull();
    expect(currentStepBtnMatch![0]).toContain('data-step-clickable="true"');
    expect(currentStepBtnMatch![0]).toContain('data-step-link-kind="team"');
    expect(currentStepBtnMatch![0]).not.toContain("disabled");
    expect(currentStepBtnMatch![0]).toContain("cursor-pointer");
    expect(currentStepBtnMatch![0]).toContain("hover:border-indigo-300/60");
    expect(currentStepBtnMatch![0]).toContain("打开协作小队 · Team team-pr-4");

    // Expanded steps list renders all 8 steps with accurate clickable vs disabled state
    expect(htmlZh).toContain('data-testid="workflow-steps-list-wf-click"');

    const taskStepBtn = htmlZh.match(
      /<button[^>]*data-testid="workflow-step-wf-click-step-0"[^>]*>/
    );
    expect(taskStepBtn).not.toBeNull();
    expect(taskStepBtn![0]).toContain('data-step-clickable="true"');
    expect(taskStepBtn![0]).toContain('data-step-link-kind="task"');
    expect(taskStepBtn![0]).not.toContain("disabled");
    expect(taskStepBtn![0]).toContain("cursor-pointer");
    expect(taskStepBtn![0]).toContain("查看关联任务 · 实现基础能力");

    const teamStepBtn = htmlZh.match(
      /<button[^>]*data-testid="workflow-step-wf-click-step-3"[^>]*>/
    );
    expect(teamStepBtn).not.toBeNull();
    expect(teamStepBtn![0]).toContain('data-step-clickable="true"');
    expect(teamStepBtn![0]).toContain('data-step-link-kind="team"');
    expect(teamStepBtn![0]).not.toContain("disabled");

    const unlinkedStepBtn = htmlZh.match(
      /<button[^>]*data-testid="workflow-step-wf-click-step-5"[^>]*>/
    );
    expect(unlinkedStepBtn).not.toBeNull();
    expect(unlinkedStepBtn![0]).toContain('data-step-clickable="false"');
    expect(unlinkedStepBtn![0]).toContain('data-step-link-kind="none"');
    expect(unlinkedStepBtn![0]).toContain("disabled");
    expect(unlinkedStepBtn![0]).toContain("cursor-default");

    // English tooltips also match
    const htmlEn = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(WorkflowRunCard, {
          run,
          projectSummary: summary,
          stepTargetLookup: lookup,
          density: "popover",
          defaultStepsExpanded: true,
          onControl: () => {},
          onInspectTask: () => {},
          onOpenTeamBoard: () => {},
        }),
      })
    );
    expect(htmlEn).toContain("Open linked team board · Team team-pr-4");
    expect(htmlEn).toContain("Inspect linked task · 实现基础能力");
  });
});
