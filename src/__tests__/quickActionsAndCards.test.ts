import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { ThemeProvider } from "../theme";
import {
  appStoreActions,
  AttentionApprovalKind,
  AttentionCategory,
  AttentionPrimaryAction,
  EMPTY_ATTENTION_INBOX,
} from "../store/appStore";
import {
  buildProjectQuickDispatches,
  resolveTaskCardCapabilities,
  resolveTeamCardCapabilities,
} from "../utils/cardQuickActions";
import {
  buildQuickActionGroups,
  flattenQuickActionGroups,
  shouldQuickActionsHandleEnterKey,
} from "../utils/quickActions";
import { QuickActionRow } from "../components/quick-actions/QuickActionRow";
import { InlineTaskCard } from "../components/InlineTaskCard";
import { TeamSummaryRow } from "../components/TeamSummaryRow";
import { ProjectsWidget } from "../components/widgets/ProjectsWidget";
import { TopBar } from "../components/TopBar";
import { QuickActionsPalette } from "../components/QuickActionsPalette";
import type {
  AttentionInboxSnapshot,
  Project,
  Task,
  TeamDetail,
  VerificationReceipt,
} from "../types";

const SAMPLE_PROJECT: Project = {
  id: "proj-1",
  name: "agent-teams",
  path: "/repo/agent-teams",
  description: "Baton multi-agent console",
  defaultMode: "auto",
  verifyCommand: "pnpm test",
  initScript: null,
  defaultInstructions: "",
  createdAt: 1_700_000_000_000,
};

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: "task-1",
    projectId: "proj-1",
    projectName: "agent-teams",
    title: "Implement quick actions",
    prompt: "do work",
    status: "done",
    mode: "auto",
    model: "",
    provider: "agy",
    isolationType: "worktree",
    workdir: "/tmp/wt-task-1",
    branchName: "feat/quick-actions",
    baseBranch: "main",
    prUrl: null,
    agyConversationId: null,
    latestStepText: "Done",
    latestStepKind: "step",
    finalSummary: "All checks passed",
    errorMessage: null,
    waitingReason: null,
    totalTokens: 0,
    diffFilesCount: 3,
    diffAdditions: 42,
    diffDeletions: 7,
    teamId: null,
    memberName: "",
    workflowRunId: null,
    workflowStepId: null,
    lastActivityAt: 1_700_000_000_000,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_000_000,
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
      createdAt: 1_700_000_000_000,
      updatedAt: 1_700_000_000_000,
    },
    members,
    messages: [],
  };
}

function makeReceipt(
  overrides: Partial<VerificationReceipt> = {}
): VerificationReceipt {
  return {
    id: "rec-1",
    taskId: "task-1",
    workdir: "/tmp/wt-task-1",
    headCommitSha: "deadbeef",
    command: "pnpm test",
    exitCode: 0,
    passed: true,
    worktreeTreeHash: "abc123",
    outputTail: "ok",
    durationMs: 1200,
    createdAt: 1_700_000_005_000,
    ...overrides,
  };
}

