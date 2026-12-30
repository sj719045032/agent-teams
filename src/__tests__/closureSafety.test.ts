import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { zhCN } from "../i18n/locales/zh-CN";
import { enUS } from "../i18n/locales/en-US";
import { appStoreActions, createAppStore } from "../store/appStore";
import {
  assessTaskArchiveSafety,
  assessTeamDisbandSafety,
  computeTaskArchiveFingerprint,
  getTaskClosureDisplayBadge,
  getTeamClosureDisplayBadge,
  partitionBatchArchiveCandidates,
  partitionBatchDisbandTeams,
} from "../utils/closureSafety";
import { refreshTaskArchivePreflights } from "../hooks/useTaskArchivePreflights";
import { TopBarTasksPopover } from "../components/topbar/TopBarTasksPopover";
import { TopBarTeamsPopover } from "../components/topbar/TopBarTeamsPopover";
import { InlineTaskCard } from "../components/InlineTaskCard";
import { resolveAndSyncTaskArchivePreflight } from "../components/SafeArchiveAction";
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

    // Settled research task -> closed & safe -> surfaces "safeToArchive" emerald badge
    const clean = assessTaskArchiveSafety(makeTask({ id: "task-clean" }), ctx);
    expect(clean.status).toBe("done");
    expect(clean.closureStage).toBe("closed");
    expect(clean.riskLevel).toBe("safe");
    expect(clean.safeForBatchArchive).toBe(true);
    expect(getTaskClosureDisplayBadge(clean)).toEqual({
      key: "safeToArchive",
      tone: "emerald",
    });

    // Running, clean stopped, and archived tasks must NOT display "safeToArchive"
    const runningPf = assessTaskArchiveSafety(
      makeTask({ id: "task-run", status: "running" }),
      ctx
    );
    expect(getTaskClosureDisplayBadge(runningPf)).toBeNull();
    const stoppedCleanPf = assessTaskArchiveSafety(
      makeTask({ id: "task-stop-clean", status: "stopped" }),
      ctx
    );
    expect(getTaskClosureDisplayBadge(stoppedCleanPf)).toBeNull();
    const archivedPf = assessTaskArchiveSafety(
      makeTask({ id: "task-arch", status: "archived" }),
      ctx
    );
    expect(getTaskClosureDisplayBadge(archivedPf)).toBeNull();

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
    expect(tasksPopoverHtml).toContain("可安全归档");
    expect(tasksPopoverHtml).toContain("closure-badge-safeToArchive");
    expect(tasksPopoverHtml).toContain("工作流中");
    expect(tasksPopoverHtml).toContain("有未合入改动");
    expect(tasksPopoverHtml).toContain("closure-badge-unmergedWorktree");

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

  it("merges non-blocking live backend worktree preflight signals and invalidates cleanly on task mutation", async () => {
    const store = createAppStore();
    const dirtyWorktreeTask = makeTask({
      id: "task-disk-dirty",
      title: "Disk dirty worktree",
      isolationType: "worktree",
      branchName: "feat/disk-dirty",
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
      updatedAt: 1_700_000_000_000,
    });
    const cleanWorktreeTask = makeTask({
      id: "task-disk-clean",
      title: "Disk clean worktree",
      isolationType: "worktree",
      branchName: "feat/disk-clean",
      diffFilesCount: 0,
      updatedAt: 1_700_000_000_000,
    });
    const runningTask = makeTask({
      id: "task-still-running",
      status: "running",
      isolationType: "worktree",
    });
    store.setTasks([dirtyWorktreeTask, cleanWorktreeTask, runningTask]);

    // Before live backend preflight resolves, sync fallback renders immediately (non-blocking)
    const beforePreflight = assessTaskArchiveSafety(dirtyWorktreeTask, {
      workflowRuns: [],
      pendingContinuations: [],
      pendingApprovals: [],
      livePreflights: store.getState().taskArchivePreflights,
    });
    expect(getTaskClosureDisplayBadge(beforePreflight)?.key).toBe("safeToArchive");

    let fetchCalls = 0;
    const requestedBatches: string[][] = [];
    const inFlight = new Set<string>();
    const fakeFetcher = async (ids: string[]) => {
      fetchCalls += 1;
      requestedBatches.push(ids);
      return ids.map((id) =>
        id === "task-disk-dirty"
          ? {
              taskId: id,
              taskTitle: "Disk dirty worktree",
              status: "done" as const,
              closureStage: "pending_acceptance" as const,
              riskLevel: "high_risk" as const,
              safeForBatchArchive: false,
              requiresConfirmation: true,
              reasons: ["unmerged_worktree" as const],
              activeWorkflowIds: [],
              pendingContinuationIds: [],
              detail: "高风险归档：存在未合入的独立 Worktree 分支改动",
            }
          : {
              taskId: id,
              taskTitle: "Disk clean worktree",
              status: "done" as const,
              closureStage: "closed" as const,
              riskLevel: "safe" as const,
              safeForBatchArchive: true,
              requiresConfirmation: false,
              reasons: [],
              activeWorkflowIds: [],
              pendingContinuationIds: [],
              detail: "可安全归档",
            }
      );
    };

    // Concurrent calls deduplicate via inFlight set and only query Done tasks
    await Promise.all([
      refreshTaskArchivePreflights(store.getState().tasks, {
        store,
        fetcher: fakeFetcher,
        inFlightIds: inFlight,
        now: () => 10_000,
      }),
      refreshTaskArchivePreflights(store.getState().tasks, {
        store,
        fetcher: fakeFetcher,
        inFlightIds: inFlight,
        now: () => 10_000,
      }),
    ]);
    expect(fetchCalls).toBe(1);
    expect(requestedBatches[0]).toEqual(["task-disk-dirty", "task-disk-clean"]);

    // Subsequent call within TTL is a no-op (zero extra IPC)
    await refreshTaskArchivePreflights(store.getState().tasks, {
      store,
      fetcher: fakeFetcher,
      inFlightIds: inFlight,
      ttlMs: 10_000,
      now: () => 15_000,
    });
    expect(fetchCalls).toBe(1);

    // Live disk signal upgrades dirty worktree (even with diffFilesCount === 0) to unmergedWorktree
    const liveCtx = {
      workflowRuns: [],
      pendingContinuations: [],
      pendingApprovals: [],
      livePreflights: store.getState().taskArchivePreflights,
    };
    const afterDirty = assessTaskArchiveSafety(dirtyWorktreeTask, liveCtx);
    expect(afterDirty.closureStage).toBe("pending_acceptance");
    expect(afterDirty.riskLevel).toBe("high_risk");
    expect(afterDirty.safeForBatchArchive).toBe(false);
    expect(afterDirty.reasons).toContain("unmerged_worktree");
    expect(getTaskClosureDisplayBadge(afterDirty)).toEqual({
      key: "unmergedWorktree",
      tone: "amber",
    });

    const afterClean = assessTaskArchiveSafety(cleanWorktreeTask, liveCtx);
    expect(afterClean.closureStage).toBe("closed");
    expect(afterClean.safeForBatchArchive).toBe(true);
    expect(getTaskClosureDisplayBadge(afterClean)).toEqual({
      key: "safeToArchive",
      tone: "emerald",
    });

    // Batch partition also respects live backend disk signal
    const partition = partitionBatchArchiveCandidates(
      [dirtyWorktreeTask, cleanWorktreeTask],
      liveCtx
    );
    expect(partition.safeToArchive.map((t) => t.id)).toEqual(["task-disk-clean"]);
    expect(partition.unmergedSkipped.map((x) => x.task.id)).toEqual([
      "task-disk-dirty",
    ]);

    // When the task is cleaned/merged, store automatically invalidates stale preflight entry
    store.upsertTask({
      ...dirtyWorktreeTask,
      isolationType: "worktree_cleaned",
      updatedAt: 1_700_000_005_000,
    });
    expect(store.getState().taskArchivePreflights["task-disk-dirty"]).toBeUndefined();
    expect(store.getState().taskArchivePreflights["task-disk-clean"]).toBeDefined();

    // Popover & InlineTaskCard render live preflight badges from appStore
    appStoreActions.setTasks([dirtyWorktreeTask, cleanWorktreeTask]);
    appStoreActions.upsertTaskArchivePreflights([
      {
        preflight: afterDirty,
        fingerprint: computeTaskArchiveFingerprint(dirtyWorktreeTask),
      },
      {
        preflight: afterClean,
        fingerprint: computeTaskArchiveFingerprint(cleanWorktreeTask),
      },
    ]);

    const livePopoverHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBarTasksPopover, {
          standaloneTasks: [dirtyWorktreeTask, cleanWorktreeTask],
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
    expect(livePopoverHtml).toContain("归档已完结 (1) · 保护跳过 1");
    expect(livePopoverHtml).toContain("可安全归档");
    expect(livePopoverHtml).toContain("有未合入改动");
    // Live disk preflight promotes clean worktree to inline Archive, while dirty worktree surfaces Diff instead of Archive
    expect(livePopoverHtml).toContain(
      'data-testid="topbar-primary-archive-task-disk-clean"'
    );
    expect(livePopoverHtml).toContain(
      'data-testid="topbar-primary-view-diff-task-disk-dirty"'
    );
    expect(livePopoverHtml).not.toContain(
      'data-testid="topbar-primary-archive-task-disk-dirty"'
    );

    const liveInlineDirtyHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(InlineTaskCard, {
          task: dirtyWorktreeTask,
          onInspectTask: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onArchiveTask: () => {},
          onQuoteTaskToMaster: () => {},
        }),
      })
    );
    expect(liveInlineDirtyHtml).toContain("Unmerged changes");
    expect(liveInlineDirtyHtml).toContain(
      'data-testid="closure-badge-unmergedWorktree"'
    );
    expect(liveInlineDirtyHtml).toContain(
      'data-testid="inline-primary-view-diff-task-disk-dirty"'
    );
    expect(liveInlineDirtyHtml).not.toContain(
      'data-testid="inline-primary-archive-task-disk-dirty"'
    );
    expect(liveInlineDirtyHtml).toContain(
      'data-testid="inline-task-overflow-task-disk-dirty"'
    );

    const liveInlineCleanHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(InlineTaskCard, {
          task: cleanWorktreeTask,
          onInspectTask: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onArchiveTask: () => {},
          onQuoteTaskToMaster: () => {},
        }),
      })
    );
    expect(liveInlineCleanHtml).toContain("Safe to archive");
    expect(liveInlineCleanHtml).toContain(
      'data-testid="inline-primary-archive-task-disk-clean"'
    );
    expect(liveInlineCleanHtml).toContain(
      'data-testid="inline-task-overflow-task-disk-clean"'
    );
  });

  it("invalidates cached archive preflights on continuation/workflow changes, includes stopped worktree tasks, and drops stale in-flight races", async () => {
    const store = createAppStore();
    const contTask = makeTask({
      id: "task-cont-cached",
      title: "Continuation task",
      isolationType: "direct",
    });
    const wfTask = makeTask({
      id: "task-wf-cached",
      title: "Workflow task",
      isolationType: "direct",
    });
    const stoppedWtTask = makeTask({
      id: "task-stopped-wt-disk",
      title: "Stopped dirty worktree",
      status: "stopped",
      isolationType: "worktree",
      diffFilesCount: 0,
    });
    const stoppedDirectTask = makeTask({
      id: "task-stopped-direct",
      title: "Stopped direct",
      status: "stopped",
      isolationType: "direct",
      diffFilesCount: 0,
    });
    store.setTasks([contTask, wfTask, stoppedWtTask, stoppedDirectTask]);
    store.setWorkflowRuns([
      makeWorkflowRun({
        id: "wf-live-1",
        status: "running",
        steps: [
          {
            ...makeWorkflowRun().steps[0],
            workflowRunId: "wf-live-1",
            linkedTaskId: "task-wf-cached",
          },
        ],
      }),
    ]);
    store.setPendingContinuations([
      {
        id: "cont-live-1",
        sessionId: "s-1",
        triggerIds: ["task-cont-cached"],
        goal: "Release build",
        backlogItemId: null,
        createdAt: 1,
        updatedAt: 1,
      },
    ]);

    // Populate live cached preflights with pending_continuation, active_workflow, and stopped unmerged_worktree
    store.upsertTaskArchivePreflights([
      {
        preflight: {
          taskId: "task-cont-cached",
          taskTitle: contTask.title,
          status: "done",
          closureStage: "orchestration_active",
          riskLevel: "protected",
          safeForBatchArchive: false,
          requiresConfirmation: true,
          reasons: ["pending_continuation"],
          activeWorkflowIds: [],
          pendingContinuationIds: ["cont-live-1"],
          detail: "",
        },
        fingerprint: computeTaskArchiveFingerprint(contTask),
        fetchedAt: 1_000,
      },
      {
        preflight: {
          taskId: "task-wf-cached",
          taskTitle: wfTask.title,
          status: "done",
          closureStage: "orchestration_active",
          riskLevel: "protected",
          safeForBatchArchive: false,
          requiresConfirmation: true,
          reasons: ["active_workflow"],
          activeWorkflowIds: ["wf-live-1"],
          pendingContinuationIds: [],
          detail: "",
        },
        fingerprint: computeTaskArchiveFingerprint(wfTask),
        fetchedAt: 1_000,
      },
      {
        preflight: {
          taskId: "task-stopped-wt-disk",
          taskTitle: stoppedWtTask.title,
          status: "stopped",
          closureStage: "needs_attention",
          riskLevel: "high_risk",
          safeForBatchArchive: false,
          requiresConfirmation: true,
          reasons: ["unmerged_worktree"],
          activeWorkflowIds: [],
          pendingContinuationIds: [],
          detail: "",
        },
        fingerprint: computeTaskArchiveFingerprint(stoppedWtTask),
        fetchedAt: 1_000,
      },
    ]);

    // Clearing pendingContinuations invalidates pending_continuation cache WITHOUT mutating task
    store.setPendingContinuations([]);
    expect(store.getState().taskArchivePreflights["task-cont-cached"]).toBeUndefined();
    expect(store.getState().taskArchivePreflights["task-wf-cached"]).toBeDefined();
    expect(store.getState().taskArchivePreflights["task-stopped-wt-disk"]).toBeDefined();

    const restoredCont = assessTaskArchiveSafety(contTask, {
      workflowRuns: store.getState().workflowRuns,
      pendingContinuations: store.getState().pendingContinuations,
      pendingApprovals: [],
      livePreflights: store.getState().taskArchivePreflights,
    });
    expect(restoredCont.closureStage).toBe("closed");
    expect(restoredCont.safeForBatchArchive).toBe(true);
    expect(getTaskClosureDisplayBadge(restoredCont)).toEqual({
      key: "safeToArchive",
      tone: "emerald",
    });

    // Removing workflowRun invalidates active_workflow cache WITHOUT mutating task
    store.removeWorkflowRun("wf-live-1");
    expect(store.getState().taskArchivePreflights["task-wf-cached"]).toBeUndefined();
    const restoredWf = assessTaskArchiveSafety(wfTask, {
      workflowRuns: store.getState().workflowRuns,
      pendingContinuations: store.getState().pendingContinuations,
      pendingApprovals: [],
      livePreflights: store.getState().taskArchivePreflights,
    });
    expect(restoredWf.closureStage).toBe("closed");
    expect(getTaskClosureDisplayBadge(restoredWf)).toEqual({
      key: "safeToArchive",
      tone: "emerald",
    });

    // refreshTaskArchivePreflights includes stopped worktree task (excludes stopped direct task)
    // and discards stale in-flight results if task mutated while IPC was pending
    store.removeTaskArchivePreflight("task-stopped-wt-disk");
    const queriedIds: string[] = [];
    await refreshTaskArchivePreflights(store.getState().tasks, {
      store,
      inFlightIds: new Set<string>(),
      now: () => 20_000,
      fetcher: async (ids) => {
        queriedIds.push(...ids);
        // Simulate task-cont-cached mutating mid-flight (e.g. archived while IPC in flight)
        store.upsertTask({
          ...contTask,
          status: "archived",
          updatedAt: contTask.updatedAt + 5_000,
        });
        return ids.map((id) => ({
          taskId: id,
          taskTitle: id,
          status: id === "task-stopped-wt-disk" ? "stopped" : "done",
          closureStage:
            id === "task-stopped-wt-disk" ? "needs_attention" : "closed",
          riskLevel: id === "task-stopped-wt-disk" ? "high_risk" : "safe",
          safeForBatchArchive: id !== "task-stopped-wt-disk",
          requiresConfirmation: id === "task-stopped-wt-disk",
          reasons: id === "task-stopped-wt-disk" ? ["unmerged_worktree"] : [],
          activeWorkflowIds: [],
          pendingContinuationIds: [],
          detail: "",
        }));
      },
    });
    expect(queriedIds).toEqual([
      "task-cont-cached",
      "task-wf-cached",
      "task-stopped-wt-disk",
    ]);
    // Mutated mid-flight task must NOT have stale preflight committed
    expect(store.getState().taskArchivePreflights["task-cont-cached"]).toBeUndefined();
    // Stopped worktree task now has live unmerged_worktree cached
    expect(
      store.getState().taskArchivePreflights["task-stopped-wt-disk"]?.reasons
    ).toContain("unmerged_worktree");
  });

  it("resolveAndSyncTaskArchivePreflight never caches IPC fallback errors or stale mid-flight mutations", async () => {
    const store = createAppStore();
    const task = makeTask({
      id: "task-click-sync",
      isolationType: "worktree",
      diffFilesCount: 0,
    });
    store.setTasks([task]);

    const fallback = assessTaskArchiveSafety(task, {
      workflowRuns: [],
      pendingContinuations: [],
      pendingApprovals: [],
    });

    // 1. IPC error returns fallback for UI confirmation flow, but MUST NOT pollute store cache
    const errored = await resolveAndSyncTaskArchivePreflight(
      fallback,
      async () => {
        throw new Error("IPC timeout");
      },
      store
    );
    expect(errored).toEqual(fallback);
    expect(store.getState().taskArchivePreflights[task.id]).toBeUndefined();
    expect(store.getState().taskArchivePreflightMeta[task.id]).toBeUndefined();

    // 2. Concurrent task mutation while IPC is in flight MUST NOT write stale preflight onto new fingerprint
    const staleResult = {
      ...fallback,
      closureStage: "pending_acceptance" as const,
      riskLevel: "high_risk" as const,
      safeForBatchArchive: false,
      requiresConfirmation: true,
      reasons: ["unmerged_worktree" as const],
    };
    await resolveAndSyncTaskArchivePreflight(
      fallback,
      async () => {
        store.upsertTask({
          ...task,
          isolationType: "worktree_cleaned",
          updatedAt: task.updatedAt + 1_000,
        });
        return staleResult;
      },
      store
    );
    expect(store.getState().taskArchivePreflights[task.id]).toBeUndefined();

    // 3. Clean successful fetch with unchanged fingerprint writes live preflight into store
    const cleanedTask = store.getState().tasks[0];
    const cleanedFallback = assessTaskArchiveSafety(cleanedTask, {
      workflowRuns: [],
      pendingContinuations: [],
      pendingApprovals: [],
    });
    const okResult = await resolveAndSyncTaskArchivePreflight(
      cleanedFallback,
      async () => cleanedFallback,
      store
    );
    expect(okResult).toEqual(cleanedFallback);
    expect(store.getState().taskArchivePreflights[task.id]).toEqual(
      cleanedFallback
    );
    expect(store.getState().taskArchivePreflightMeta[task.id]?.fingerprint).toBe(
      computeTaskArchiveFingerprint(cleanedTask)
    );
  });
});
