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
} from "../store/appStore";
import {
  resolveTaskCardCapabilities,
  resolveTaskPrimaryQuickAction,
  resolveTeamCardCapabilities,
} from "../utils/cardQuickActions";
import {
  assessTaskArchiveSafety,
  type ClosureSafetyContext,
} from "../utils/closureSafety";
import {
  setUiActionTrackerSink,
  trackUiAction,
} from "../lib/uiActionTracker";
import { handleConfirmPopoverEscapeKey } from "../components/ConfirmPopover";
import {
  RowOverflowMenu,
  handleRowOverflowEscapeKey,
  shouldRowOverflowCloseOnScroll,
} from "../components/RowOverflowMenu";
import { InlineTaskCard } from "../components/InlineTaskCard";
import { MasterRelatedEntities } from "../components/master-chat/MasterRelatedEntities";
import { TeamSummaryRow } from "../components/TeamSummaryRow";
import { ProjectsWidget } from "../components/widgets/ProjectsWidget";
import { TopBar } from "../components/TopBar";
import { TopBarTasksPopover } from "../components/topbar/TopBarTasksPopover";
import { ComposerToolbar } from "../components/composer/ComposerToolbar";
import { AttentionItemCard } from "../components/attention/AttentionItemCard";
import {
  UiActionStatsSection,
  sortUiActionStats,
} from "../components/settings/diagnostics/UiActionStatsSection";
import type {
  AttentionItem,
  Project,
  Task,
  TeamDetail,
  UiActionStat,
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
    title: "Implement UI simplification",
    prompt: "do work",
    status: "done",
    mode: "auto",
    model: "",
    provider: "agy",
    isolationType: "worktree",
    workdir: "/tmp/wt-task-1",
    branchName: "feat/ui-simplification",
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

  it("selects strictly at most one context-aware primary quick action across all task lifecycle and closure states", () => {
    const emptySafetyCtx: ClosureSafetyContext = {
      workflowRuns: [],
      pendingContinuations: [],
      pendingApprovals: [],
    };
    const resolve = (
      task: Task,
      safetyCtx = emptySafetyCtx,
      hasUnarchiveHandler = true
    ) => {
      const caps = resolveTaskCardCapabilities(task, {
        project: SAMPLE_PROJECT,
      });
      const preflight = assessTaskArchiveSafety(task, safetyCtx);
      return resolveTaskPrimaryQuickAction(task, {
        caps,
        preflight,
        hasUnarchiveHandler,
      });
    };

    // Urgent / live lifecycle states always take precedence (even if PR or diff exists)
    expect(
      resolve(
        makeTask({
          status: "waiting_input",
          prUrl: "https://github.com/org/repo/pull/1",
        })
      )
    ).toBe("approve");
    expect(
      resolve(
        makeTask({
          status: "running",
          prUrl: "https://github.com/org/repo/pull/1",
        })
      )
    ).toBe("stop");
    expect(resolve(makeTask({ status: "queued" }))).toBe("stop");
    expect(resolve(makeTask({ status: "standby" }))).toBeNull();
    expect(
      resolve(
        makeTask({
          status: "error",
          prUrl: "https://github.com/org/repo/pull/1",
        })
      )
    ).toBe("retry");
    expect(
      resolve(
        makeTask({
          status: "stopped",
          prUrl: "https://github.com/org/repo/pull/1",
        })
      )
    ).toBe("resume");

    // Archived tasks promote unarchive when handler is available
    expect(resolve(makeTask({ status: "archived" }), emptySafetyCtx, true)).toBe(
      "unarchive"
    );
    expect(
      resolve(makeTask({ status: "archived" }), emptySafetyCtx, false)
    ).toBeNull();

    // Done + open PR + diff -> strictly "open_pr" (single primary action, diff moves to overflow)
    expect(
      resolve(
        makeTask({
          status: "done",
          isolationType: "worktree",
          prUrl: "https://github.com/org/repo/pull/42",
          diffFilesCount: 3,
        })
      )
    ).toBe("open_pr");

    // Done + pending acceptance (direct or worktree with diff, no PR) -> "view_diff"
    expect(
      resolve(
        makeTask({
          status: "done",
          isolationType: "direct",
          diffFilesCount: 2,
          diffAdditions: 22,
          diffDeletions: 40,
        })
      )
    ).toBe("view_diff");
    expect(
      resolve(
        makeTask({
          status: "done",
          isolationType: "worktree",
          diffFilesCount: 1,
        })
      )
    ).toBe("view_diff");

    // Done + safe to archive (clean direct / read-only or cleaned worktree with historical PR) -> "archive"
    expect(
      resolve(
        makeTask({
          status: "done",
          isolationType: "direct",
          diffFilesCount: 0,
          diffAdditions: 0,
          diffDeletions: 0,
        })
      )
    ).toBe("archive");
    expect(
      resolve(
        makeTask({
          status: "done",
          isolationType: "worktree_cleaned",
          prUrl: "https://github.com/org/repo/pull/99",
          diffFilesCount: 3,
        })
      )
    ).toBe("archive");

    // Done + protected by pending continuation (no diff/PR) -> null (must NOT expose archive)
    expect(
      resolve(
        makeTask({
          id: "t-protected",
          status: "done",
          isolationType: "direct",
          diffFilesCount: 0,
          diffAdditions: 0,
          diffDeletions: 0,
        }),
        {
          workflowRuns: [],
          pendingContinuations: [
            {
              id: "c-1",
              sessionId: "s-1",
              triggerIds: ["t-protected"],
              goal: "Next milestone",
              backlogItemId: null,
              createdAt: 1,
              updatedAt: 1,
            },
          ],
          pendingApprovals: [],
        }
      )
    ).toBeNull();
  });
});

