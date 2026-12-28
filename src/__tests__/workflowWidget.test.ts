import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { appStoreActions } from "../store/appStore";
import { WorkflowWidget } from "../components/widgets/WorkflowWidget";
import {
  computeLatestSingletonOwners,
  getWidgetLifecycle,
  isRegisteredWidgetType,
} from "../components/widgets/widgetDirectives";
import type { WorkflowRun } from "../types";

const SAMPLE_RUN: WorkflowRun = {
  id: "wf-run-1",
  projectId: "proj-1",
  sessionId: "sess-1",
  goal: "修复验证门禁并自动交付",
  autonomyLevel: "milestone",
  status: "awaiting_gate",
  currentStepIndex: 2,
  maxHops: 5,
  hopsUsed: 2,
  checkpointPolicy: "milestone",
  runbookId: null,
  createdAt: 1_700_000_000_000,
  updatedAt: 1_700_000_010_000,
  steps: [
    {
      id: "step-1",
      workflowRunId: "wf-run-1",
      stepIndex: 0,
      name: "调研",
      kind: "research",
      status: "passed",
      linkedTaskId: "task-research-1",
      linkedTeamId: null,
      verificationReceiptId: null,
      onFailure: "pause",
      retriesUsed: 0,
      maxRetries: 2,
      command: null,
      irreversible: false,
      summary: "定位根因完成",
      createdAt: 1_700_000_000_000,
      updatedAt: 1_700_000_002_000,
    },
    {
      id: "step-2",
      workflowRunId: "wf-run-1",
      stepIndex: 1,
      name: "写审",
      kind: "team_review",
      status: "passed",
      linkedTaskId: null,
      linkedTeamId: "team-review-1",
      verificationReceiptId: null,
      onFailure: "retry",
      retriesUsed: 0,
      maxRetries: 2,
      command: null,
      irreversible: false,
      summary: "写审闭环通过",
      createdAt: 1_700_000_002_000,
      updatedAt: 1_700_000_006_000,
    },
    {
      id: "step-3",
      workflowRunId: "wf-run-1",
      stepIndex: 2,
      name: "发布闸门",
      kind: "release_checkpoint",
      status: "awaiting_gate",
      linkedTaskId: null,
      linkedTeamId: null,
      verificationReceiptId: "rcpt-1",
      onFailure: "pause",
      retriesUsed: 0,
      maxRetries: 0,
      command: "pnpm run release:local -- --create-tag",
      irreversible: true,
      summary: "等待确认",
      createdAt: 1_700_000_006_000,
      updatedAt: 1_700_000_010_000,
    },
  ],
};

afterEach(() => {
  appStoreActions.resetStore();
});

describe("WorkflowWidget & widgetDirectives registration", () => {
  it("registers workflows (and workflow alias) as live-singleton widget types", () => {
    expect(isRegisteredWidgetType("workflows")).toBe(true);
    expect(getWidgetLifecycle("workflows")).toBe("live-singleton");
    expect(isRegisteredWidgetType("workflow")).toBe(true);
    expect(getWidgetLifecycle("workflow")).toBe("live-singleton");

    const owners = computeLatestSingletonOwners([
      { id: "m1", role: "assistant", uiCards: [{ type: "workflows" }] },
      { id: "m2", role: "assistant", uiCards: [{ type: "workflows" }] },
    ]);
    expect(owners).toEqual({ workflows: "m2" });
  });

  it("renders pipeline step chips, status badges, hop counters, and control buttons from appStore", () => {
    const pausedRun: WorkflowRun = {
      ...SAMPLE_RUN,
      id: "wf-run-2",
      goal: "Paused pipeline",
      status: "paused",
      updatedAt: 1_700_000_005_000,
    };
    const runningRun: WorkflowRun = {
      ...SAMPLE_RUN,
      id: "wf-run-3",
      goal: "Running pipeline",
      status: "running",
      updatedAt: 1_700_000_020_000,
    };
    appStoreActions.setWorkflowRuns([SAMPLE_RUN, pausedRun, runningRun]);

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(WorkflowWidget, {
          card: { type: "workflow" },
          ctx: {
            onInspectTask: () => {},
            onOpenTeamBoard: () => {},
          } as never,
        }),
      })
    );

    expect(html).toContain("自动化流水线");
    expect(html).toContain("修复验证门禁并自动交付");
    expect(html).toContain("待闸门确认");
    expect(html).toContain("推进中");
    expect(html).toContain("已暂停");
    expect(html).toContain("调研");
    expect(html).toContain("写审");
    expect(html).toContain("发布闸门");
    expect(html).toContain("续推 2/5");
    expect(html).toContain("暂停");
    expect(html).toContain("继续");
    expect(html).toContain("取消");
  });

  it("renders empty state when no workflow runs match", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(WorkflowWidget, {
          card: { type: "workflow" },
          ctx: {} as never,
        }),
      })
    );

    expect(html).toContain("Workflow Pipelines");
    expect(html).toContain("No active multi-stage workflows");
  });
});
