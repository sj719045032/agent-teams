import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { CollapsibleWidgetShell } from "../components/widgets/CollapsibleWidgetShell";
import { SessionsWidget } from "../components/widgets/SessionsWidget";
import {
  computeLatestSingletonOwners,
  getScopedTasksCardIds,
  getWidgetCardLifecycle,
  getWidgetLifecycle,
  isRegisteredWidgetType,
  isScopedTasksCard,
  shouldSuppressUiCard,
} from "../components/widgets/widgetDirectives";
import {
  humanizeActionPrompt,
  splitCardLeadAndVerbose,
} from "../components/masterChatUtils";
import type { Task } from "../types";

describe("splitCardLeadAndVerbose", () => {
  it("returns null for empty or concise text without lists/tables", () => {
    expect(splitCardLeadAndVerbose("")).toBeNull();
    expect(splitCardLeadAndVerbose("   \n  ")).toBeNull();
    expect(splitCardLeadAndVerbose("已为你列出当前所有任务。")).toBeNull();
    expect(
      splitCardLeadAndVerbose("第一行简介。\n第二行补充。\n第三行结束。")
    ).toBeNull();
  });

  it("extracts short lead line when followed by verbose bulleted list", () => {
    const text = [
      "当前共有 3 个已接入项目：",
      "- agent-teams (main)",
      "- web-client (dev)",
      "- api-server (main)",
    ].join("\n");

    expect(splitCardLeadAndVerbose(text)).toEqual({
      lead: "当前共有 3 个已接入项目：",
      hasLead: true,
    });

    const singleBullet = "已找到 1 条历史归档会话：\n- 我看结论是不是不完整啊（459 条）";
    expect(splitCardLeadAndVerbose(singleBullet)).toEqual({
      lead: "已找到 1 条历史归档会话：",
      hasLead: true,
    });
  });

  it("returns empty lead when message begins immediately with a list or table", () => {
    const listOnly = [
      "1. 第一项任务正在运行",
      "2. 第二项任务已完成",
      "3. 第三项任务排队中",
    ].join("\n");
    expect(splitCardLeadAndVerbose(listOnly)).toEqual({
      lead: "",
      hasLead: false,
    });

    const tableOnly = [
      "| 项目 | 状态 |",
      "| --- | --- |",
      "| demo | running |",
    ].join("\n");
    expect(splitCardLeadAndVerbose(tableOnly)).toEqual({
      lead: "",
      hasLead: false,
    });
  });

  it("detects markdown table preceded by a concise lead sentence", () => {
    const text = [
      "以下是最新遥测统计摘要：",
      "| Provider | Runs |",
      "| --- | --- |",
      "| agy | 12 |",
    ].join("\n");

    expect(splitCardLeadAndVerbose(text)).toEqual({
      lead: "以下是最新遥测统计摘要：",
      hasLead: true,
    });
  });

  it("suppresses lead when first line exceeds 140 characters", () => {
    const longLead = "a".repeat(150);
    const text = `${longLead}\n- item 1\n- item 2`;
    expect(splitCardLeadAndVerbose(text)).toEqual({
      lead: "",
      hasLead: false,
    });
  });
});

describe("computeLatestSingletonOwners", () => {
  it("tracks only the newest message ID per live-singleton widget from structured uiCards", () => {
    expect(isRegisteredWidgetType("tasks")).toBe(true);
    expect(isRegisteredWidgetType("sessions")).toBe(true);
    expect(isRegisteredWidgetType("settings")).toBe(false);
    expect(getWidgetLifecycle("tasks")).toBe("live-singleton");
    expect(getWidgetLifecycle("projects")).toBe("live-singleton");
    expect(getWidgetLifecycle("repos")).toBe("snapshot");
    expect(getWidgetLifecycle("sessions")).toBe("snapshot");
    expect(getWidgetLifecycle("unknown_legacy")).toBe("snapshot");

    const owners = computeLatestSingletonOwners([
      {
        id: "m1",
        role: "assistant",
        uiCards: [{ type: "tasks" }],
      },
      {
        id: "m2",
        role: "assistant",
        uiCards: [{ type: "projects" }, { type: "repos", root: "~" }],
      },
      {
        id: "m3",
        role: "assistant",
        uiCards: [{ type: "tasks" }],
      },
      {
        id: "m4",
        role: "system_event",
        uiCards: [{ type: "tasks" }],
        relatedTaskIds: ["t1"],
      },
      {
        id: "m5",
        role: "user",
        uiCards: [{ type: "tasks" }, { type: "projects" }],
      },
    ]);

    expect(owners).toEqual({
      tasks: "m3",
      projects: "m2",
    });
  });

  it("treats scoped tasks cards as non-singleton snapshots that never steal or collapse global tasks ownership", () => {
    expect(getScopedTasksCardIds({ type: "tasks", taskIds: ["t1", "t2"] })).toEqual([
      "t1",
      "t2",
    ]);
    expect(getScopedTasksCardIds({ type: "tasks", ids: "t1, t2, t1" })).toEqual([
      "t1",
      "t2",
    ]);
    expect(isScopedTasksCard({ type: "tasks", taskIds: ["t1"] })).toBe(true);
    expect(isScopedTasksCard({ type: "tasks", filter: "active" })).toBe(false);
    expect(getWidgetCardLifecycle({ type: "tasks", taskIds: ["t1"] })).toBe(
      "snapshot"
    );
    expect(getWidgetCardLifecycle({ type: "tasks", filter: "active" })).toBe(
      "live-singleton"
    );

    // Scoped tasks card is NOT suppressed even when message also has related entities or is system_event
    expect(
      shouldSuppressUiCard(
        { type: "tasks", taskIds: ["t1"] },
        { role: "assistant", hasRelatedEntities: true }
      )
    ).toBe(false);
    expect(
      shouldSuppressUiCard(
        { type: "tasks", taskIds: ["t1"] },
        { role: "system_event", hasRelatedEntities: true }
      )
    ).toBe(false);
    // Unscoped global tasks card IS suppressed when message already has related entities
    expect(
      shouldSuppressUiCard(
        { type: "tasks", filter: "active" },
        { role: "assistant", hasRelatedEntities: true }
      )
    ).toBe(true);

    const owners = computeLatestSingletonOwners([
      {
        id: "m1",
        role: "assistant",
        uiCards: [{ type: "tasks", filter: "active" }],
      },
      {
        id: "m2",
        role: "assistant",
        relatedTaskIds: ["team:tm-1"],
        uiCards: [{ type: "tasks", taskIds: ["t1", "t2"] }],
      },
      {
        id: "m3",
        role: "assistant",
        uiCards: [{ type: "workflow" }],
      },
      {
        id: "m4",
        role: "assistant",
        uiCards: [{ type: "workflows" }],
      },
    ]);

    expect(owners).toEqual({
      tasks: "m1",
      workflows: "m4",
    });

    // When taskMap/teamMap are supplied, deleted relatedTaskIds do not block an unscoped tasks card
    const ownersWithDeletedRef = computeLatestSingletonOwners(
      [
        {
          id: "m1",
          role: "assistant",
          uiCards: [{ type: "tasks", filter: "active" }],
        },
        {
          id: "m2",
          role: "assistant",
          relatedTaskIds: ["deleted-task-id"],
          uiCards: [{ type: "tasks", filter: "active" }],
        },
      ],
      new Map(),
      new Map()
    );
    expect(ownersWithDeletedRef).toEqual({ tasks: "m2" });
  });
});

