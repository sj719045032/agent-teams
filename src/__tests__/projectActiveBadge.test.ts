import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { appStoreActions } from "../store/appStore";
import { TopBarProjectsPopover } from "../components/topbar/TopBarProjectsPopover";
import { ProjectsWidget } from "../components/widgets/ProjectsWidget";
import type { WidgetContext } from "../components/widgets/WidgetRegistry";
import type { Project, Task, TeamDetail } from "../types";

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
  status: TeamDetail["team"]["status"],
  members: Task[]
): TeamDetail {
  return {
    team: {
      id,
      title: `Team ${id}`,
      goal: "Ship feature",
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

describe("Project active work badge parity (TopBarProjectsPopover & ProjectsWidget)", () => {
  it("counts active collaborative teams and standalone tasks identically across popover and widget", () => {
    const projects: Project[] = [
      makeProject({ id: "p-team-only", name: "RepoTeamOnly" }),
      makeProject({ id: "p-mixed", name: "RepoMixed" }),
      makeProject({ id: "p-idle", name: "RepoIdle" }),
    ];

    const teamOnlyCoder = makeTask({
      id: "m-team-only-coder",
      projectId: "p-team-only",
      projectName: "RepoTeamOnly",
      status: "running",
      teamId: "tm-1",
      memberName: "coder",
    });
    const teamOnlyReviewer = makeTask({
      id: "m-team-only-reviewer",
      projectId: "p-team-only",
      projectName: "RepoTeamOnly",
      status: "standby",
      teamId: "tm-1",
      memberName: "reviewer",
    });

    const mixedSolo = makeTask({
      id: "solo-mixed",
      projectId: "p-mixed",
      projectName: "RepoMixed",
      status: "queued",
      teamId: null,
    });
    const mixedTeamMemberA = makeTask({
      id: "m-mixed-a",
      projectId: "p-mixed",
      projectName: "RepoMixed",
      status: "running",
      teamId: "tm-2",
      memberName: "coder-1",
    });
    const mixedTeamMemberB = makeTask({
      id: "m-mixed-b",
      projectId: "p-mixed",
      projectName: "RepoMixed",
      status: "running",
      teamId: "tm-2",
      memberName: "coder-2",
    });

    const disbandedStaleMember = makeTask({
      id: "m-disbanded",
      projectId: "p-idle",
      projectName: "RepoIdle",
      status: "running",
      teamId: "tm-disbanded",
      memberName: "old-coder",
    });
    const idleDoneSolo = makeTask({
      id: "solo-idle-done",
      projectId: "p-idle",
      projectName: "RepoIdle",
      status: "done",
      teamId: null,
    });

    const tasks = [
      teamOnlyCoder,
      teamOnlyReviewer,
      mixedSolo,
      mixedTeamMemberA,
      mixedTeamMemberB,
      disbandedStaleMember,
      idleDoneSolo,
    ];
    const teams = [
      makeTeam("tm-1", "active", [teamOnlyCoder, teamOnlyReviewer]),
      makeTeam("tm-2", "active", [mixedTeamMemberA, mixedTeamMemberB]),
      makeTeam("tm-disbanded", "disbanded", [disbandedStaleMember]),
    ];

    // 1. Render TopBarProjectsPopover (open)
    const popoverHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBarProjectsPopover, {
          projects,
          tasks,
          teams,
          isOpen: true,
          onToggle: () => {},
          onClose: () => {},
          onQuoteProjectToMaster: () => {},
          onDeleteProject: () => {},
          onPromptMaster: () => {},
        }),
      })
    );

    // 2. Render ProjectsWidget from appStore
    appStoreActions.setProjects(projects);
    appStoreActions.setTasks(tasks);
    appStoreActions.setTeams(teams);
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
      // RepoTeamOnly: 1 active team (0 standalone) -> "1 活跃"
      expect(html).toContain('title="1 个活跃协作小队"');
      expect(html).toContain('data-active-tasks="0" data-active-teams="1"');
      expect(html).toContain("1 活跃");

      // RepoMixed: 1 queued standalone + 1 active team (2 parallel members deduplicated) -> "2 活跃"
      expect(html).toContain('title="1 个独立任务 · 1 个协作小队"');
      expect(html).toContain('data-active-tasks="1" data-active-teams="1"');
      expect(html).toContain("2 活跃");

      // RepoIdle (disbanded team + done solo): no badge rendered (exactly 2 badges total)
      expect(html.match(/data-active-tasks=/g)).toHaveLength(2);
    }
  });

  it("renders localized English active badges and breakdown tooltips", () => {
    const projects = [makeProject({ id: "p1", name: "WebApp" })];
    const teamMember = makeTask({
      id: "m1",
      projectId: "p1",
      projectName: "WebApp",
      status: "running",
      teamId: "tm-en",
      memberName: "coder",
    });
    const teams = [makeTeam("tm-en", "active", [teamMember])];

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(TopBarProjectsPopover, {
          projects,
          tasks: [teamMember],
          teams,
          isOpen: true,
          onToggle: () => {},
          onClose: () => {},
          onQuoteProjectToMaster: () => {},
          onDeleteProject: () => {},
          onPromptMaster: () => {},
        }),
      })
    );

    expect(html).toContain("1 active");
    expect(html).toContain('title="1 active teams"');
  });
});
