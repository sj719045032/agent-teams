import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { TaskChangesPanel } from "../components/TaskChangesPanel";
import { WorkDrawer } from "../components/WorkDrawer";
import { MultiWorkspaceChangesPanel } from "../components/work-drawer/MultiWorkspaceChangesPanel";
import {
  computeDeliverableGitCapabilities,
  computeTabOnMemberSwitch,
  deriveDeliverablesFromTasks,
  resolveDefaultTeamMemberId,
  resolveDefaultTeamTab,
} from "../components/work-drawer/types";
import teamBoardComposerSource from "../components/work-drawer/TeamBoardComposer.tsx?raw";
import teamWorkDrawerControllerSource from "../components/work-drawer/useTeamWorkDrawerController.ts?raw";
import type { DiffResult, Task, TeamDetail } from "../types";

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-1",
    projectId: overrides.projectId ?? "proj-1",
    projectName: overrides.projectName ?? "agent-teams",
    title: overrides.title ?? "Implement unified drawer",
    prompt: overrides.prompt ?? "Build unified drawer",
    status: overrides.status ?? "done",
    mode: overrides.mode ?? "auto",
    model: overrides.model ?? "",
    provider: overrides.provider ?? "agy",
    isolationType: overrides.isolationType ?? "worktree",
    workdir: overrides.workdir ?? "/tmp/wt-main",
    branchName: overrides.branchName ?? "feat/unified-drawer",
    baseBranch: overrides.baseBranch ?? "main",
    prUrl: overrides.prUrl ?? null,
    agyConversationId: overrides.agyConversationId ?? null,
    latestStepText: overrides.latestStepText ?? "done",
    finalSummary: overrides.finalSummary ?? "Implemented feature cleanly.",
    errorMessage: overrides.errorMessage ?? null,
    waitingReason: overrides.waitingReason ?? null,
    totalTokens: overrides.totalTokens ?? 0,
    diffFilesCount: overrides.diffFilesCount ?? 3,
    diffAdditions: overrides.diffAdditions ?? 120,
    diffDeletions: overrides.diffDeletions ?? 20,
    teamId: overrides.teamId ?? null,
    memberName: overrides.memberName ?? "",
    accessMode: overrides.accessMode ?? "read_write",
    mountedTaskIds: overrides.mountedTaskIds ?? [],
    lastActivityAt: overrides.lastActivityAt ?? 1_700_000_001_000,
    createdAt: overrides.createdAt ?? 1_700_000_000_000,
    updatedAt: overrides.updatedAt ?? 1_700_000_001_000,
  };
}

describe("TaskChangesPanel empty-diff branch visibility fix", () => {
  it("keeps branch header strip visible even when files list is empty", () => {
    const emptyDiff: DiffResult = {
      files: [],
      rawDiff: "",
      totalAdditions: 0,
      totalDeletions: 0,
      branch: "feat/clean-branch",
      isGitRepo: true,
      scope: "working",
      baseRef: "main",
    };

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskChangesPanel, {
          taskId: "t-empty",
          diff: emptyDiff,
          loading: false,
          workdir: "/tmp/wt-clean",
          baseBranch: "main",
          isolationType: "worktree",
        }),
      })
    );

    expect(html).toContain('data-testid="changes-header-strip"');
    expect(html).toContain('data-testid="changes-branch-badge"');
    expect(html).toContain("feat/clean-branch");
    expect(html).toContain("相对 main");
  });
});

