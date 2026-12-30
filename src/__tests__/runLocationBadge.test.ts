import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  BUILTIN_WORKSPACE_PROJECT_ID,
  appStoreActions,
} from "../store/appStore";
import {
  formatCompactWorkdir,
  resolveTaskRunLocation,
  summarizeTeamRunLocations,
} from "../components/RunLocationBadge";
import { InlineTaskCard } from "../components/InlineTaskCard";
import { TeamBoardDrawer } from "../components/TeamBoardDrawer";
import { TeamSummaryRow } from "../components/TeamSummaryRow";
import { TaskArtifactDrawer } from "../components/TaskArtifactDrawer";
import type { Project, Task, TeamDetail } from "../types";

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-loc-1",
    projectId: overrides.projectId ?? "proj-1",
    projectName: overrides.projectName ?? "agent-teams",
    title: overrides.title ?? "Improve location badge",
    prompt: overrides.prompt ?? "Add badge",
    status: overrides.status ?? "done",
    mode: overrides.mode ?? "auto",
    model: overrides.model ?? "",
    provider: overrides.provider ?? "agy",
    isolationType: overrides.isolationType ?? "worktree",
    workdir:
      overrides.workdir ??
      "/Users/alice/.baton/worktrees/agent-teams/abcd1234",
    branchName:
      overrides.branchName !== undefined ? overrides.branchName : "feat/badge",
    baseBranch:
      overrides.baseBranch !== undefined ? overrides.baseBranch : "main",
    agyConversationId: overrides.agyConversationId ?? null,
    latestStepText: overrides.latestStepText ?? "",
    finalSummary: overrides.finalSummary ?? "Done",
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

function makeProject(overrides: Partial<Project> = {}): Project {
  return {
    id: overrides.id ?? "proj-1",
    name: overrides.name ?? "agent-teams",
    path: overrides.path ?? "/Users/alice/workspace/agent-teams",
    description: overrides.description ?? "",
    defaultMode: overrides.defaultMode ?? "auto",
    initScript: overrides.initScript ?? null,
    defaultInstructions: overrides.defaultInstructions ?? "",
    kind: overrides.kind ?? "user",
    createdAt: overrides.createdAt ?? 1_700_000_000_000,
  };
}

afterEach(() => {
  appStoreActions.resetStore();
});

