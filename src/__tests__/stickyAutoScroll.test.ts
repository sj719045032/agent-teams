import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  computeDistanceToBottom,
  nextStickyState,
} from "../hooks/useStickyAutoScroll";
import { TaskArtifactDrawer } from "../components/TaskArtifactDrawer";
import {
  resetScrollContainerToTop,
  resolveTaskDrawerScrollMode,
  shouldEnableTaskDrawerStickyAutoScroll,
} from "../components/task-drawer/taskDrawerUtils";
import type { Task, TaskEvent } from "../types";

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-scroll-1",
    projectId: overrides.projectId ?? "proj-1",
    projectName: overrides.projectName ?? "agent-teams",
    title: overrides.title ?? "Verify drawer scroll behavior",
    prompt: overrides.prompt ?? "Produce a detailed summary report",
    status: overrides.status ?? "done",
    mode: overrides.mode ?? "auto",
    model: overrides.model ?? "",
    provider: overrides.provider ?? "agy",
    isolationType: overrides.isolationType ?? "worktree",
    workdir: overrides.workdir ?? "/tmp/wt",
    branchName: overrides.branchName ?? "fix/summary-scroll-top",
    baseBranch: overrides.baseBranch ?? "main",
    agyConversationId: overrides.agyConversationId ?? null,
    latestStepText: overrides.latestStepText ?? "",
    finalSummary:
      overrides.finalSummary ??
      "# Summary\n\nLong conclusion content that should start reading from the top.",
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

function renderDrawer(
  task: Task,
  events: TaskEvent[] = [],
  initialTab?: "summary" | "timeline" | "swarm" | "diff"
): string {
  return renderToStaticMarkup(
    React.createElement(I18nProvider, {
      initialLocale: "zh-CN",
      children: React.createElement(TaskArtifactDrawer, {
        task,
        events,
        initialTab,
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
}

describe("useStickyAutoScroll state machine", () => {
  it("never disengages stickiness when content height jumps (cards/images/streaming)", () => {
    // Scroll container was sticky at scrollTop=800; a tall card mounted so distToBottom jumped to 420px
    // without the user scrolling up (nextScrollTop === prevScrollTop).
    const next = nextStickyState({
      prevSticky: true,
      prevScrollTop: 800,
      nextScrollTop: 800,
      distToBottom: 420,
      programmatic: false,
    });
    expect(next).toBe(true);
  });

  it("disengages stickiness immediately when user actively scrolls upward", () => {
    const next = nextStickyState({
      prevSticky: true,
      prevScrollTop: 800,
      nextScrollTop: 720,
      distToBottom: 160,
      programmatic: false,
    });
    expect(next).toBe(false);
  });

  it("re-engages stickiness once user scrolls back near the bottom", () => {
    const next = nextStickyState({
      prevSticky: false,
      prevScrollTop: 600,
      nextScrollTop: 860,
      distToBottom: 30,
      programmatic: false,
    });
    expect(next).toBe(true);
  });

  it("ignores intermediate scroll events during programmatic smooth scroll", () => {
    // Mid-flight smooth scroll reports distToBottom > threshold and even slight bounce
    const next = nextStickyState({
      prevSticky: true,
      prevScrollTop: 500,
      nextScrollTop: 480,
      distToBottom: 300,
      programmatic: true,
    });
    expect(next).toBe(true);
  });

  it("computes non-negative distance to bottom safely", () => {
    expect(computeDistanceToBottom(1000, 600, 400)).toBe(0);
    expect(computeDistanceToBottom(1200, 600, 400)).toBe(200);
    expect(computeDistanceToBottom(300, 100, 400)).toBe(0);
  });
});

describe("TaskArtifactDrawer tab scroll strategy", () => {
  it("anchors summary tab to top and enables sticky auto-scroll only for timeline tab", () => {
    expect(resolveTaskDrawerScrollMode("summary")).toBe("top");
    expect(resolveTaskDrawerScrollMode("timeline")).toBe("sticky-bottom");
    expect(resolveTaskDrawerScrollMode("diff")).toBe("none");
    expect(resolveTaskDrawerScrollMode("swarm")).toBe("none");

    expect(shouldEnableTaskDrawerStickyAutoScroll("summary")).toBe(false);
    expect(shouldEnableTaskDrawerStickyAutoScroll("timeline")).toBe(true);
    expect(shouldEnableTaskDrawerStickyAutoScroll("diff")).toBe(false);
    expect(shouldEnableTaskDrawerStickyAutoScroll("swarm")).toBe(false);
  });

  it("resets scroll container scrollTop to 0 and safely ignores nullish elements", () => {
    const container = { scrollTop: 640 };
    resetScrollContainerToTop(container);
    expect(container.scrollTop).toBe(0);

    expect(() => resetScrollContainerToTop(null)).not.toThrow();
    expect(() => resetScrollContainerToTop(undefined)).not.toThrow();
  });

  it("renders dedicated summary scroll container (not timeline sticky container) when opening a completed task", () => {
    const html = renderDrawer(makeTask({ status: "done" }));
    expect(html).toContain('data-testid="task-summary-scroll-container"');
    expect(html).not.toContain('data-testid="task-timeline-scroll-container"');
  });

  it("renders timeline sticky scroll container by default when opening a running task", () => {
    const html = renderDrawer(
      makeTask({
        status: "running",
        latestStepText: "Running vitest",
      })
    );
    expect(html).toContain('data-testid="task-timeline-scroll-container"');
    expect(html).not.toContain('data-testid="task-summary-scroll-container"');
  });

  it("keeps summary tab on top-anchored container even when inspecting a running task on summary tab", () => {
    const html = renderDrawer(
      makeTask({
        status: "running",
        finalSummary: "Streaming partial output",
      }),
      [],
      "summary"
    );
    expect(html).toContain('data-testid="task-summary-scroll-container"');
    expect(html).not.toContain('data-testid="task-timeline-scroll-container"');
  });

  it("renders timeline sticky container when explicitly opening timeline tab on a completed task", () => {
    const html = renderDrawer(makeTask({ status: "done" }), [], "timeline");
    expect(html).toContain('data-testid="task-timeline-scroll-container"');
    expect(html).not.toContain('data-testid="task-summary-scroll-container"');
  });
});