describe("WorkspaceDeliverable derivation and Git capability resolution", () => {
  it("deduplicates single-repo write-review team and unlocks PR/Merge for shared reviewer view", () => {
    const coder = makeTask({
      id: "t-coder",
      teamId: "team-rw",
      memberName: "coder",
      isolationType: "worktree",
      workdir: "/tmp/wt-shared",
      branchName: "feat/shared-wt",
      diffFilesCount: 4,
      diffAdditions: 90,
      diffDeletions: 12,
    });
    const reviewer = makeTask({
      id: "t-reviewer",
      teamId: "team-rw",
      memberName: "reviewer",
      provider: "claude",
      isolationType: "shared",
      accessMode: "read_only",
      mountedTaskIds: ["t-coder"],
      workdir: "/tmp/wt-shared",
      branchName: "feat/shared-wt",
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
    });

    const deliverables = deriveDeliverablesFromTasks([coder, reviewer]);
    expect(deliverables).toHaveLength(1);
    expect(deliverables[0].ownerTaskId).toBe("t-coder");
    expect(deliverables[0].participants).toHaveLength(2);
    expect(deliverables[0].participants[0].access).toBe("owner_rw");
    expect(deliverables[0].participants[1].access).toBe("mounted_ro");

    const caps = computeDeliverableGitCapabilities(deliverables[0]);
    expect(caps.canCreatePr).toBe(true);
    expect(caps.canMerge).toBe(true);
    expect(caps.hasFeatureBranch).toBe(true);
  });

  it("groups cross-repo team into independent deliverables with mounted_ro reviewer on each", () => {
    const fe = makeTask({
      id: "t-fe",
      projectId: "p-fe",
      projectName: "frontend-app",
      teamId: "team-cross",
      memberName: "fe-dev",
      isolationType: "worktree",
      workdir: "/tmp/wt-fe",
      branchName: "feat/ui",
      diffAdditions: 80,
      diffDeletions: 15,
    });
    const be = makeTask({
      id: "t-be",
      projectId: "p-be",
      projectName: "backend-api",
      teamId: "team-cross",
      memberName: "be-dev",
      provider: "codex",
      isolationType: "worktree",
      workdir: "/tmp/wt-be",
      branchName: "feat/api",
      diffAdditions: 55,
      diffDeletions: 8,
    });
    const rev = makeTask({
      id: "t-rev",
      projectId: "p-fe",
      projectName: "frontend-app",
      teamId: "team-cross",
      memberName: "reviewer",
      provider: "claude",
      isolationType: "direct",
      accessMode: "read_only",
      mountedTaskIds: ["t-fe", "t-be"],
      workdir: "/tmp/repo-fe",
      branchName: null,
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
    });

    const deliverables = deriveDeliverablesFromTasks([fe, be, rev]);
    expect(deliverables).toHaveLength(2);
    expect(deliverables[0].ownerTaskId).toBe("t-fe");
    expect(deliverables[1].ownerTaskId).toBe("t-be");
    for (const d of deliverables) {
      expect(
        d.participants.some(
          (p) => p.taskId === "t-rev" && p.access === "mounted_ro"
        )
      ).toBe(true);
    }
  });
});