describe("humanizeActionPrompt", () => {
  it("replaces raw task and team UUIDs with human-readable titles", () => {
    const taskId = "2048725d-e2c6-44d5-8922-3e0b285e3c54";
    const taskMap = new Map<string, Task>([
      [
        taskId,
        {
          id: taskId,
          projectId: "p1",
          projectName: "agent-teams",
          title: "盘点 package.json 脚本",
          prompt: "",
          status: "done",
          mode: "auto",
          model: "",
          provider: "codex",
          isolationType: "worktree",
          workdir: "/tmp",
          branchName: null,
          baseBranch: null,
          agyConversationId: null,
          latestStepText: "",
          finalSummary: null,
          errorMessage: null,
          waitingReason: null,
          totalTokens: 0,
          diffFilesCount: 0,
          diffAdditions: 0,
          diffDeletions: 0,
          lastActivityAt: 1,
          createdAt: 1,
          updatedAt: 1,
        },
      ],
    ]);

    expect(
      humanizeActionPrompt(
        `清理任务 ${taskId} 的 worktree 并归档`,
        taskMap,
        [],
        "zh-CN"
      )
    ).toBe("清理任务 「盘点 package.json 脚本」 的 worktree 并归档");
    expect(
      humanizeActionPrompt(`Archive task ${taskId}`, taskMap, [], "en-US")
    ).toBe('Archive task "盘点 package.json 脚本"');
  });
});

describe("CollapsibleWidgetShell and SessionsWidget SSR contracts", () => {
  it("hides card body cleanly when collapsed and shows it when expanded", () => {
    const expandedHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(
          CollapsibleWidgetShell,
          {
            icon: React.createElement("span", null, "I"),
            title: "已接入项目",
            badge: 6,
          },
          React.createElement("div", null, "BODY_MARKER")
        ),
      })
    );
    expect(expandedHtml).toContain('data-widget-collapsed="false"');
    expect(expandedHtml).toContain("BODY_MARKER");
    expect(expandedHtml).toContain("收起");

    const collapsedHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(
          CollapsibleWidgetShell,
          {
            icon: React.createElement("span", null, "I"),
            title: "已接入项目",
            badge: 6,
            defaultCollapsed: true,
          },
          React.createElement("div", null, "BODY_MARKER")
        ),
      })
    );
    expect(collapsedHtml).toContain('data-widget-collapsed="true"');
    expect(collapsedHtml).not.toContain("BODY_MARKER");
    expect(collapsedHtml).toContain("展开");
  });

  it("renders recalled archived sessions with 1-click Restore button", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(SessionsWidget, {
          card: {
            type: "sessions",
            query: "签名",
            sessions: [
              {
                sessionId: "sess-459",
                title: "我看结论是不是不完整啊",
                summary: "讨论了签名方案与自动压缩策略",
                messageCount: 459,
                archivedAt: Date.now() - 120_000,
              },
            ],
          },
          ctx: {} as never,
        }),
      })
    );
    expect(html).toContain("历史归档会话");
    expect(html).toContain("我看结论是不是不完整啊");
    expect(html).toContain("459 条记录");
    expect(html).toContain("恢复会话");
  });
});
