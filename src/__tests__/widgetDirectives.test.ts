import { describe, expect, it } from "vitest";
import {
  computeLatestSingletonOwners,
  getWidgetLifecycle,
  parseMessageDirectives,
} from "../components/widgets/widgetDirectives";
import {
  humanizeActionPrompt,
  splitCardLeadAndVerbose,
} from "../components/masterChatUtils";
import type { Task } from "../types";

describe("parseMessageDirectives", () => {
  it("extracts valid <ui_cards> and <next_actions> and strips them from cleanText", () => {
    const raw = [
      "已打开最新代码变更摘要。",
      '<ui_cards>[{"type":"diff","projectId":"p1","filesCount":3}]</ui_cards>',
      '<next_actions>[{"label":"查看完整 Diff","prompt":"打开 p1 完整 diff","send":true},{"label":"合回主分支","prompt":"把任务合回 main","send":false}]</next_actions>',
    ].join("\n");

    const parsed = parseMessageDirectives(raw);
    expect(parsed.cleanText).toBe("已打开最新代码变更摘要。");
    expect(parsed.cards).toEqual([
      { type: "diff", projectId: "p1", filesCount: 3 },
    ]);
    expect(parsed.actions).toEqual([
      { label: "查看完整 Diff", prompt: "打开 p1 完整 diff", send: true },
      { label: "合回主分支", prompt: "把任务合回 main", send: false },
    ]);
  });

  it("handles case-insensitive tags, single card object, and singleton deduplication", () => {
    const raw = [
      "状态如下：",
      '<UI_CARDS>{"type":"tasks","filter":"active"}</UI_CARDS>',
      '<ui_cards>[{"type":"tasks","filter":"all"},{"type":"projects"},{"type":"diff","projectId":"a"},{"type":"diff","projectId":"b"}]</ui_cards>',
    ].join("\n");

    const parsed = parseMessageDirectives(raw);
    expect(parsed.cleanText).toBe("状态如下：");
    expect(parsed.cards).toHaveLength(4);
    expect(parsed.cards.map((c) => c.type)).toEqual([
      "tasks",
      "projects",
      "diff",
      "diff",
    ]);
    // First singleton wins
    expect(parsed.cards[0].filter).toBe("active");
  });

  it("caps next_actions to 3 items, clamps label to 20 chars, and defaults send=true", () => {
    const raw = [
      "完成。",
      '<next_actions>[' +
        '{"label":"  1234567890123456789012345  ","prompt":"p1"},' +
        '{"label":"Second","prompt":"p2","send":false},' +
        '{"label":"Third","prompt":"p3","send":true},' +
        '{"label":"Fourth","prompt":"p4"},' +
        '{"label":"","prompt":"empty-label"}' +
        "]</next_actions>",
    ].join("\n");

    const parsed = parseMessageDirectives(raw);
    expect(parsed.actions).toHaveLength(3);
    expect(parsed.actions[0]).toEqual({
      label: "12345678901234567890",
      prompt: "p1",
      send: true,
    });
    expect(parsed.actions[1].send).toBe(false);
    expect(parsed.actions[2].label).toBe("Third");
  });

  it("hides partial or unclosed directive tags during streaming", () => {
    expect(parseMessageDirectives("正在汇总<").cleanText).toBe("正在汇总");
    expect(parseMessageDirectives("正在汇总<u").cleanText).toBe("正在汇总");
    expect(parseMessageDirectives("正在汇总<ui_").cleanText).toBe("正在汇总");
    expect(parseMessageDirectives("正在汇总<ui_cards>[{\"type\":\"tasks").cleanText).toBe(
      "正在汇总"
    );
    expect(parseMessageDirectives("正在汇总<n").cleanText).toBe("正在汇总");
    expect(parseMessageDirectives("正在汇总<next_").cleanText).toBe("正在汇总");
    expect(
      parseMessageDirectives('正在汇总<next_actions>[{"label":"下一步"').cleanText
    ).toBe("正在汇总");
    // Unrelated `<` (like comparison) is preserved
    expect(parseMessageDirectives("耗时 < 100ms").cleanText).toBe("耗时 < 100ms");
  });

  it("gracefully ignores malformed JSON inside directive blocks", () => {
    const raw = [
      "主回复内容",
      "<ui_cards>{not valid json</ui_cards>",
      "<next_actions>[broken, json]</next_actions>",
    ].join("\n");

    const parsed = parseMessageDirectives(raw);
    expect(parsed.cleanText).toBe("主回复内容");
    expect(parsed.cards).toEqual([]);
    expect(parsed.actions).toEqual([]);
  });
});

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
  it("tracks only the newest message ID per live-singleton widget and ignores snapshots & user messages", () => {
    expect(getWidgetLifecycle("tasks")).toBe("live-singleton");
    expect(getWidgetLifecycle("projects")).toBe("live-singleton");
    expect(getWidgetLifecycle("settings")).toBe("live-singleton");
    expect(getWidgetLifecycle("diff")).toBe("snapshot");
    expect(getWidgetLifecycle("git_log")).toBe("snapshot");
    expect(getWidgetLifecycle("repos")).toBe("snapshot");

    const owners = computeLatestSingletonOwners([
      {
        id: "m1",
        role: "assistant",
        content: '旧任务列表<ui_cards>[{"type":"tasks"}]</ui_cards>',
      },
      {
        id: "m2",
        role: "assistant",
        content: '项目列表<ui_cards>[{"type":"projects"},{"type":"diff","projectId":"p1"}]</ui_cards>',
      },
      {
        id: "m3",
        role: "assistant",
        content: '最新任务列表<ui_cards>[{"type":"tasks"},{"type":"settings"}]</ui_cards>',
      },
      {
        id: "m4",
        role: "system_event",
        content: '后台汇报<ui_cards>[{"type":"tasks"}]</ui_cards>',
        relatedTaskIds: ["t1"],
      },
      {
        id: "m5",
        role: "user",
        content: '用户贴了<ui_cards>[{"type":"tasks"},{"type":"settings"}]</ui_cards>',
      },
    ]);

    expect(owners).toEqual({
      tasks: "m3",
      projects: "m2",
      settings: "m3",
    });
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
          mode: "plan",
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