describe("RunLocationBadge pure helpers", () => {
  it("classifies direct, worktree, and built-in workspace tasks accurately", () => {
    const directGit = resolveTaskRunLocation(
      makeTask({
        isolationType: "direct",
        workdir: "/Users/alice/workspace/agent-teams",
        branchName: "main",
        baseBranch: "main",
      })
    );
    expect(directGit).toMatchObject({
      kind: "direct",
      isShared: false,
      branch: "main",
    });

    const directFallbackBase = resolveTaskRunLocation(
      makeTask({
        isolationType: "direct",
        workdir: "/Users/alice/workspace/agent-teams",
        branchName: null,
        baseBranch: "develop",
      })
    );
    expect(directFallbackBase).toMatchObject({
      kind: "direct",
      branch: "develop",
    });

    const worktreeTask = resolveTaskRunLocation(
      makeTask({
        isolationType: "worktree",
        workdir: "/Users/alice/.baton/worktrees/agent-teams/abcd1234",
        branchName: "feat/ui-badge",
        baseBranch: "main",
      })
    );
    expect(worktreeTask).toMatchObject({
      kind: "worktree",
      isShared: false,
      branch: "feat/ui-badge",
    });

    const worktreeNoBranch = resolveTaskRunLocation(
      makeTask({
        isolationType: "worktree",
        branchName: null,
        baseBranch: "main",
      })
    );
    expect(worktreeNoBranch).toMatchObject({
      kind: "worktree",
      branch: null,
    });

    const workspaceTask = resolveTaskRunLocation(
      makeTask({
        projectId: BUILTIN_WORKSPACE_PROJECT_ID,
        isolationType: "direct",
        workdir: "/Users/alice/.baton/workspace/task-1",
        branchName: null,
        baseBranch: null,
      })
    );
    expect(workspaceTask).toMatchObject({
      kind: "workspace",
      isShared: false,
      branch: null,
    });
  });

  it("disambiguates shared workdirs via projectPath and peerTasks", () => {
    const ownerWorktree = makeTask({
      id: "coder",
      isolationType: "worktree",
      workdir: "/Users/alice/.baton/worktrees/agent-teams/wt-1",
      branchName: "feat/team",
      baseBranch: "main",
    });
    const sharedReviewer = makeTask({
      id: "reviewer",
      isolationType: "shared",
      workdir: "/Users/alice/.baton/worktrees/agent-teams/wt-1",
      branchName: "feat/team",
      baseBranch: "main",
    });

    expect(
      resolveTaskRunLocation(sharedReviewer, {
        projectPath: "/Users/alice/workspace/agent-teams",
      })
    ).toMatchObject({
      kind: "worktree",
      isShared: true,
      branch: "feat/team",
    });

    expect(
      resolveTaskRunLocation(sharedReviewer, {
        peerTasks: [ownerWorktree, sharedReviewer],
      })
    ).toMatchObject({
      kind: "worktree",
      isShared: true,
      branch: "feat/team",
    });

    const sharedDirect = makeTask({
      id: "reviewer-direct",
      isolationType: "shared",
      workdir: "/Users/alice/workspace/agent-teams",
      branchName: "main",
      baseBranch: "main",
    });
    expect(
      resolveTaskRunLocation(sharedDirect, {
        projectPath: "/Users/alice/workspace/agent-teams/",
      })
    ).toMatchObject({
      kind: "direct",
      isShared: true,
      branch: "main",
    });
  });

  it("formats compact home-relative workdirs without mutating non-home paths", () => {
    expect(
      formatCompactWorkdir("/Users/alice/.baton/worktrees/agent-teams/a1b2")
    ).toBe("~/.baton/worktrees/agent-teams/a1b2");
    expect(formatCompactWorkdir("/home/bob/code/repo")).toBe("~/code/repo");
    expect(formatCompactWorkdir("/tmp/custom-dir")).toBe("/tmp/custom-dir");
  });

  it("deduplicates shared-worktree team members and preserves distinct cross-repo locations", () => {
    const coder = makeTask({
      id: "m1",
      memberName: "coder",
      isolationType: "worktree",
      workdir: "/Users/alice/.baton/worktrees/agent-teams/wt-1",
      branchName: "feat/shared",
      baseBranch: "main",
    });
    const reviewer = makeTask({
      id: "m2",
      memberName: "reviewer",
      isolationType: "shared",
      workdir: "/Users/alice/.baton/worktrees/agent-teams/wt-1",
      branchName: "feat/shared",
      baseBranch: "main",
    });
    const backend = makeTask({
      id: "m3",
      projectId: "proj-2",
      projectName: "api-server",
      memberName: "backend",
      isolationType: "direct",
      workdir: "/Users/alice/workspace/api-server",
      branchName: "main",
      baseBranch: "main",
    });

    const groups = summarizeTeamRunLocations([reviewer, coder, backend]);
    expect(groups).toHaveLength(2);
    expect(groups[0]).toMatchObject({
      memberNames: ["@reviewer", "@coder"],
      representativeTask: coder,
    });
    expect(groups[0].location).toMatchObject({
      kind: "worktree",
      isShared: false,
      branch: "feat/shared",
    });
    expect(groups[1]).toMatchObject({
      memberNames: ["@backend"],
      representativeTask: backend,
    });
    expect(groups[1].location).toMatchObject({
      kind: "direct",
      branch: "main",
    });
  });
});