describe("Simplified UI surfaces & RowOverflowMenu", () => {
  afterEach(() => {
    appStoreActions.resetStore();
    setUiActionTrackerSink(null);
  });

  it("renders RowOverflowMenu trigger when items are present and returns empty when items are empty", () => {
    const emptyHtml = renderToStaticMarkup(
      React.createElement(RowOverflowMenu, {
        items: [],
        testId: "empty-overflow",
      })
    );
    expect(emptyHtml).toBe("");

    const menuHtml = renderToStaticMarkup(
      React.createElement(RowOverflowMenu, {
        items: [
          {
            id: "demo.action",
            label: "Open in IDE",
            onSelect: () => {},
          },
        ],
        testId: "demo-overflow",
        title: "More actions",
      })
    );
    expect(menuHtml).toContain('data-testid="demo-overflow"');
    expect(menuHtml).toContain('aria-haspopup="menu"');
    expect(menuHtml).toContain('aria-expanded="false"');
  });

  it("layers Escape handling (ConfirmPopover -> RowOverflowMenu -> outer shell) and closes overflow menu on external scroll", () => {
    const makeEscapeEvent = () => {
      const state = {
        key: "Escape",
        prevented: false,
        stopped: false,
        stoppedImmediate: false,
        preventDefault() {
          this.prevented = true;
        },
        stopPropagation() {
          this.stopped = true;
        },
        stopImmediatePropagation() {
          this.stoppedImmediate = true;
        },
      };
      return state;
    };

    // Layer 1: When nested ConfirmPopover is mounted, RowOverflowMenu yields Esc,
    // and ConfirmPopover consumes Esc with stopPropagation + stopImmediatePropagation.
    let overflowClosed = false;
    let confirmClosed = false;
    const esc1 = makeEscapeEvent();
    expect(
      handleRowOverflowEscapeKey(esc1, true, () => {
        overflowClosed = true;
      })
    ).toBe(false);
    expect(overflowClosed).toBe(false);
    expect(esc1.stopped).toBe(false);

    expect(
      handleConfirmPopoverEscapeKey(esc1, () => {
        confirmClosed = true;
      })
    ).toBe(true);
    expect(confirmClosed).toBe(true);
    expect(esc1.prevented).toBe(true);
    expect(esc1.stopped).toBe(true);
    expect(esc1.stoppedImmediate).toBe(true);

    // Layer 2: With ConfirmPopover closed, next Esc closes RowOverflowMenu and
    // blocks outer TopBar / SlideDrawer / SettingsModal from closing.
    const esc2 = makeEscapeEvent();
    expect(
      handleRowOverflowEscapeKey(esc2, false, () => {
        overflowClosed = true;
      })
    ).toBe(true);
    expect(overflowClosed).toBe(true);
    expect(esc2.prevented).toBe(true);
    expect(esc2.stopped).toBe(true);
    expect(esc2.stoppedImmediate).toBe(true);

    // Non-Escape keys are ignored
    const enterEvt = { ...makeEscapeEvent(), key: "Enter" };
    expect(handleConfirmPopoverEscapeKey(enterEvt, () => {})).toBe(false);
    expect(handleRowOverflowEscapeKey(enterEvt, false, () => {})).toBe(false);

    // Scroll handling: external scroll closes overflow menu; internal menu scroll does not
    const fakeMenuChild = {} as unknown as Node;
    const fakeMenuEl = {
      contains: (node: Node | null) => node === fakeMenuChild,
    } as unknown as Element;

    const origNode = globalThis.Node;
    const origElement = globalThis.Element;
    try {
      class FakeNode {}
      class FakeElement extends FakeNode {
        constructor(private readonly attrs: Record<string, string>) {
          super();
        }
        hasAttribute(name: string) {
          return name in this.attrs;
        }
        closest(selector: string) {
          if (
            selector === "[data-confirm-popover='true']" &&
            this.attrs["data-confirm-popover"] === "true"
          ) {
            return this;
          }
          return null;
        }
      }
      // @ts-expect-error minimal DOM shims in Node test runtime
      globalThis.Node = FakeNode;
      // @ts-expect-error minimal DOM shims in Node test runtime
      globalThis.Element = FakeElement;

      const insideMenu = new FakeElement({});
      const menuContainer = {
        contains: (n: Node | null) => n === (insideMenu as unknown as Node),
      } as unknown as Element;
      const confirmPortal = new FakeElement({ "data-confirm-popover": "true" });
      const outerList = new FakeElement({});

      expect(
        shouldRowOverflowCloseOnScroll(
          insideMenu as unknown as EventTarget,
          menuContainer
        )
      ).toBe(false);
      expect(
        shouldRowOverflowCloseOnScroll(
          confirmPortal as unknown as EventTarget,
          menuContainer
        )
      ).toBe(false);
      expect(
        shouldRowOverflowCloseOnScroll(
          outerList as unknown as EventTarget,
          menuContainer
        )
      ).toBe(true);
      expect(shouldRowOverflowCloseOnScroll(null, fakeMenuEl)).toBe(true);
    } finally {
      if (origNode === undefined) {
        // @ts-expect-error restore Node test global
        delete globalThis.Node;
      } else {
        globalThis.Node = origNode;
      }
      if (origElement === undefined) {
        // @ts-expect-error restore Node test global
        delete globalThis.Element;
      } else {
        globalThis.Element = origElement;
      }
    }
  });

  it("converges InlineTaskCard, TeamSummaryRow, ProjectsWidget, TopBar, ComposerToolbar, and AttentionItemCard to primary actions + overflow menu", () => {
    appStoreActions.setProjects([SAMPLE_PROJECT]);
    const doneTask = makeTask({ id: "t-done" });
    const runningTask = makeTask({ id: "t-run", status: "running" });

    // InlineTaskCard: keeps View Diff / Stop + overflow menu; removes redundant View Summary / View Progress
    const inlineHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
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
            task: runningTask,
            onInspectTask: () => {},
            onStopTask: () => {},
            onResumeTask: () => {},
            onQuickApprove: () => {},
            onArchiveTask: () => {},
            onQuoteTaskToMaster: () => {},
          })
        ),
      })
    );
    expect(inlineHtml).toContain("看改动");
    expect(inlineHtml).toContain("停止");
    expect(inlineHtml).toContain('data-testid="inline-task-overflow-t-done"');
    expect(inlineHtml).toContain('data-testid="inline-task-overflow-t-run"');
    expect(inlineHtml).not.toContain("看结论");
    expect(inlineHtml).not.toContain("看进展");

    // TeamSummaryRow: keeps diff badge + overflow menu; removes redundant 留言板 button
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
          onDisbandTeam: () => {},
        }),
      })
    );
    expect(teamHtml).toContain("team-diff-btn-team-ui");
    expect(teamHtml).toContain('data-testid="team-overflow-team-ui"');
    expect(teamHtml).not.toContain("留言板");

    // ProjectsWidget: keeps Open in IDE + overflow menu; removes quick dispatch menu & explicit @ dispatch button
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
            onDeleteProject: () => {},
            onPromptMaster: () => {},
            onRegisterRepo: async () => {},
          },
        }),
      })
    );
    expect(projectsHtml).toContain("IDE");
    expect(projectsHtml).toContain('data-testid="project-overflow-proj-1"');
    expect(projectsHtml).not.toContain("project-quick-dispatch-proj-1");

    // TopBar: omits QuickActions ⌘K, theme toggle, and hides onboarding `?` unless showOnboardingTrigger=true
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
            compact: false,
            showOnboardingTrigger: false,
            onOpenOnboarding: () => {},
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
    expect(topBarHtml).not.toContain("topbar-quick-actions-trigger");
    expect(topBarHtml).not.toContain("⌘K");
    expect(topBarHtml).not.toContain("topbar-theme-toggle");
    expect(topBarHtml).not.toContain("topbar-onboarding-trigger");

    // ComposerToolbar: compact icon-only new session button, no templates button, no separate autonomy pill
    const composerHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(ComposerToolbar, {
          defaultWorkerProvider: "agy",
          workerModel: "",
          defaultWorkerMode: "auto",
          defaultAutonomyLevel: "milestone",
          providers: [],
          models: [],
          hasMessages: true,
          isWorking: false,
          uploadingImage: false,
          hasMentionTargets: true,
          canSend: true,
          onChangeDefaultWorkerProvider: () => {},
          onChangeWorkerModel: () => {},
          onChangeWorkerMode: () => {},
          onChangeAutonomyLevel: () => {},
          onInsertTrigger: () => {},
          onPickImages: () => {},
          onResetSession: async () => {},
          onCancelMaster: () => {},
          onSubmit: () => {},
        }),
      })
    );
    expect(composerHtml).toContain('data-testid="worker-engine-config-btn"');
    expect(composerHtml).toContain('data-testid="engine-config-autonomy-badge"');
    expect(composerHtml).toContain('data-testid="composer-new-session-btn"');
    expect(composerHtml).not.toContain("composer-autonomy-toggle");
    expect(composerHtml).not.toContain(">新会话<");

    // AttentionItemCard: clickable title & team badge, overflow menu instead of duplicate inspect buttons
    const attentionItem: AttentionItem = {
      id: "delivery:task-1",
      category: AttentionCategory.ReadyForDelivery,
      priority: 1,
      primaryAction: AttentionPrimaryAction.ReviewAndDeliver,
      approvalKind: AttentionApprovalKind.Approval,
      taskId: "task-1",
      teamId: "team-ui",
      teamTitle: "Team ui",
      memberName: "coder",
      projectId: "proj-1",
      projectName: "agent-teams",
      title: "Ready to ship",
      summary: "All tests passed",
      diffFilesCount: 2,
      diffAdditions: 20,
      diffDeletions: 4,
      verifyRetriesUsed: 0,
      maxAutoVerifyRetries: 2,
      hasVerifyCommand: true,
      latestReceiptPassed: true,
      canMergeLocally: true,
      canCreatePr: false,
      createdAt: 1_700_000_000_000,
      updatedAt: 1_700_000_000_000,
    };
    const attentionHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AttentionItemCard, {
          item: attentionItem,
          linkedTask: doneTask,
          onResolveApproval: async () => {},
          onInspectTask: () => {},
          onOpenTeamBoard: () => {},
          onRunVerification: async () => {},
          onDeliverTask: async () => {},
          onResumeTask: () => {},
          onArchiveTask: () => {},
          onQuoteTaskToMaster: () => {},
        }),
      })
    );
    expect(attentionHtml).toContain(
      'data-testid="attention-inspect-task-delivery:task-1"'
    );
    expect(attentionHtml).toContain(
      'data-testid="attention-open-team-delivery:task-1"'
    );
    expect(attentionHtml).toContain(
      'data-testid="attention-overflow-delivery:task-1"'
    );
  });

  it("exposes at most one intelligent primary quick action on both TopBarTasksPopover rows and conversation stream InlineTaskCard", () => {
    appStoreActions.setProjects([SAMPLE_PROJECT]);
    appStoreActions.setPendingContinuations([
      {
        id: "cont-guard",
        sessionId: "s-1",
        triggerIds: ["t-protected"],
        goal: "Await next stage",
        backlogItemId: null,
        createdAt: 1,
        updatedAt: 1,
      },
    ]);

    const safeArchiveTask = makeTask({
      id: "t-safe",
      title: "Read-only investigation",
      status: "done",
      isolationType: "direct",
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
    });
    const pendingReviewTask = makeTask({
      id: "t-review",
      title: "Pending review changes",
      status: "done",
      isolationType: "direct",
      diffFilesCount: 2,
      diffAdditions: 22,
      diffDeletions: 40,
    });
    const openPrWithDiffTask = makeTask({
      id: "t-pr",
      title: "PR awaiting merge",
      status: "done",
      isolationType: "worktree",
      prUrl: "https://github.com/org/repo/pull/77",
      diffFilesCount: 4,
      diffAdditions: 60,
      diffDeletions: 10,
    });
    const protectedTask = makeTask({
      id: "t-protected",
      title: "Protected by continuation",
      status: "done",
      isolationType: "direct",
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
    });
    const archivedTask = makeTask({
      id: "t-archived",
      title: "Archived history",
      status: "archived",
      isolationType: "worktree_cleaned",
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
    });
    const runningTask = makeTask({
      id: "t-running",
      title: "Live research task",
      status: "running",
      isolationType: "direct",
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
      latestStepText: "执行命令: curl -sS https://api.github.com/repos/example",
      latestStepKind: "step",
    });

    // 1. TopBarTasksPopover renders exactly 1 primary quick button for safe/review/PR/running rows, 0 for protected row,
    // and omits noisy live step/thought subtitle lines from task cards.
    const topBarTasksHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TopBarTasksPopover, {
          standaloneTasks: [
            runningTask,
            safeArchiveTask,
            pendingReviewTask,
            openPrWithDiffTask,
            protectedTask,
          ],
          runningCount: 1,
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

    expect(topBarTasksHtml).toContain('data-testid="topbar-primary-stop-t-running"');
    expect(topBarTasksHtml).toContain('data-testid="topbar-primary-archive-t-safe"');
    expect(topBarTasksHtml).toContain('data-testid="topbar-primary-view-diff-t-review"');
    expect(topBarTasksHtml).toContain('data-testid="topbar-primary-open-pr-t-pr"');
    // Open-PR row must NOT render a second view-diff button alongside PR
    expect(topBarTasksHtml).not.toContain('data-testid="topbar-primary-view-diff-t-pr"');
    // Protected row must NOT expose inline archive
    expect(topBarTasksHtml).not.toContain('data-testid="topbar-primary-archive-t-protected"');
    // TopBar task list cards omit bottom live activity / thought subtitle lines
    expect(topBarTasksHtml).not.toContain(
      "执行命令: curl -sS https://api.github.com/repos/example"
    );
    // Total primary actions across the 5 rows: 1 (running) + 1 (safe) + 1 (review) + 1 (pr) + 0 (protected) = 4
    expect(topBarTasksHtml.match(/data-primary-action="/g)?.length).toBe(4);

    // 2. Conversation stream task cards (MasterRelatedEntities -> InlineTaskCard) apply identical single-primary-action rules
    const streamHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(MasterRelatedEntities, {
          isSystem: false,
          relatedTeams: [],
          relatedTasks: [],
          liveTeams: [],
          supersededTeams: [],
          liveTasks: [
            safeArchiveTask,
            pendingReviewTask,
            openPrWithDiffTask,
            protectedTask,
            archivedTask,
          ],
          supersededTasks: [],
          onOpenTeam: () => {},
          onInspectTask: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onQuoteTaskToMaster: () => {},
        }),
      })
    );

    expect(streamHtml).toContain('data-testid="inline-primary-archive-t-safe"');
    expect(streamHtml).toContain('data-testid="inline-primary-view-diff-t-review"');
    expect(streamHtml).toContain('data-testid="inline-primary-open-pr-t-pr"');
    expect(streamHtml).toContain('data-testid="inline-primary-unarchive-t-archived"');
    // Strict restraint: PR row has ONLY open_pr, protected row has NO archive
    expect(streamHtml).not.toContain('data-testid="inline-primary-view-diff-t-pr"');
    expect(streamHtml).not.toContain('data-testid="inline-primary-archive-t-protected"');
    expect(streamHtml).not.toContain('data-testid="inline-primary-archive-t-review"');
    // Total primary actions across the 5 cards: 1 (safe) + 1 (review) + 1 (pr) + 0 (protected) + 1 (archived) = 4
    expect(streamHtml.match(/data-primary-action="/g)?.length).toBe(4);

    // 3. InlineTaskCard without onUnarchiveTask renders subtle archived text instead of an unarchive button
    const readOnlyArchivedHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(InlineTaskCard, {
          task: archivedTask,
          onInspectTask: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onArchiveTask: () => {},
          onQuoteTaskToMaster: () => {},
        }),
      })
    );
    expect(readOnlyArchivedHtml).toContain("已归档");
    expect(readOnlyArchivedHtml).not.toContain("data-primary-action=");
  });

  it("records local UI action telemetry safely and renders sorted UiActionStatsSection", () => {
    const recorded: Array<{ actionId: string; surface: string }> = [];
    setUiActionTrackerSink((actionId, surface) => {
      recorded.push({ actionId, surface });
    });

    trackUiAction("topbar.open_settings", "top_bar");
    trackUiAction("   ", "top_bar");
    expect(recorded).toEqual([
      { actionId: "topbar.open_settings", surface: "top_bar" },
    ]);

    const sampleStats: UiActionStat[] = [
      {
        actionId: "drawer.open_ide",
        surface: "task_drawer",
        clickCount: 2,
        lastClickedAt: 1_700_000_002_000,
      },
      {
        actionId: "composer.send",
        surface: "composer",
        clickCount: 15,
        lastClickedAt: 1_700_000_005_000,
      },
      {
        actionId: "topbar.open_settings",
        surface: "top_bar",
        clickCount: 5,
        lastClickedAt: 1_700_000_003_000,
      },
    ];

    expect(sortUiActionStats(sampleStats, "desc").map((s) => s.actionId)).toEqual(
      ["composer.send", "topbar.open_settings", "drawer.open_ide"]
    );
    expect(sortUiActionStats(sampleStats, "asc").map((s) => s.actionId)).toEqual(
      ["drawer.open_ide", "topbar.open_settings", "composer.send"]
    );

    const htmlZh = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(UiActionStatsSection, {
          statsOverride: sampleStats,
        }),
      })
    );
    expect(htmlZh).toContain('data-testid="ui-action-stats-section"');
    expect(htmlZh).toContain("本地 UI 按钮点击统计");
    expect(htmlZh).toContain("composer.send");
    expect(htmlZh).toContain("drawer.open_ide");
    expect(htmlZh).toContain('data-testid="ui-action-stats-sort-btn"');
    expect(htmlZh).toContain('data-testid="ui-action-stats-clear-btn"');
    expect(htmlZh.indexOf("composer.send")).toBeLessThan(
      htmlZh.indexOf("drawer.open_ide")
    );
  });
});
