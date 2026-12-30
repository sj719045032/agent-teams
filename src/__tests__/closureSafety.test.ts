import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { zhCN } from "../i18n/locales/zh-CN";
import { enUS } from "../i18n/locales/en-US";
import { appStoreActions } from "../store/appStore";
import {
  assessTaskArchiveSafety,
  assessTeamDisbandSafety,
  getTaskClosureDisplayBadge,
  getTeamClosureDisplayBadge,
  partitionBatchArchiveCandidates,
  partitionBatchDisbandTeams,
} from "../utils/closureSafety";
import { TopBarTasksPopover } from "../components/topbar/TopBarTasksPopover";
import { TopBarTeamsPopover } from "../components/topbar/TopBarTeamsPopover";
import { InlineTaskCard } from "../components/InlineTaskCard";
import type {
  PendingApproval,
  PendingContinuation,
  Task,
  TeamDetail,
  WorkflowRun,
} from "../types";

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: "task-1",
    projectId: "proj-1",
    projectName: "agent-teams",
    title: "Implement safe archiving",
    prompt: "do work",
    status: "done",
    mode: "auto",
    model: "",
    provider: "agy",
    isolationType: "direct",
    workdir: "/repo",
    branchName: null,
    baseBranch: "main",
    prUrl: null,
    agyConversationId: null,
    latestStepText: "Done",
    latestStepKind: "step",
    finalSummary: "Completed",
    errorMessage: null,
    waitingReason: null,
    totalTokens: 0,
    diffFilesCount: 0,
    diffAdditions: 0,
    diffDeletions: 0,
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

function makeWorkflowRun(overrides: Partial<WorkflowRun> = {}): WorkflowRun {
  return {
    id: "wf-1",
    projectId: "proj-1",
    sessionId: null,
    goal: "End-to-end release",
    autonomyLevel: "milestone",
    status: "running",
    currentStepIndex: 0,
    maxHops: 5,
    hopsUsed: 0,
    checkpointPolicy: "milestone",
    runbookId: null,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_000_000,
    steps: [
      {
        id: "step-1",
        workflowRunId: "wf-1",
        stepIndex: 0,
        name: "Implement",
        kind: "implement",
        status: "running",
        linkedTaskId: "task-wf",
        linkedTeamId: null,
        verificationReceiptId: null,
        onFailure: "pause",
        retriesUsed: 0,
        maxRetries: 2,
        command: null,
        irreversible: false,
        summary: null,
        createdAt: 1_700_000_000_000,
        updatedAt: 1_700_000_000_000,
      },
    ],
    ...overrides,
  };
}

function makeTeamDetail(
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
      maxHandoffRounds: 6,
      handoffRoundsUsed: 2,
      createdAt: 1_700_000_000_000,
      updatedAt: 1_700_000_000_000,
    },
    members,
    messages: [],
  };
}

afterEach(() => {
  appStoreActions.resetStore();
});