describe("Unified WorkDrawer rendering", () => {
  it("renders single-repo write-review team with RO badge, delivery bar, and member timeline without summary tab", () => {
    const coder = makeTask({
      id: "t-coder",
      teamId: "team-single",
      memberName: "coder",
      isolationType: "worktree",
      workdir: "/tmp/wt-single",
      branchName: "feat/single-rw",
    });
    const reviewer = makeTask({
      id: "t-rev",
      teamId: "team-single",
      memberName: "reviewer",
      provider: "claude",
      isolationType: "shared",
      accessMode: "read_only",
      mountedTaskIds: ["t-coder"],
      workdir: "/tmp/wt-single",
      branchName: "feat/single-rw",
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
    });

    const teamDetail: TeamDetail = {
      team: {
        id: "team-single",
        title: "统一抽屉写审小队",
        goal: "完成统一抽屉改造并审查",
        status: "completed",
        maxHandoffRounds: 8,
        handoffRoundsUsed: 2,
        conclusionMarkdown: "## 结论\n前后端改造已通过全部测试门禁。",
        conclusionSource: "explicit_board",
        conclusionAuthor: "reviewer",
        conclusionUpdatedAt: 1_700_000_005_000,
        createdAt: 1_700_000_000_000,
        updatedAt: 1_700_000_005_000,
      },
      members: [coder, reviewer],
      messages: [
        {
          seq: 1,
          teamId: "team-single",
          senderTaskId: "t-rev",
          senderName: "reviewer",
          mentions: [],
          content: "## 结论\n前后端改造已通过全部测试门禁。",
          artifactSummary: "",
          isConclusion: true,
          createdAt: 1_700_000_005_000,
        },
      ],
    };

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(WorkDrawer, {
          active: {
            kind: "team",
            teamId: "team-single",
            memberId: "t-rev",
          },
          tasks: [coder, reviewer],
          teams: [teamDetail],
          inspectedEvents: [],
          onClose: () => {},
          onRefreshEvents: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: async () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onDeleteTask: () => {},
          onQuoteTaskToMaster: () => {},
          onPostTeamMessage: async () => {},
          onDisbandTeam: async () => {},
        }),
      })
    );

    // Member switcher shows both members and RO badge on reviewer
    expect(html).toContain('data-testid="team-member-switcher-strip"');
    expect(html).toContain('data-testid="member-ro-badge-t-rev"');
    // Delivery bar is STILL visible & targets owner @coder even when @reviewer is selected!
    expect(html).toContain('data-testid="workspace-delivery-bar"');
    expect(html).toContain('data-testid="create-pr-btn-t-coder"');
    expect(html).toContain("feat/single-rw");
    // Summary/Conclusion tab is completely removed; member selection opens timeline by default
    expect(html).not.toContain('data-testid="work-drawer-tab-summary"');
    expect(html).not.toContain('data-testid="team-conclusion-panel"');
    expect(html).not.toContain("产出结论");
    expect(html).toContain('data-testid="work-drawer-tab-board"');
    expect(html).toContain('data-testid="work-drawer-tab-timeline"');
    expect(html).toContain('data-testid="work-drawer-tab-diff"');
    expect(html).toContain('data-testid="team-member-timeline-scroll-container"');

    // Opening team overview (without memberId) defaults to board and retains explicit conclusion badge on board message
    const boardHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(WorkDrawer, {
          active: {
            kind: "team",
            teamId: "team-single",
          },
          tasks: [coder, reviewer],
          teams: [teamDetail],
          inspectedEvents: [],
          onClose: () => {},
          onRefreshEvents: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: async () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onDeleteTask: () => {},
          onQuoteTaskToMaster: () => {},
          onPostTeamMessage: async () => {},
          onDisbandTeam: async () => {},
        }),
      })
    );
    expect(boardHtml).not.toContain('data-testid="work-drawer-tab-summary"');
    expect(boardHtml).toContain('data-testid="team-message-conclusion-badge"');
    expect(boardHtml).toContain("前后端改造已通过全部测试门禁。");
  });

  it("renders cross-repo multi-workspace summary strip and independent repo delivery cards", () => {
    const fe = makeTask({
      id: "t-fe",
      projectId: "p-fe",
      projectName: "frontend-app",
      teamId: "team-multi",
      memberName: "fe-dev",
      workdir: "/tmp/wt-fe",
      branchName: "feat/fe-ui",
      diffAdditions: 120,
      diffDeletions: 30,
    });
    const be = makeTask({
      id: "t-be",
      projectId: "p-be",
      projectName: "backend-api",
      teamId: "team-multi",
      memberName: "be-dev",
      workdir: "/tmp/wt-be",
      branchName: "feat/be-api",
      diffAdditions: 85,
      diffDeletions: 10,
    });
    const rev = makeTask({
      id: "t-rev",
      projectId: "p-fe",
      projectName: "frontend-app",
      teamId: "team-multi",
      memberName: "reviewer",
      isolationType: "direct",
      accessMode: "read_only",
      mountedTaskIds: ["t-fe", "t-be"],
      workdir: "/tmp/repo-fe",
      branchName: null,
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
    });
    const teamDetail: TeamDetail = {
      team: {
        id: "team-multi",
        title: "跨仓协作小队",
        goal: "前后端联动",
        status: "completed",
        maxHandoffRounds: 8,
        handoffRoundsUsed: 1,
        conclusionMarkdown: "自动汇总：双仓均已完成。",
        conclusionSource: "auto_synthesized",
        conclusionAuthor: "system",
        createdAt: 1_700_000_000_000,
        updatedAt: 1_700_000_001_000,
      },
      members: [fe, be, rev],
      messages: [],
    };

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(WorkDrawer, {
          active: { kind: "team", teamId: "team-multi", tab: "diff" },
          tasks: [fe, be, rev],
          teams: [teamDetail],
          inspectedEvents: [],
          onClose: () => {},
          onRefreshEvents: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: async () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onDeleteTask: () => {},
          onQuoteTaskToMaster: () => {},
          onPostTeamMessage: async () => {},
          onDisbandTeam: async () => {},
        }),
      })
    );

    // Compact multi-workspace pill strip + independent deliverable cards
    expect(html).toContain('data-testid="multi-workspace-summary-strip"');
    expect(html).toContain('data-testid="multi-ws-pill-t-fe"');
    expect(html).toContain('data-testid="multi-ws-pill-t-be"');
    expect(html).toContain('data-testid="multi-workspace-changes-panel"');
    expect(html).toContain('data-testid="workspace-deliverable-card-t-fe"');
    expect(html).toContain('data-testid="workspace-deliverable-card-t-be"');
    expect(html).toContain('data-testid="create-pr-btn-t-fe"');
    expect(html).toContain('data-testid="create-pr-btn-t-be"');
    expect(html).toContain('data-testid="card-atomic-merge-btn-t-fe"');
    expect(html).toContain('data-testid="card-atomic-merge-btn-t-be"');

    // Also verify MultiWorkspaceChangesPanel empty state
    const emptyMultiHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(MultiWorkspaceChangesPanel, {
          deliverables: [],
          onQuickMerge: async () => {},
          onRefreshDeliverables: () => {},
        }),
      })
    );
    expect(emptyMultiHtml).toContain("当前小队暂无可交付工作区。");
  });

  it("renders standalone task in WorkDrawer with timeline default and only timeline/diff tabs", () => {
    const task = makeTask({
      id: "t-standalone",
      status: "done",
      diffFilesCount: 2,
      diffAdditions: 42,
      diffDeletions: 7,
    });
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(WorkDrawer, {
          active: { kind: "task", taskId: "t-standalone" },
          tasks: [task],
          teams: [],
          inspectedEvents: [],
          onClose: () => {},
          onRefreshEvents: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: async () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onDeleteTask: () => {},
          onQuoteTaskToMaster: () => {},
          onPostTeamMessage: async () => {},
          onDisbandTeam: async () => {},
        }),
      })
    );
    expect(html).toContain('data-testid="task-drawer-tab-timeline"');
    expect(html).toContain('data-testid="task-drawer-tab-diff"');
    expect(html).toContain('data-testid="task-timeline-scroll-container"');
    expect(html).not.toContain('data-testid="task-summary-scroll-container"');
    expect(html).not.toContain("产出结论");
    expect(html).toContain("+42");
    expect(html).toContain("-7");
  });
});

