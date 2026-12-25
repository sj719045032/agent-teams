import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider, createTranslator } from "../i18n";
import {
  TaskArtifactDrawer,
  resolveWritableUpgradeMode,
} from "../components/TaskArtifactDrawer";
import { ApprovalBanner } from "../components/ApprovalBanner";
import { AgentTimeline } from "../components/AgentTimeline";
import type { PendingApproval, Task, TaskEvent } from "../types";

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-plan-1",
    projectId: overrides.projectId ?? "proj-1",
    projectName: overrides.projectName ?? "agent-teams",
    title: overrides.title ?? "排查事件丢失",
    prompt: overrides.prompt ?? "只读排查为什么历史事件缺失",
    status: overrides.status ?? "done",
    mode: overrides.mode ?? "plan",
    model: overrides.model ?? "",
    provider: overrides.provider ?? "agy",
    isolationType: overrides.isolationType ?? "direct",
    workdir: overrides.workdir ?? "/tmp/repo",
    branchName: overrides.branchName ?? null,
    baseBranch: overrides.baseBranch ?? null,
    agyConversationId: overrides.agyConversationId ?? "sess-1",
    latestStepText: overrides.latestStepText ?? "已完成（只读）",
    finalSummary: overrides.finalSummary ?? "已定位根因",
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

describe("resolveWritableUpgradeMode", () => {
  it("inherits writable global defaults and falls back to accept-edits when default is plan or empty", () => {
    expect(resolveWritableUpgradeMode("turbo")).toBe("turbo");
    expect(resolveWritableUpgradeMode("auto")).toBe("auto");
    expect(resolveWritableUpgradeMode("accept-edits")).toBe("accept-edits");
    expect(resolveWritableUpgradeMode("plan")).toBe("accept-edits");
    expect(resolveWritableUpgradeMode("")).toBe("accept-edits");
    expect(resolveWritableUpgradeMode(undefined)).toBe("accept-edits");
  });
});