describe("RunLocationBadge UI integration", () => {
  it("renders direct and worktree badges with workdir tooltips in InlineTaskCard", () => {
    const directTask = makeTask({
      id: "t-direct",
      isolationType: "direct",
      workdir: "/Users/alice/workspace/agent-teams",
      branchName: "main",
      baseBranch: "main",
    });
    const worktreeTask = makeTask({
      id: "t-wt",
      isolationType: "worktree",
      workdir: "/Users/alice/.baton/worktrees/agent-teams/99887766",
      branchName: "feat/run-location",
      baseBranch: "main",
    });

    const noop = () => {};
    const htmlDirect = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(InlineTaskCard, {
          task: directTask,
          onInspectTask: noop,
          onStopTask: noop,
          onResumeTask: noop,
          onQuickApprove: noop,
          onArchiveTask: noop,
          onQuoteTaskToMaster: noop,
        }),
      })
    );
    expect(htmlDirect).toContain('data-run-location="direct"');
    expect(htmlDirect).toContain("主目录");
    expect(htmlDirect).toContain("main");
    expect(htmlDirect).toContain("/Users/alice/workspace/agent-teams");

    const htmlWorktree = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(InlineTaskCard, {
          task: worktreeTask,
          onInspectTask: noop,
          onStopTask: noop,
          onResumeTask: noop,
          onQuickApprove: noop,
          onArchiveTask: noop,
          onQuoteTaskToMaster: noop,
        }),
      })
    );
    expect(htmlWorktree).toContain('data-run-location="worktree"');
    expect(htmlWorktree).toContain("Worktree");
    expect(htmlWorktree).toContain("feat/run-location");
    expect(htmlWorktree).toContain(
      "/Users/alice/.baton/worktrees/agent-teams/99887766"
    );
  });

  it("renders location badges and workdir path subtitles for each member row in TeamBoardDrawer and TeamSummaryRow", () => {
    appStoreActions.setProjects([makeProject()]);
    const coder = makeTask({
      id: "tm-coder",
      teamId: "team-1",
      memberName: "coder",
      isolationType: "worktree",
      workdir: "/Users/alice/.baton/worktrees/agent-teams/wt-team",
      branchName: "feat/team-loc",
      baseBranch: "main",
    });
    const reviewer = makeTask({
      id: "tm-reviewer",
      teamId: "team-1",
      memberName: "reviewer",
      isolationType: "shared",
      mode: "auto",
      workdir: "/Users/alice/.baton/worktrees/agent-teams/wt-team",
      branchName: "feat/team-loc",
      baseBranch: "main",
    });
    const docs = makeTask({
      id: "tm-docs",
      teamId: "team-1",
      memberName: "docs",
      isolationType: "direct",
      workdir: "/Users/alice/workspace/agent-teams",
      branchName: "main",
      baseBranch: "main",
    });

    const teamDetail: TeamDetail = {
      team: {
        id: "team-1",
        title: "Location Visibility Team",
        goal: "Verify run location display",
        status: "active",
        maxHandoffRounds: 6,
        handoffRoundsUsed: 1,
        createdAt: 1_700_000_000_000,
        updatedAt: 1_700_000_001_000,
      },
      members: [coder, reviewer, docs],
      messages: [],
    };

    const drawerHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TeamBoardDrawer, {
          teams: [teamDetail],
          activeTeamId: "team-1",
          onSelectTeam: () => {},
          onClose: () => {},
          onInspectTask: () => {},
          onPostMessage: async () => {},
          onDisbandTeam: async () => {},
        }),
      })
    );
    expect(drawerHtml).toContain('data-testid="team-member-row"');
    expect(drawerHtml).toContain('data-run-location="worktree"');
    expect(drawerHtml).toContain('data-run-location="direct"');
    expect(drawerHtml).toContain("feat/team-loc");
    expect(drawerHtml).toContain("~/.baton/worktrees/agent-teams/wt-team");
    expect(drawerHtml).toContain("~/workspace/agent-teams");

    const summaryHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(TeamSummaryRow, {
          detail: teamDetail,
          density: "inline",
          onOpenTeamBoard: () => {},
        }),
      })
    );
    expect(summaryHtml).toContain("Worktree");
    expect(summaryHtml).toContain("feat/team-loc");
    expect(summaryHtml).toContain("Main Dir");
    expect(summaryHtml).toContain("main");
  });

  it("renders prominent run location badge and workdir subtitle in TaskArtifactDrawer header for both direct and worktree tasks", () => {
    const directTask = makeTask({
      id: "drawer-direct",
      isolationType: "direct",
      workdir: "/Users/alice/workspace/agent-teams",
      branchName: "main",
      baseBranch: "main",
    });

    const noop = () => {};
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskArtifactDrawer, {
          task: directTask,
          events: [],
          onClose: noop,
          onRefreshEvents: noop,
          onStopTask: noop,
          onResumeTask: noop,
          onQuickApprove: noop,
          onQuickMerge: noop,
          onArchiveTask: noop,
          onUnarchiveTask: noop,
          onDeleteTask: noop,
          onQuoteToMaster: noop,
        }),
      })
    );
    expect(html).toContain('data-run-location="direct"');
    expect(html).toContain("主目录");
    expect(html).toContain('data-testid="drawer-header-workdir"');
    expect(html).toContain("~/workspace/agent-teams");
    expect(html).toContain('title="/Users/alice/workspace/agent-teams"');
  });

  it("resolves unified main_branch tasks and their shared peers accurately", () => {
    const mainBranchTask = makeTask({
      id: "main-br-1",
      isolationType: "main_branch",
      workdir: "/Users/alice/workspace/agent-teams",
      branchName: "feat/unified-ws",
      baseBranch: "main",
    });
    expect(resolveTaskRunLocation(mainBranchTask)).toMatchObject({
      kind: "direct",
      isShared: false,
      branch: "feat/unified-ws",
      baseBranch: "main",
    });

    const sharedOnMain = makeTask({
      id: "shared-main-1",
      isolationType: "shared",
      workdir: "/Users/alice/workspace/agent-teams",
      branchName: "feat/unified-ws",
      baseBranch: "main",
    });
    expect(
      resolveTaskRunLocation(sharedOnMain, {
        peerTasks: [mainBranchTask, sharedOnMain],
      })
    ).toMatchObject({
      kind: "direct",
      isShared: true,
      branch: "feat/unified-ws",
    });
  });
});
