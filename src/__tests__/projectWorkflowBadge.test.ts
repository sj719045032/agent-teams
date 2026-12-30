import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  appStoreActions,
  selectPrimaryActiveWorkflow,
  selectProjectActiveWorkflowMap,
  summarizeWorkflowRunProgress,
} from "../store/appStore";
import { TopBarProjectsPopover } from "../components/topbar/TopBarProjectsPopover";
import { ProjectsWidget } from "../components/widgets/ProjectsWidget";
import type { WidgetContext } from "../components/widgets/WidgetRegistry";
import type { Project, WorkflowRun, WorkflowStep } from "../types";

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

describe("Project active workflow selectors", () => {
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

  it("filters terminal runs, prioritizes awaiting_gate > active > paused, and counts per project", () => {
    const completed = makeWorkflowRun({
      id: "wf-done",
      projectId: "p1",
      status: "completed",
      updatedAt: 999,
    });
    const cancelled = makeWorkflowRun({
      id: "wf-cancel",
      projectId: "p-idle",
      status: "cancelled",
      updatedAt: 999,
    });
    const paused = makeWorkflowRun({
      id: "wf-paused",
      projectId: "p1",
      status: "paused",
      updatedAt: 500,
    });
    const running = makeWorkflowRun({
      id: "wf-running",
      projectId: "p1",
      status: "running",
      updatedAt: 400,
    });
    const gate = makeWorkflowRun({
      id: "wf-gate",
      projectId: "p1",
      status: "awaiting_gate",
      updatedAt: 300,
    });

    const map = selectProjectActiveWorkflowMap([
      completed,
      cancelled,
      paused,
      running,
      gate,
    ]);

    expect(map.has("p-idle")).toBe(false);
    const p1 = map.get("p1");
    expect(p1?.run.id).toBe("wf-gate");
    expect(p1?.activeWorkflowCount).toBe(3);

    const primary = selectPrimaryActiveWorkflow(
      [completed, paused, running],
      new Set(["p1"])
    );
    expect(primary?.run.id).toBe("wf-running");
    expect(primary?.activeWorkflowCount).toBe(2);
  });
});

describe("Project workflow progress parity (TopBarProjectsPopover & ProjectsWidget)", () => {
  it("renders lightweight step progress and current step name identically across popover and widget", () => {
    const projects: Project[] = [
      makeProject({ id: "p-long", name: "CoreApp" }),
      makeProject({ id: "p-fallback", name: "ApiService" }),
      makeProject({ id: "p-idle", name: "StaticDocs" }),
    ];

    const tenSteps = Array.from({ length: 10 }, (_, idx) =>
      makeStep("wf-long", idx, {
        name: idx === 0 ? "架构调研" : `阶段 ${idx + 1}`,
        kind: idx === 0 ? "research" : "implement",
      })
    );

    const wfPrimary = makeWorkflowRun({
      id: "wf-long",
      projectId: "p-long",
      goal: "十步重构迁移",
      status: "running",
      currentStepIndex: 0,
      updatedAt: 500,
      steps: tenSteps,
    });
    const wfSecondarySameProject = makeWorkflowRun({
      id: "wf-long-2",
      projectId: "p-long",
      goal: "配套文档更新",
      status: "paused",
      currentStepIndex: 0,
      updatedAt: 400,
    });
    const wfUnnamedStep = makeWorkflowRun({
      id: "wf-unnamed",
      projectId: "p-fallback",
      goal: "发版检查",
      status: "awaiting_gate",
      currentStepIndex: 1,
      updatedAt: 300,
      steps: [
        makeStep("wf-unnamed", 0, { name: "门禁", kind: "verify_gate", status: "passed" }),
        makeStep("wf-unnamed", 1, {
          name: "   ",
          kind: "release_checkpoint",
          status: "awaiting_gate",
          irreversible: true,
        }),
      ],
    });
    const wfCompleted = makeWorkflowRun({
      id: "wf-done",
      projectId: "p-idle",
      goal: "已完成旧流程",
      status: "completed",
      updatedAt: 900,
    });

    appStoreActions.setProjects(projects);
    appStoreActions.setWorkflowRuns([
      wfPrimary,
      wfSecondarySameProject,
      wfUnnamedStep,
      wfCompleted,
    ]);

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

    // TopBar capsule highlights highest-priority active workflow (awaiting_gate on ApiService: 2/2 发布闸门)
    expect(popoverHtml).toContain('data-testid="topbar-projects-workflow-pill"');
    expect(popoverHtml).toContain('data-workflow-progress="2/2"');
    expect(popoverHtml).toContain("+2");

    for (const html of [popoverHtml, widgetHtml]) {
      // p-long: 1/10 · 架构调研 (+1 secondary active workflow)
      expect(html).toContain('data-testid="project-workflow-badge-p-long"');
      expect(html).toContain('data-workflow-progress="1/10"');
      expect(html).toContain("1/10");
      expect(html).toContain("架构调研");
      expect(html).toContain("+1");
      expect(html).toContain(
        'title="活跃工作流（推进中）· 步骤 1/10：架构调研 · 十步重构迁移（另有 1 个活跃工作流）"'
      );

      // p-fallback: blank step name falls back to localized step kind ("发布闸门")
      expect(html).toContain('data-testid="project-workflow-badge-p-fallback"');
      expect(html).toContain("2/2");
      expect(html).toContain("发布闸门");

      // p-idle (completed workflow only): no badge rendered
      expect(html).not.toContain('data-testid="project-workflow-badge-p-idle"');
    }
  });

  it("omits workflow indicators when idle and renders localized en-US copy when active", () => {
    const projects = [makeProject({ id: "p1", name: "WebApp" })];
    appStoreActions.setProjects(projects);
    appStoreActions.setWorkflowRuns([]);

    const idleHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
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
    expect(idleHtml).not.toContain("topbar-projects-workflow-pill");
    expect(idleHtml).not.toContain("project-workflow-badge-");

    appStoreActions.setWorkflowRuns([
      makeWorkflowRun({
        id: "wf-en",
        projectId: "p1",
        goal: "Multi-PR rollout",
        status: "running",
        currentStepIndex: 1,
        steps: [
          makeStep("wf-en", 0, { name: "Spec", status: "passed" }),
          makeStep("wf-en", 1, { name: "PR 2: API", status: "running" }),
          makeStep("wf-en", 2, { name: "Verify", status: "pending" }),
        ],
      }),
    ]);

    const activeEnHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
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
    expect(activeEnHtml).toContain("2/3");
    expect(activeEnHtml).toContain("PR 2: API");
    expect(activeEnHtml).toContain(
      'title="Active workflow (Running) · Step 2/3: PR 2: API · Multi-PR rollout"'
    );
  });
});
