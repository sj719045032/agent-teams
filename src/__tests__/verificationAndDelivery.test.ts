import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { appStoreActions } from "../store/appStore";
import {
  VerificationReceiptBadge,
  formatVerificationDuration,
} from "../components/VerificationReceiptBadge";
import { TaskChangesPanel } from "../components/TaskChangesPanel";
import { TaskArtifactDrawer } from "../components/TaskArtifactDrawer";
import type { DiffResult, Task, VerificationReceipt } from "../types";

const SAMPLE_DIFF: DiffResult = {
  files: [{ path: "src/app.ts", status: "M", additions: 12, deletions: 3 }],
  rawDiff:
    "diff --git a/src/app.ts b/src/app.ts\n--- a/src/app.ts\n+++ b/src/app.ts\n@@ -1 +1 @@\n-old\n+new\n",
  totalAdditions: 12,
  totalDeletions: 3,
  branch: "agent/task-1",
  isGitRepo: true,
};

function makeReceipt(
  overrides: Partial<VerificationReceipt> = {}
): VerificationReceipt {
  return {
    id: "rcpt-1",
    taskId: "task-1",
    workdir: "/workspace/wt-1",
    headCommitSha: "9f8e7d6c5b4a3210",
    worktreeTreeHash: "1122334455667788",
    command: "pnpm test",
    passed: true,
    exitCode: 0,
    durationMs: 3450,
    outputTail: "",
    createdAt: 1_700_000_000_000,
    ...overrides,
  };
}

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: "task-1",
    projectId: "proj-1",
    projectName: "agent-teams",
    title: "Implement verification badge",
    prompt: "Add verification badge and atomic delivery",
    status: "done",
    mode: "turbo",
    model: "gemini-4-hydrogen-low",
    provider: "agy",
    isolationType: "worktree",
    workdir: "/workspace/wt-1",
    branchName: "agent/task-1",
    baseBranch: "main",
    agyConversationId: "conv-1",
    latestStepText: "Done",
    finalSummary: "Implemented cleanly.",
    errorMessage: null,
    waitingReason: null,
    totalTokens: 1000,
    diffFilesCount: 1,
    diffAdditions: 12,
    diffDeletions: 3,
    lastActivityAt: 1_700_000_002_000,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_002_000,
    ...overrides,
  };
}

afterEach(() => {
  appStoreActions.resetStore();
});

describe("VerificationReceiptBadge & TaskChangesPanel", () => {
  it("formats verification durations cleanly across ms, s, and minutes", () => {
    expect(formatVerificationDuration(420)).toBe("420ms");
    expect(formatVerificationDuration(3450)).toBe("3.5s");
    expect(formatVerificationDuration(125_000)).toBe("2m 5s");
  });

  it("renders passed receipt from appStore with duration, SHA, hash-matched indicator, and Re-verify button", () => {
    appStoreActions.upsertVerificationReceipt(makeReceipt());

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskChangesPanel, {
          taskId: "task-1",
          diff: SAMPLE_DIFF,
          loading: false,
          workdir: "/workspace/wt-1",
          baseBranch: "main",
          isolationType: "worktree",
        }),
      })
    );

    expect(html).toContain('data-testid="verification-receipt-badge"');
    expect(html).toContain("验证通过");
    expect(html).toContain("3.5s");
    expect(html).toContain("9f8e7d6");
    expect(html).toContain("已绑定当前工作区快照");
    expect(html).toContain("重新验证");
  });

  it("renders failed receipt with exit code and failure log toggle button", () => {
    const failed = makeReceipt({
      passed: false,
      exitCode: 1,
      durationMs: 1200,
      outputTail: "FAIL src/__tests__/demo.test.ts\nAssertionError: expected 1 to be 2",
    });

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(VerificationReceiptBadge, {
          taskId: "task-1",
          receiptOverride: failed,
        }),
      })
    );

    expect(html).toContain("Verification Failed");
    expect(html).toContain("Exit 1");
    expect(html).toContain("Show failure tail");
    expect(html).toContain("Re-verify");
  });

  it("renders atomic Merge & Cleanup delivery control and verification badge in TaskArtifactDrawer", () => {
    appStoreActions.upsertVerificationReceipt(makeReceipt());

    const htmlZh = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskArtifactDrawer, {
          task: makeTask(),
          events: [],
          onClose: () => {},
          onRefreshEvents: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onDeleteTask: () => {},
          onQuoteToMaster: () => {},
        }),
      })
    );

    expect(htmlZh).toContain('data-testid="atomic-merge-cleanup-btn"');
    expect(htmlZh).toContain("合并并清理");
    expect(htmlZh).toContain("验证通过");

    const htmlEn = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(TaskArtifactDrawer, {
          task: makeTask(),
          events: [],
          onClose: () => {},
          onRefreshEvents: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onQuickMerge: () => {},
          onArchiveTask: () => {},
          onUnarchiveTask: () => {},
          onDeleteTask: () => {},
          onQuoteToMaster: () => {},
        }),
      })
    );

    expect(htmlEn).toContain("Merge &amp; Cleanup");
    expect(htmlEn).toContain("Verified");
  });
});