describe("WorkDrawer navigation, IME guard, and member fallback regressions", () => {
  it("preserves user tab choices across member switches without hijacking (P1-3)", () => {
    // Switching members while inspecting `diff` MUST stay on `diff`
    expect(computeTabOnMemberSwitch("diff", "m-2")).toBe("diff");
    expect(computeTabOnMemberSwitch("diff", null)).toBe("diff");

    // Switching to a member from `board` navigates to `timeline`
    expect(computeTabOnMemberSwitch("board", "m-2")).toBe("timeline");

    // Clicking Overview from `timeline` or `swarm` returns to `board`
    expect(computeTabOnMemberSwitch("timeline", null)).toBe("board");
    expect(computeTabOnMemberSwitch("swarm", null)).toBe("board");
    expect(computeTabOnMemberSwitch("board", null)).toBe("board");

    // Default tab logic: explicit initialTab wins; memberId defaults to timeline; overview defaults to board
    expect(resolveDefaultTeamTab("diff", "m-1")).toBe("diff");
    expect(resolveDefaultTeamTab(undefined, "m-1")).toBe("timeline");
    expect(resolveDefaultTeamTab(undefined, null)).toBe("board");

    // Controller must only re-sync `tab` from `initialTab` when explicit `navSeq` or `teamId` changes
    expect(teamWorkDrawerControllerSource).toContain("lastNavKeyRef");
    expect(teamWorkDrawerControllerSource).toContain("deliverablesReqSeqRef");
  });

  it("aligns default team member fallback to prefer running member (P2-5)", () => {
    const doneMember = makeTask({ id: "m-done", status: "done" });
    const runningMember = makeTask({ id: "m-run", status: "running" });
    expect(resolveDefaultTeamMemberId([doneMember, runningMember])).toBe("m-run");
    expect(resolveDefaultTeamMemberId([doneMember])).toBe("m-done");
    expect(resolveDefaultTeamMemberId([])).toBeNull();
  });

  it("does not preventDefault on pass_to_ime in TeamBoardComposer (P1-4)", () => {
    expect(teamBoardComposerSource).toContain('if (decision === "pass_to_ime") return;');
    expect(teamBoardComposerSource).toContain('if (decision === "swallow_enter")');
    expect(teamBoardComposerSource).not.toContain('decision !== "allow_editor"');
  });

  it("enables PR and merge capabilities uniformly for main_branch deliverables", () => {
    const mainBranchTask = makeTask({
      id: "t-main-br",
      isolationType: "main_branch",
      workdir: "/tmp/repo-main",
      branchName: "feat/unified-main",
      baseBranch: "main",
      diffFilesCount: 2,
      diffAdditions: 15,
      diffDeletions: 4,
    });
    const [deliverable] = deriveDeliverablesFromTasks([mainBranchTask]);
    expect(deliverable.isolationType).toBe("main_branch");
    const caps = computeDeliverableGitCapabilities(deliverable, {
      gitCtx: {
        hasRemote: true,
        defaultBaseBranch: "main",
        targetBranches: ["main"],
        prState: null,
        branchMerged: false,
      },
    });
    expect(caps.canCreatePr).toBe(true);
    expect(caps.canMerge).toBe(true);
    expect(caps.canDirectPush).toBe(false);
  });
});