describe("cardQuickActions capability resolvers", () => {
  afterEach(() => {
    appStoreActions.resetStore();
  });

  it("computes task card capabilities across done/verified/PR/cleaned/archived states", () => {
    const doneWorktree = makeTask();
    const unverifiedCaps = resolveTaskCardCapabilities(doneWorktree, {
      project: SAMPLE_PROJECT,
      latestVerification: null,
    });
    expect(unverifiedCaps.hasDiff).toBe(true);
    expect(unverifiedCaps.canOpenIde).toBe(true);
    expect(unverifiedCaps.canRunVerify).toBe(true);
    expect(unverifiedCaps.canQuickMerge).toBe(true);
    expect(unverifiedCaps.canUnarchive).toBe(false);

    const verifiedCaps = resolveTaskCardCapabilities(doneWorktree, {
      project: SAMPLE_PROJECT,
      latestVerification: makeReceipt({ passed: true }),
    });
    expect(verifiedCaps.canRunVerify).toBe(false);
    expect(verifiedCaps.canQuickMerge).toBe(true);

    const prTask = makeTask({ prUrl: "https://github.com/org/repo/pull/42" });
    const prCaps = resolveTaskCardCapabilities(prTask, {
      project: SAMPLE_PROJECT,
      latestVerification: makeReceipt({ passed: true }),
    });
    expect(prCaps.canOpenPr).toBe(true);
    expect(prCaps.canQuickMerge).toBe(false);

    const archivedTask = makeTask({
      status: "archived",
      isolationType: "worktree_cleaned",
    });
    const archivedCaps = resolveTaskCardCapabilities(archivedTask, {
      project: SAMPLE_PROJECT,
    });
    expect(archivedCaps.canOpenIde).toBe(false);
    expect(archivedCaps.canRunVerify).toBe(false);
    expect(archivedCaps.canQuickMerge).toBe(false);
    expect(archivedCaps.canUnarchive).toBe(true);
  });

  it("computes team card capabilities including aggregated diff, primary diff member, and workdir", () => {
    const coder = makeTask({
      id: "m-coder",
      teamId: "team-1",
      memberName: "coder",
      status: "done",
      workdir: "/tmp/wt-team-1",
      diffFilesCount: 5,
      diffAdditions: 80,
      diffDeletions: 12,
    });
    const reviewer = makeTask({
      id: "m-reviewer",
      teamId: "team-1",
      memberName: "reviewer",
      status: "stopped",
      workdir: "/tmp/wt-team-1",
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
    });
    const pausedTeam = makeTeam("team-1", "paused", [coder, reviewer]);
    const caps = resolveTeamCardCapabilities(pausedTeam);
    expect(caps.running).toBe(false);
    expect(caps.canResume).toBe(true);
    expect(caps.hasTeamDiff).toBe(true);
    expect(caps.totalAdditions).toBe(80);
    expect(caps.totalDeletions).toBe(12);
    expect(caps.primaryDiffTaskId).toBe("m-coder");
    expect(caps.primaryWorkdir).toBe("/tmp/wt-team-1");
  });

  it("builds structured bilingual project quick dispatches without MCP tool leaks", () => {
    for (const locale of ["zh-CN", "en-US"] as const) {
      const presets = buildProjectQuickDispatches(SAMPLE_PROJECT, locale);
      expect(presets.map((p) => p.id)).toEqual(["team", "audit", "ship"]);
      for (const preset of presets) {
        expect(preset.prefill.skillId).toBeTruthy();
        expect(preset.prefill.mentions?.[0]?.id).toBe(SAMPLE_PROJECT.id);
        expect(preset.prefill.replaceInput).toBe(true);
        expect(preset.prefill.replaceProjectMentions).toBe(true);
        expect(preset.prefill.text).not.toContain("create_team");
        expect(preset.prefill.text).not.toContain("dispatch_task");
      }
    }
  });
});