describe("TaskArtifactDrawer Plan -> Writable mode switch capsule", () => {
  it("renders the Plan -> Writable / Worktree mode capsule when task.mode === 'plan'", () => {
    const planTask = makeTask({ mode: "plan", status: "done" });
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskArtifactDrawer, {
          task: planTask,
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

    expect(html).toContain("Plan 只读");
    expect(html).toContain("可写执行 · ");
    expect(html).toContain("转独立 Worktree");
    expect(html).toContain("复用原热会话原地执行");
    expect(html).toContain("仅分析规划不改文件");
  });

  it("uses generic execution copy (Execute in Place / 原地执行) for Plan upgrade labels, hints, placeholders, and default prompts", () => {
    const tZh = createTranslator("zh-CN");
    const tEn = createTranslator("en-US");

    expect(tZh("artifactDrawer.planUpgrade.sendInPlace")).toBe("原地执行");
    expect(tZh("artifactDrawer.planUpgrade.inPlacePlaceholder")).toContain("原地执行");
    expect(tZh("artifactDrawer.planUpgrade.inPlacePlaceholder")).not.toContain("修复");
    expect(tZh("artifactDrawer.planUpgrade.inPlacePlaceholder")).not.toContain("排查");
    expect(tZh("artifactDrawer.planUpgrade.worktreePlaceholder")).not.toContain("修复");
    expect(tZh("artifactDrawer.planUpgrade.planHint")).not.toContain("排查");
    expect(tZh("artifactDrawer.planUpgrade.inPlaceHint")).toContain("原地执行");
    expect(tZh("artifactDrawer.planUpgrade.worktreeHint")).not.toContain("排查");
    expect(tZh("artifactDrawer.planUpgrade.defaultInPlacePrompt")).not.toContain("修复");
    expect(tZh("artifactDrawer.planUpgrade.defaultInPlacePrompt")).not.toContain("排查");
    expect(tZh("artifactDrawer.planUpgrade.defaultWorktreePrompt")).not.toContain("修复");
    expect(tZh("artifactDrawer.planUpgrade.defaultWorktreePrompt")).not.toContain("排查");
    expect(
      tZh("artifactDrawer.planUpgrade.worktreePromotedToast", { title: "Demo" })
    ).not.toContain("修复");

    expect(tEn("artifactDrawer.planUpgrade.sendInPlace")).toBe("Execute in Place");
    expect(tEn("artifactDrawer.planUpgrade.inPlacePlaceholder")).toContain(
      "Execute in Place"
    );
    expect(tEn("artifactDrawer.planUpgrade.inPlacePlaceholder").toLowerCase()).not.toContain(
      "fix"
    );
    expect(tEn("artifactDrawer.planUpgrade.worktreePlaceholder").toLowerCase()).not.toContain(
      "fix"
    );
    expect(tEn("artifactDrawer.planUpgrade.planHint").toLowerCase()).not.toContain(
      "investigate"
    );
    expect(tEn("artifactDrawer.planUpgrade.inPlaceHint").toLowerCase()).toContain(
      "execute in place"
    );
    expect(tEn("artifactDrawer.planUpgrade.worktreeHint").toLowerCase()).not.toContain(
      "investigation"
    );
    expect(tEn("artifactDrawer.planUpgrade.defaultInPlacePrompt").toLowerCase()).not.toContain(
      "fix"
    );
    expect(tEn("artifactDrawer.planUpgrade.defaultWorktreePrompt").toLowerCase()).not.toContain(
      "fix"
    );
    expect(
      tEn("artifactDrawer.planUpgrade.worktreePromotedToast", { title: "Demo" }).toLowerCase()
    ).not.toContain("fix");
  });

  it("hides the Plan mode capsule for tasks that are already writable", () => {
    const writableTask = makeTask({ mode: "auto", status: "done" });
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskArtifactDrawer, {
          task: writableTask,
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

    expect(html).not.toContain("转独立 Worktree");
    expect(html).not.toContain("可写执行 · ");
  });
});

describe("ApprovalBanner elevation confirmation card", () => {
  it("renders elevation card with Plan -> Target badge and In-Place / Worktree actions (zh-CN & en-US)", () => {
    const elevationApproval: PendingApproval = {
      approvalId: "elev-1",
      taskId: "task-plan-1",
      projectName: "agent-teams",
      taskTitle: "排查事件丢失",
      provider: "agy",
      taskMode: "plan",
      targetMode: "auto",
      toolName: "plan_to_writable",
      kind: "elevation",
      interactionType: "elevation",
      title: "请求将只读任务升级为可写（auto）",
      detail: "按刚才的排查方案直接修复 App.tsx 竞态问题",
      createdAt: 1_700_000_005_000,
    };

    const htmlZh = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(ApprovalBanner, {
          approvals: [elevationApproval],
          onResolve: async () => {},
          onInspectTask: () => {},
        }),
      })
    );

    expect(htmlZh).toContain("确认升级为可写模式");
    expect(htmlZh).toContain("Plan 只读");
    expect(htmlZh).toContain("Auto");
    expect(htmlZh).toContain("按刚才的排查方案直接修复 App.tsx 竞态问题");
    expect(htmlZh).toContain("允许并原地修复");
    expect(htmlZh).toContain("允许并转 Worktree");
    expect(htmlZh).toContain("拒绝");
    expect(htmlZh).not.toContain("本任务全部允许");

    const htmlEn = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(ApprovalBanner, {
          approvals: [elevationApproval],
          onResolve: async () => {},
          onInspectTask: () => {},
        }),
      })
    );

    expect(htmlEn).toContain("Confirm Upgrade to Writable");
    expect(htmlEn).toContain("Allow &amp; Fix in Place");
    expect(htmlEn).toContain("Allow &amp; Fork Worktree");
  });
});

describe("AgentTimeline mode_upgrade milestone", () => {
  it("renders mode_upgrade event as a clean milestone entry", () => {
    const task = makeTask({ mode: "auto", status: "done" });
    const events: TaskEvent[] = [
      {
        id: 1,
        taskId: task.id,
        eventType: "mode_upgrade",
        stepIndex: null,
        stepType: "auto",
        content: "权限模式已切换：plan → auto",
        createdAt: 1_700_000_002_000,
      },
    ];
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, { task, events }),
      })
    );
    expect(html).toContain("权限模式已切换：plan → auto");
  });
});