describe("Orthogonal closure model & task/team safe archive/disband preflight", () => {
  it("distinguishes TaskStatus::Done execution convergence from orthogonal business closure stages", () => {
    const activeWf = makeWorkflowRun({ id: "wf-active", status: "awaiting_gate" });
    const completedWf = makeWorkflowRun({
      id: "wf-done",
      status: "completed",
      steps: [
        {
          ...makeWorkflowRun().steps[0],
          workflowRunId: "wf-done",
          linkedTaskId: "task-wf-done",
        },
      ],
    });
    const continuations: PendingContinuation[] = [
      {
        id: "cont-1",
        sessionId: "s-1",
        triggerIds: ["task-cont"],
        goal: "Run verification and merge",
        backlogItemId: null,
        createdAt: 1,
        updatedAt: 1,
      },
    ];
    const approvals: PendingApproval[] = [
      {
        approvalId: "appr-1",
        taskId: "task-waiting",
        taskTitle: "Waiting",
        projectName: "agent-teams",
        provider: "agy",
        toolName: "shell",
        kind: "command",
        title: "Shell command",
        detail: "needs approval",
        createdAt: 1,
      },
    ];
    const ctx = {
      workflowRuns: [activeWf, completedWf],
      pendingContinuations: continuations,
      pendingApprovals: approvals,
    };

    // Settled research task -> closed & safe
    const clean = assessTaskArchiveSafety(makeTask({ id: "task-clean" }), ctx);
    expect(clean.status).toBe("done");
    expect(clean.closureStage).toBe("closed");
    expect(clean.riskLevel).toBe("safe");
    expect(clean.safeForBatchArchive).toBe(true);
    expect(getTaskClosureDisplayBadge(clean)).toBeNull();

    // Done task in active workflow -> orchestration_active & protected
    const wfTask = assessTaskArchiveSafety(makeTask({ id: "task-wf" }), ctx);
    expect(wfTask.status).toBe("done");
    expect(wfTask.closureStage).toBe("orchestration_active");
    expect(wfTask.riskLevel).toBe("protected");
    expect(wfTask.safeForBatchArchive).toBe(false);
    expect(wfTask.reasons).toContain("active_workflow");
    expect(getTaskClosureDisplayBadge(wfTask)?.key).toBe("activeWorkflow");

    // Done task in completed workflow -> closed & safe
    const wfDoneTask = assessTaskArchiveSafety(
      makeTask({ id: "task-wf-done", workflowRunId: "wf-done" }),
      ctx
    );
    expect(wfDoneTask.closureStage).toBe("closed");
    expect(wfDoneTask.riskLevel).toBe("safe");

    // Done task with pending continuation_goal -> orchestration_active & protected
    const contTask = assessTaskArchiveSafety(
      makeTask({ id: "task-cont" }),
      ctx
    );
    expect(contTask.closureStage).toBe("orchestration_active");
    expect(contTask.riskLevel).toBe("protected");
    expect(contTask.reasons).toContain("pending_continuation");
    expect(getTaskClosureDisplayBadge(contTask)?.key).toBe(
      "pendingContinuation"
    );

    // Done task with unmerged worktree -> pending_acceptance & high_risk
    const wtTask = assessTaskArchiveSafety(
      makeTask({
        id: "task-wt",
        isolationType: "worktree",
        branchName: "feat/demo",
        diffFilesCount: 2,
        diffAdditions: 40,
      }),
      ctx
    );
    expect(wtTask.closureStage).toBe("pending_acceptance");
    expect(wtTask.riskLevel).toBe("high_risk");
    expect(wtTask.safeForBatchArchive).toBe(false);
    expect(wtTask.requiresConfirmation).toBe(true);
    expect(getTaskClosureDisplayBadge(wtTask)?.key).toBe("unmergedWorktree");

    // Done task with open PR -> pending_acceptance & high_risk
    const prTask = assessTaskArchiveSafety(
      makeTask({
        id: "task-pr",
        isolationType: "worktree",
        prUrl: "https://github.com/org/repo/pull/99",
      }),
      ctx
    );
    expect(prTask.closureStage).toBe("pending_acceptance");
    expect(prTask.riskLevel).toBe("high_risk");
    expect(getTaskClosureDisplayBadge(prTask)?.key).toBe("openPr");

    // Cleaned worktree with historical PR URL -> closed & safe
    const cleanedPrTask = assessTaskArchiveSafety(
      makeTask({
        id: "task-pr-cleaned",
        isolationType: "worktree_cleaned",
        prUrl: "https://github.com/org/repo/pull/99",
      }),
      ctx
    );
    expect(cleanedPrTask.closureStage).toBe("closed");
    expect(cleanedPrTask.riskLevel).toBe("safe");

    // WaitingInput & Standby tasks -> protected
    const waitTask = assessTaskArchiveSafety(
      makeTask({ id: "task-waiting", status: "waiting_input" }),
      ctx
    );
    expect(waitTask.riskLevel).toBe("protected");
    expect(waitTask.reasons).toContain("waiting_input");

    const standbyTask = assessTaskArchiveSafety(
      makeTask({ id: "task-standby", status: "standby" }),
      ctx
    );
    expect(standbyTask.riskLevel).toBe("protected");
    expect(standbyTask.reasons).toContain("standby");

    // Batch partition separates safe vs protected vs unmerged cleanly
    const partition = partitionBatchArchiveCandidates(
      [
        makeTask({ id: "task-clean" }),
        makeTask({ id: "task-wf" }),
        makeTask({ id: "task-cont" }),
        makeTask({ id: "task-waiting", status: "waiting_input" }),
        makeTask({ id: "task-standby", status: "standby" }),
        makeTask({
          id: "task-wt",
          isolationType: "worktree",
          diffFilesCount: 1,
        }),
      ],
      ctx
    );
    expect(partition.safeToArchive.map((t) => t.id)).toEqual(["task-clean"]);
    expect(partition.protectedSkipped.map((x) => x.task.id)).toEqual([
      "task-wf",
      "task-cont",
      "task-waiting",
      "task-standby",
    ]);
    expect(partition.unmergedSkipped.map((x) => x.task.id)).toEqual([
      "task-wt",
    ]);
  });

  it("evaluates team disband preflight & batch cleanup protection for unmerged worktrees and active plans", () => {
    const teamWf = makeWorkflowRun({
      id: "wf-team",
      status: "running",
      steps: [
        {
          ...makeWorkflowRun().steps[0],
          workflowRunId: "wf-team",
          linkedTaskId: null,
          linkedTeamId: "team-wf",
        },
      ],
    });
    const ctx = {
      workflowRuns: [teamWf],
      pendingContinuations: [
        {
          id: "cont-team",
          sessionId: "s-1",
          triggerIds: ["team:team-cont"],
          goal: "Review and merge",
          backlogItemId: null,
          createdAt: 1,
          updatedAt: 1,
        },
      ],
      pendingApprovals: [],
    };

    const safeTeam = makeTeamDetail("team-safe", "completed", [
      makeTask({
        id: "m-safe",
        teamId: "team-safe",
        memberName: "coder",
        isolationType: "worktree_cleaned",
      }),
    ]);
    const unmergedTeam = makeTeamDetail("team-unmerged", "completed", [
      makeTask({
        id: "m-wt",
        teamId: "team-unmerged",
        memberName: "coder",
        isolationType: "worktree",
        branchName: "feat/unmerged",
        diffFilesCount: 3,
      }),
    ]);
    const wfTeam = makeTeamDetail("team-wf", "completed", [
      makeTask({ id: "m-wf", teamId: "team-wf", memberName: "coder" }),
    ]);
    const contTeam = makeTeamDetail("team-cont", "completed", [
      makeTask({ id: "m-cont", teamId: "team-cont", memberName: "coder" }),
    ]);

    const safePf = assessTeamDisbandSafety(safeTeam, ctx);
    expect(safePf.closureStage).toBe("closed");
    expect(safePf.safeForBatchCleanup).toBe(true);
    expect(safePf.requiresHighRiskConfirmation).toBe(false);
    expect(getTeamClosureDisplayBadge(safePf)).toBeNull();

    const unmergedPf = assessTeamDisbandSafety(unmergedTeam, ctx);
    expect(unmergedPf.closureStage).toBe("pending_acceptance");
    expect(unmergedPf.riskLevel).toBe("high_risk");
    expect(unmergedPf.safeForBatchCleanup).toBe(false);
    expect(unmergedPf.requiresHighRiskConfirmation).toBe(true);
    expect(unmergedPf.reasons).toContain("unmerged_worktree");
    expect(getTeamClosureDisplayBadge(unmergedPf)?.key).toBe(
      "unmergedWorktree"
    );

    const wfPf = assessTeamDisbandSafety(wfTeam, ctx);
    expect(wfPf.closureStage).toBe("orchestration_active");
    expect(wfPf.riskLevel).toBe("protected");
    expect(getTeamClosureDisplayBadge(wfPf)?.key).toBe("activeWorkflow");

    const contPf = assessTeamDisbandSafety(contTeam, ctx);
    expect(contPf.closureStage).toBe("orchestration_active");
    expect(contPf.riskLevel).toBe("protected");
    expect(getTeamClosureDisplayBadge(contPf)?.key).toBe("pendingContinuation");

    const partition = partitionBatchDisbandTeams(
      [safeTeam, unmergedTeam, wfTeam, contTeam],
      ctx
    );
    expect(partition.safeToDisband.map((d) => d.team.id)).toEqual([
      "team-safe",
    ]);
    expect(partition.unmergedSkipped.map((x) => x.detail.team.id)).toEqual([
      "team-unmerged",
    ]);
    expect(partition.protectedSkipped.map((x) => x.detail.team.id)).toEqual([
      "team-wf",
      "team-cont",
    ]);
  });

  it("renders orthogonal closure badges and protected batch archive/cleanup buttons in TopBar popovers and InlineTaskCard", () => {
    appStoreActions.setWorkflowRuns([makeWorkflowRun({ id: "wf-1" })]);
    appStoreActions.setPendingContinuations([
      {
        id: "cont-1",
        sessionId: "s-1",
        triggerIds: ["task-cont", "team:team-unmerged"],
        goal: "Merge and release",
        backlogItemId: null,
        createdAt: 1,
        updatedAt: 1,
      },
    ]);

    const tasks = [
      makeTask({ id: "task-clean", title: "Settled research" }),
      makeTask({ id: "task-wf", title: "Workflow task" }),
      makeTask({
        id: "task-wt",
        title: "Unmerged feature",
        isolationType: "worktree",
        branchName: "feat/x",
        diffFilesCount: 2,
      }),
    ];

    const tasksPopoverHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBarTasksPopover, {
          standaloneTasks: tasks,
          runningCount: 0,
          attentionCount: 0,
          compact: false,
          isOpen: true,
          onToggle: () => {},
          onClose: () => {},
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
        }),
      })
    );
    expect(tasksPopoverHtml).toContain("归档已完结 (1) · 保护跳过 2");
    expect(tasksPopoverHtml).toContain("工作流中");
    expect(tasksPopoverHtml).toContain("未合入");

    const inlineHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(InlineTaskCard, {
          task: makeTask({ id: "task-cont", title: "Continuation task" }),
          onInspectTask: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onArchiveTask: () => {},
          onQuoteTaskToMaster: () => {},
        }),
      })
    );
    expect(inlineHtml).toContain("待自动衔接");

    const teams = [
      makeTeamDetail("team-safe", "completed", [
        makeTask({
          id: "m-1",
          teamId: "team-safe",
          memberName: "coder",
          isolationType: "worktree_cleaned",
        }),
      ]),
      makeTeamDetail("team-unmerged", "completed", [
        makeTask({
          id: "m-2",
          teamId: "team-unmerged",
          memberName: "coder",
          isolationType: "worktree",
          branchName: "feat/y",
          diffFilesCount: 4,
        }),
      ]),
    ];

    const teamsPopoverHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBarTeamsPopover, {
          teams,
          isOpen: true,
          onToggle: () => {},
          onClose: () => {},
          onOpenTeamBoard: () => {},
          onDisbandTeam: () => {},
          onDisbandCompletedTeams: () => {},
        }),
      })
    );
    expect(teamsPopoverHtml).toContain("清理已完结 (1) · 保护跳过 1");
    expect(teamsPopoverHtml).toContain("待自动衔接");
  });

  it("protects standalone DAG shared-worktree tasks, surfaces badges on needs_attention items, and keeps user-facing labels free of internal identifiers", () => {
    const emptyCtx = {
      workflowRuns: [],
      pendingContinuations: [],
      pendingApprovals: [],
    };

    // Standalone DAG task inheriting upstream worktree (`teamId: null`, `isolationType: "shared"`)
    const dagShared = makeTask({
      id: "task-dag-shared",
      teamId: null,
      isolationType: "shared",
      branchName: "feat/dag-chain",
      diffFilesCount: 3,
      diffAdditions: 25,
    });
    const dagPf = assessTaskArchiveSafety(dagShared, emptyCtx);
    expect(dagPf.closureStage).toBe("pending_acceptance");
    expect(dagPf.riskLevel).toBe("high_risk");
    expect(dagPf.safeForBatchArchive).toBe(false);
    expect(dagPf.reasons).toContain("unmerged_worktree");
    expect(getTaskClosureDisplayBadge(dagPf)?.key).toBe("unmergedWorktree");

    // Team reviewer sharing a worktree does NOT duplicate unmerged_worktree
    const teamReviewer = makeTask({
      id: "task-team-reviewer",
      teamId: "team-1",
      isolationType: "shared",
      diffFilesCount: 3,
    });
    const reviewerPf = assessTaskArchiveSafety(teamReviewer, emptyCtx);
    expect(reviewerPf.reasons).not.toContain("unmerged_worktree");

    // Stopped / errored task (`needs_attention`) with unmerged worktree still surfaces badge
    const stoppedUnmerged = makeTask({
      id: "task-stopped-wt",
      status: "stopped",
      isolationType: "worktree",
      diffFilesCount: 2,
    });
    const stoppedPf = assessTaskArchiveSafety(stoppedUnmerged, emptyCtx);
    expect(stoppedPf.closureStage).toBe("needs_attention");
    expect(getTaskClosureDisplayBadge(stoppedPf)?.key).toBe("unmergedWorktree");

    // Paused team (`needs_attention`) with open PR still surfaces badge
    const pausedPrTeam = makeTeamDetail("team-paused-pr", "paused", [
      makeTask({
        id: "m-paused-pr",
        teamId: "team-paused-pr",
        status: "stopped",
        isolationType: "worktree",
        prUrl: "https://github.com/org/repo/pull/12",
      }),
    ]);
    const pausedPf = assessTeamDisbandSafety(pausedPrTeam, emptyCtx);
    expect(pausedPf.closureStage).toBe("needs_attention");
    expect(getTeamClosureDisplayBadge(pausedPf)?.key).toBe("openPr");

    // User-facing zh-CN & en-US archive safety reason strings must never leak internal field/status identifiers
    const allReasonStrings = [
      ...Object.values(zhCN.archiveSafety.taskReasons),
      ...Object.values(zhCN.archiveSafety.teamReasons),
      ...Object.values(enUS.archiveSafety.taskReasons),
      ...Object.values(enUS.archiveSafety.teamReasons),
    ];
    for (const label of allReasonStrings) {
      expect(label).not.toContain("continuation_goal");
      expect(label).not.toContain("waiting_input");
      expect(label).not.toContain("standby");
    }
  });
});