describe("buildQuickActionGroups and Global Quick Actions Palette", () => {
  afterEach(() => {
    appStoreActions.resetStore();
  });

  const sampleAttentionInbox: AttentionInboxSnapshot = {
    counts: {
      pendingApprovals: 1,
      verificationExhausted: 0,
      readyForDelivery: 0,
      total: 1,
    },
    items: [
      {
        id: "approval:apr-1",
        category: AttentionCategory.PendingApproval,
        priority: 0,
        primaryAction: AttentionPrimaryAction.ResolveApproval,
        approvalId: "apr-1",
        approvalKind: AttentionApprovalKind.Approval,
        taskId: "task-wait",
        projectId: "proj-1",
        projectName: "agent-teams",
        title: "Run cargo test",
        summary: "cargo test --workspace",
        diffFilesCount: 0,
        diffAdditions: 0,
        diffDeletions: 0,
        verifyRetriesUsed: 0,
        maxAutoVerifyRetries: 2,
        hasVerifyCommand: true,
        canMergeLocally: false,
        canCreatePr: false,
        createdAt: 1_700_000_000_000,
        updatedAt: 1_700_000_000_000,
      },
    ],
  };

  it("groups attention, templates, workspace, standalone tasks, active teams, and projects accurately", () => {
    const standaloneDone = makeTask({
      id: "task-done",
      title: "Fix sidebar badge",
      status: "done",
      isolationType: "direct",
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
    });
    const standaloneArchived = makeTask({
      id: "task-arch",
      title: "Old archived task",
      status: "archived",
    });
    const teamMember = makeTask({
      id: "task-member",
      teamId: "team-active",
      memberName: "coder",
      status: "running",
    });
    const activeTeam = makeTeam("team-active", "active", [teamMember]);
    const disbandedTeam = makeTeam("team-old", "disbanded", []);

    const groups = buildQuickActionGroups({
      locale: "zh-CN",
      query: "",
      categoryFilter: "all",
      attentionInbox: sampleAttentionInbox,
      tasks: [standaloneDone, standaloneArchived, teamMember],
      teams: [activeTeam, disbandedTeam],
      projects: [SAMPLE_PROJECT],
      workflowRuns: [],
      pendingContinuations: [],
      pendingApprovals: [],
      verificationsByTask: {},
      hasMessages: true,
      isMasterWorking: true,
      compact: false,
      themeLabel: "深色",
    });

    expect(groups.map((g) => g.category)).toEqual([
      "attention",
      "templates",
      "workspace",
      "tasks",
      "teams",
      "projects",
    ]);

    // Excludes archived & team-member tasks from standalone tasks group
    const taskGroup = groups.find((g) => g.category === "tasks")!;
    expect(taskGroup.items.map((i) => i.id)).toEqual(["task:task-done"]);

    // Excludes disbanded teams from teams group
    const teamGroup = groups.find((g) => g.category === "teams")!;
    expect(teamGroup.items.map((i) => i.id)).toEqual(["team:team-active"]);

    // Marks Master-dependent workspace actions disabled while Master is working
    const wsFiltered = buildQuickActionGroups({
      locale: "zh-CN",
      query: "",
      categoryFilter: "workspace",
      attentionInbox: EMPTY_ATTENTION_INBOX,
      tasks: [standaloneDone],
      teams: [],
      projects: [SAMPLE_PROJECT],
      workflowRuns: [],
      pendingContinuations: [],
      pendingApprovals: [],
      verificationsByTask: {},
      hasMessages: true,
      isMasterWorking: true,
      compact: false,
      themeLabel: "深色",
    });
    const wsItems = flattenQuickActionGroups(wsFiltered);
    const statusAction = wsItems.find(
      (i) => i.kind === "workspace" && i.actionId === "run_status_check"
    );
    expect(statusAction?.kind === "workspace" && statusAction.disabled).toBe(
      true
    );
    const archiveAction = wsItems.find(
      (i) => i.kind === "workspace" && i.actionId === "archive_done_tasks"
    );
    expect(archiveAction).toBeTruthy();

    // Multi-token search filters across categories cleanly
    const searchGroups = buildQuickActionGroups({
      locale: "en-US",
      query: "sidebar",
      categoryFilter: "all",
      attentionInbox: EMPTY_ATTENTION_INBOX,
      tasks: [standaloneDone],
      teams: [],
      projects: [SAMPLE_PROJECT],
      workflowRuns: [],
      pendingContinuations: [],
      pendingApprovals: [],
      verificationsByTask: {},
      hasMessages: false,
      isMasterWorking: false,
      compact: false,
      themeLabel: "Dark",
    });
    expect(flattenQuickActionGroups(searchGroups).map((i) => i.id)).toEqual([
      "task:task-done",
    ]);
  });

  it("renders inline 1-click actions on InlineTaskCard, TeamSummaryRow, ProjectsWidget, TopBar, and QuickActionsPalette", () => {
    appStoreActions.setProjects([SAMPLE_PROJECT]);
    const doneTask = makeTask({ id: "t-done" });
    const archivedTask = makeTask({
      id: "t-arch",
      status: "archived",
      isolationType: "worktree_cleaned",
    });

    const inlineEnHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(
          React.Fragment,
          null,
          React.createElement(InlineTaskCard, {
            task: doneTask,
            onInspectTask: () => {},
            onStopTask: () => {},
            onResumeTask: () => {},
            onQuickApprove: () => {},
            onQuickMerge: () => {},
            onRunTaskVerification: () => {},
            onArchiveTask: () => {},
            onUnarchiveTask: () => {},
            onQuoteTaskToMaster: () => {},
          }),
          React.createElement(InlineTaskCard, {
            task: archivedTask,
            onInspectTask: () => {},
            onStopTask: () => {},
            onResumeTask: () => {},
            onQuickApprove: () => {},
            onArchiveTask: () => {},
            onUnarchiveTask: () => {},
            onQuoteTaskToMaster: () => {},
          })
        ),
      })
    );
    expect(inlineEnHtml).toContain("inline-verify-task-t-done");
    expect(inlineEnHtml).toContain("inline-merge-task-t-done");
    expect(inlineEnHtml).toContain("inline-ide-task-t-done");
    expect(inlineEnHtml).toContain("inline-unarchive-task-t-arch");
    expect(inlineEnHtml).not.toContain("看结论");
    expect(inlineEnHtml).not.toContain("已归档");

    const team = makeTeam("team-ui", "active", [
      makeTask({
        id: "m-1",
        teamId: "team-ui",
        memberName: "coder",
        diffAdditions: 15,
        diffDeletions: 2,
      }),
    ]);
    const teamHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TeamSummaryRow, {
          detail: team,
          density: "inline",
          onOpenTeamBoard: () => {},
          onInspectTask: () => {},
          onQuoteTeamToMaster: () => {},
        }),
      })
    );
    expect(teamHtml).toContain("team-diff-btn-team-ui");
    expect(teamHtml).toContain("team-ide-btn-team-ui");
    expect(teamHtml).toContain("team-quote-btn-team-ui");

    const projectsHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(ProjectsWidget, {
          card: { type: "projects" },
          ctx: {
            onInspectTask: () => {},
            onOpenTeamBoard: () => {},
            onDisbandTeam: () => {},
            onStopTask: () => {},
            onResumeTask: () => {},
            onQuickApprove: () => {},
            onQuickMerge: () => {},
            onArchiveTask: () => {},
            onArchiveAllDone: () => {},
            onQuoteTaskToMaster: () => {},
            onQuoteProjectToMaster: () => {},
            onApplyComposerPrefill: () => {},
            onDeleteProject: () => {},
            onPromptMaster: () => {},
            onRegisterRepo: async () => {},
          },
        }),
      })
    );
    expect(projectsHtml).toContain("project-quick-dispatch-proj-1");
    expect(projectsHtml).toContain("project-terminal-btn-proj-1");

    const topBarHtml = renderToStaticMarkup(
      React.createElement(ThemeProvider, {
        children: React.createElement(I18nProvider, {
          initialLocale: "zh-CN",
          children: React.createElement(TopBar, {
            tasks: [doneTask],
            projects: [SAMPLE_PROJECT],
            teams: [team],
            runningCount: 0,
            attentionCount: 0,
            onOpenQuickActions: () => {},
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
          }),
        }),
      })
    );
    expect(topBarHtml).toContain("topbar-quick-actions-trigger");
    expect(topBarHtml).toContain("⌘K");

    const paletteClosedHtml = renderToStaticMarkup(
      React.createElement(ThemeProvider, {
        children: React.createElement(I18nProvider, {
          initialLocale: "zh-CN",
          children: React.createElement(QuickActionsPalette, {
            open: false,
            onClose: () => {},
            attentionInbox: sampleAttentionInbox,
            tasks: [doneTask],
            teams: [team],
            projects: [SAMPLE_PROJECT],
            pendingApprovals: [],
            hasMessages: true,
            compact: false,
            onOpenAttentionInbox: () => {},
            onInspectTask: () => {},
            onOpenTeamBoard: () => {},
            onResolveApproval: async () => {},
            onRunTaskVerification: async () => {},
            onStopTask: () => {},
            onResumeTask: () => {},
            onQuickApprove: () => {},
            onArchiveAllDone: () => {},
            onResumeTeam: () => {},
            onDisbandCompletedTeams: () => {},
            onQuoteTaskToMaster: () => {},
            onQuoteTeamToMaster: () => {},
            onQuoteProjectToMaster: () => {},
            onConfigureProject: () => {},
            onApplyComposerPrefill: () => {},
            onSendMaster: async () => {},
            onPromptMaster: () => {},
            onPickFolder: async () => {},
            onResetMaster: async () => {},
            onToggleCompact: () => {},
            onOpenSettings: () => {},
            onOpenOnboarding: () => {},
          }),
        }),
      })
    );
    expect(paletteClosedHtml).toBe("");

    const paletteOpenHtml = renderToStaticMarkup(
      React.createElement(ThemeProvider, {
        children: React.createElement(I18nProvider, {
          initialLocale: "zh-CN",
          children: React.createElement(QuickActionsPalette, {
            open: true,
            onClose: () => {},
            attentionInbox: sampleAttentionInbox,
            tasks: [doneTask],
            teams: [team],
            projects: [SAMPLE_PROJECT],
            pendingApprovals: [],
            hasMessages: true,
            compact: false,
            onOpenAttentionInbox: () => {},
            onInspectTask: () => {},
            onOpenTeamBoard: () => {},
            onResolveApproval: async () => {},
            onRunTaskVerification: async () => {},
            onStopTask: () => {},
            onResumeTask: () => {},
            onQuickApprove: () => {},
            onArchiveAllDone: () => {},
            onResumeTeam: () => {},
            onDisbandCompletedTeams: () => {},
            onQuoteTaskToMaster: () => {},
            onQuoteTeamToMaster: () => {},
            onQuoteProjectToMaster: () => {},
            onConfigureProject: () => {},
            onApplyComposerPrefill: () => {},
            onSendMaster: async () => {},
            onPromptMaster: () => {},
            onPickFolder: async () => {},
            onResetMaster: async () => {},
            onToggleCompact: () => {},
            onOpenSettings: () => {},
            onOpenOnboarding: () => {},
          }),
        }),
      })
    );
    expect(paletteOpenHtml).toContain("quick-actions-palette");
    expect(paletteOpenHtml).toContain("z-[80]");
    expect(paletteOpenHtml).toContain("quick-actions-search-input");
    expect(paletteOpenHtml).toContain("quick-actions-tab-templates");
    expect(paletteOpenHtml).toContain("quick-action-row-attention:approval:apr-1");
    expect(paletteOpenHtml).toContain("quick-action-row-task:t-done");
    expect(paletteOpenHtml).toContain("quick-action-row-team:team-ui");
    expect(paletteOpenHtml).toContain("quick-action-row-project:proj-1");
  });

  it("guards Enter key handling against IME composition and focused buttons/links, and renders 2-step reset confirmation", () => {
    // IME composition must never be intercepted
    expect(
      shouldQuickActionsHandleEnterKey({
        isComposing: true,
        activeElementTagName: "INPUT",
        activeElementIsSearchInput: true,
      })
    ).toBe(false);
    expect(
      shouldQuickActionsHandleEnterKey({
        isComposing: false,
        keyCode: 229,
        activeElementTagName: "INPUT",
        activeElementIsSearchInput: true,
      })
    ).toBe(false);

    // Search input Enter runs the active row
    expect(
      shouldQuickActionsHandleEnterKey({
        isComposing: false,
        activeElementTagName: "INPUT",
        activeElementIsSearchInput: true,
      })
    ).toBe(true);

    // Focused BUTTON / A must pass through to native activation
    expect(
      shouldQuickActionsHandleEnterKey({
        isComposing: false,
        activeElementTagName: "BUTTON",
        activeElementIsSearchInput: false,
      })
    ).toBe(false);
    expect(
      shouldQuickActionsHandleEnterKey({
        isComposing: false,
        activeElementTagName: "A",
        activeElementIsSearchInput: false,
      })
    ).toBe(false);

    // Inline 2-step confirmation UI for new_master_session
    const resetEntry = {
      kind: "workspace" as const,
      id: "ws:new_master_session",
      category: "workspace" as const,
      actionId: "new_master_session" as const,
      title: "归档当前对话并开启新会话",
      subtitle: "当前对话自动归档沉淀",
      keywords: ["reset"],
    };
    const rowCallbacks = {
      runAndClose: () => {},
      applyTemplateAction: () => {},
      onOpenAttentionInbox: () => {},
      onInspectTask: () => {},
      onOpenTeamBoard: () => {},
      onResolveApproval: async () => {},
      onRunTaskVerification: async () => {},
      onStopTask: () => {},
      onResumeTask: () => {},
      onQuickApprove: () => {},
      onResumeTeam: () => {},
      onQuoteTaskToMaster: () => {},
      onQuoteTeamToMaster: () => {},
      onConfigureProject: () => {},
    };

    const idleRowHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(QuickActionRow, {
          entry: resetEntry,
          active: true,
          compact: false,
          confirmingReset: false,
          onHover: () => {},
          onExecute: () => {},
          callbacks: rowCallbacks,
        }),
      })
    );
    expect(idleRowHtml).not.toContain("quick-action-confirm-reset");

    const confirmRowHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(QuickActionRow, {
          entry: resetEntry,
          active: true,
          compact: false,
          confirmingReset: true,
          onConfirmReset: () => {},
          onCancelConfirmReset: () => {},
          onHover: () => {},
          onExecute: () => {},
          callbacks: rowCallbacks,
        }),
      })
    );
    expect(confirmRowHtml).toContain("quick-action-confirm-reset");
    expect(confirmRowHtml).toContain("quick-action-cancel-reset");
  });
});
