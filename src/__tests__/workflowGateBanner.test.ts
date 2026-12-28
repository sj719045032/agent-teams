import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { ApprovalBanner } from "../components/ApprovalBanner";
import {
  extractGateMetadata,
  parseGateOverridesJson,
} from "../components/WorkflowGateCard";
import type { PendingApproval } from "../types";

function makeWorkflowGateApproval(
  overrides: Partial<PendingApproval> = {}
): PendingApproval {
  return {
    approvalId: "gate-1",
    taskId: "task-release-1",
    projectName: "agent-teams",
    taskTitle: "Release v0.2.0",
    provider: "agy",
    toolName: "workflow_gate",
    kind: "workflow_gate",
    interactionType: "workflow_gate",
    workflowRunId: "wf-run-release",
    workflowStepId: "wf-step-commit",
    title: "Release Desktop v0.2.0",
    detail: "All 5 verification gates passed and dry-run succeeded.",
    gateMetadata: {
      runbookName: "Release Desktop",
      targetVersion: "v0.2.0",
      summary: "All 5 verification gates passed and dry-run bundle verified.",
      irreversible: true,
      prepareSteps: [
        { name: "Sync versions across 4 files", status: "passed" },
        { name: "Dry-run signed bundle", status: "passed" },
      ],
      verificationReceipts: [
        {
          command: "pnpm test && cargo test",
          passed: true,
          durationMs: 14200,
          headCommitSha: "abcdef1234567890",
        },
      ],
      dryRunArtifacts: ["Baton_0.2.0_aarch64.dmg", "latest.json"],
      commitCommand: "pnpm run release:local -- --create-tag",
      params: { version: "0.2.0", createTag: true },
    },
    createdAt: 1_700_000_000_000,
    ...overrides,
  };
}

describe("WorkflowGateCard helpers", () => {
  it("extracts structured gate metadata cleanly", () => {
    const meta = extractGateMetadata(makeWorkflowGateApproval());
    expect(meta.title).toBe("Release Desktop");
    expect(meta.targetVersion).toBe("v0.2.0");
    expect(meta.irreversible).toBe(true);
    expect(meta.prepareSteps).toHaveLength(2);
    expect(meta.verificationReceipts).toHaveLength(1);
    expect(meta.verificationReceipts[0].passed).toBe(true);
    expect(meta.dryRunArtifacts).toEqual([
      "Baton_0.2.0_aarch64.dmg",
      "latest.json",
    ]);
    expect(meta.commitCommand).toBe("pnpm run release:local -- --create-tag");
    expect(meta.editableParams).toEqual({ version: "0.2.0", createTag: true });
  });

  it("validates JSON object parameter overrides strictly", () => {
    expect(parseGateOverridesJson("")).toEqual({ ok: true, value: {} });
    expect(parseGateOverridesJson('{"version": "0.2.1"}')).toEqual({
      ok: true,
      value: { version: "0.2.1" },
    });
    expect(parseGateOverridesJson("[1, 2, 3]")).toEqual({ ok: false });
    expect(parseGateOverridesJson('"plain string"')).toEqual({ ok: false });
    expect(parseGateOverridesJson("{invalid")).toEqual({ ok: false });
  });
});

describe("ApprovalBanner workflow_gate three-state card", () => {
  it("renders structured release gate details and all 3 recovery actions in zh-CN and en-US", () => {
    const gateApproval = makeWorkflowGateApproval();

    const htmlZh = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(ApprovalBanner, {
          approvals: [gateApproval],
          onResolve: async () => {},
          onInspectTask: () => {},
        }),
      })
    );

    expect(htmlZh).toContain('data-testid="workflow-gate-card"');
    expect(htmlZh).toContain("关键里程碑发布闸门");
    expect(htmlZh).toContain("不可逆边界 · 必须人工确认");
    expect(htmlZh).toContain("v0.2.0");
    expect(htmlZh).toContain("Sync versions across 4 files");
    expect(htmlZh).toContain("Baton_0.2.0_aarch64.dmg");
    expect(htmlZh).toContain("pnpm run release:local -- --create-tag");
    expect(htmlZh).toContain("批准并继续");
    expect(htmlZh).toContain("修改参数后继续");
    expect(htmlZh).toContain("到此为止");
    expect(htmlZh).not.toContain("本任务全部允许");

    const htmlEn = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(ApprovalBanner, {
          approvals: [gateApproval],
          onResolve: async () => {},
          onInspectTask: () => {},
        }),
      })
    );

    expect(htmlEn).toContain("Release &amp; Milestone Checkpoint Gate");
    expect(htmlEn).toContain("Irreversible Checkpoint · Approval Required");
    expect(htmlEn).toContain("Approve &amp; Continue");
    expect(htmlEn).toContain("Edit Parameters &amp; Continue");
    expect(htmlEn).toContain("Stop Here");
  });
});
