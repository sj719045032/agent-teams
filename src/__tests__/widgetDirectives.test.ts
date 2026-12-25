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
      "已发现本地代码仓库。",
      '<ui_cards>[{"type":"repos","root":"~/dev","repos":[{"name":"demo","path":"/tmp/demo"}]}]</ui_cards>',
      '<next_actions>[{"label":"接入全部仓库","prompt":"接入全部发现的仓库","send":true},{"label":"合回主分支","prompt":"把任务合回 main","send":false}]</next_actions>',
    ].join("\n");

    const parsed = parseMessageDirectives(raw);
    expect(parsed.cleanText).toBe("已发现本地代码仓库。");
    expect(parsed.cards).toEqual([
      {
        type: "repos",
        root: "~/dev",
        repos: [{ name: "demo", path: "/tmp/demo" }],
      },
    ]);
    expect(parsed.actions).toEqual([
      { label: "接入全部仓库", prompt: "接入全部发现的仓库", send: true },
      { label: "合回主分支", prompt: "把任务合回 main", send: false },
    ]);
  });

  it("handles case-insensitive tags, single card object, and singleton deduplication", () => {
    const raw = [
      "状态如下：",
      '<UI_CARDS>{"type":"tasks","filter":"active"}</UI_CARDS>',
      '<ui_cards>[{"type":"tasks","filter":"all"},{"type":"projects"},{"type":"repos","root":"~/a"},{"type":"repos","root":"~/b"}]</ui_cards>',
    ].join("\n");

    const parsed = parseMessageDirectives(raw);
    expect(parsed.cleanText).toBe("状态如下：");
    expect(parsed.cards).toHaveLength(3);
    expect(parsed.cards.map((c) => c.type)).toEqual([
      "tasks",
      "projects",
      "repos",
    ]);
    // First singleton wins
    expect(parsed.cards[0].filter).toBe("active");
    expect(parsed.cards[2].root).toBe("~/a");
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

  it("preserves inline code mentions of <next_actions> and <ui_cards> without truncating prose", () => {
    const rawWithTrailing = [
      "不需要改代码。",
      "",
      "底层能力（`send_to_task` 复用原任务和 worktree）已经完备，刚才只是我生成 `<next_actions>` 时的措辞问题。",
      '<next_actions>[{"label":"继续微调","prompt":"续跑原任务","send":true}]</next_actions>',
    ].join("\n");

    const parsed1 = parseMessageDirectives(rawWithTrailing);
    expect(parsed1.cleanText).toBe(
      "不需要改代码。\n\n底层能力（`send_to_task` 复用原任务和 worktree）已经完备，刚才只是我生成 `<next_actions>` 时的措辞问题。"
    );
    expect(parsed1.actions).toEqual([
      { label: "继续微调", prompt: "续跑原任务", send: true },
    ]);

    const rawWithoutTrailing = [
      "确实，只靠模型“记住”在长对话压缩后容易失效。",
      "",
      "- 在 `MASTER_SYSTEM_RULES`（`master.rs`）中加一条硬约束：**同一功能的后续微调、改文案或补测试，只要原可写任务的 worktree 尚未清理，必须优先通过 `send_to_task` 续跑原任务，禁止在 `<next_actions>` 中引导新建 worktree。**",
    ].join("\n");

    const parsed2 = parseMessageDirectives(rawWithoutTrailing);
    expect(parsed2.cleanText).toBe(rawWithoutTrailing);
    expect(parsed2.actions).toEqual([]);

    const rawInlineExample =
      '不要在正文里手写 `<ui_cards>[{"type":"tasks"}]</ui_cards>`，也不要写 ``<next_actions>`` 标签。';
    const parsed3 = parseMessageDirectives(rawInlineExample);
    expect(parsed3.cleanText).toBe(rawInlineExample);
    expect(parsed3.cards).toEqual([]);
    expect(parsed3.actions).toEqual([]);
  });

  it("preserves unbackticked prose mentions and fenced code blocks while stripping real directives", () => {
    const rawPlainProse = [
      "禁止在 <next_actions> 中引导新建 worktree，也不要随意加 <ui_cards> 标签。",
      '<next_actions>[{"label":"执行修改","prompt":"续跑原任务","send":true}]</next_actions>',
    ].join("\n");

    const parsedPlain = parseMessageDirectives(rawPlainProse);
    expect(parsedPlain.cleanText).toBe(
      "禁止在 <next_actions> 中引导新建 worktree，也不要随意加 <ui_cards> 标签。"
    );
    expect(parsedPlain.actions).toEqual([
      { label: "执行修改", prompt: "续跑原任务", send: true },
    ]);

    const rawCodeBlock = [
      "规则示例：",
      "```rust",
      'const RULE: &str = "末尾附 <next_actions>[{\\"label\\":\\"A\\"}]</next_actions>";',
      "```",
      '<next_actions>[{"label":"确认","prompt":"继续","send":true}]</next_actions>',
    ].join("\n");

    const parsedCode = parseMessageDirectives(rawCodeBlock);
    expect(parsedCode.cleanText).toBe(
      [
        "规则示例：",
        "```rust",
        'const RULE: &str = "末尾附 <next_actions>[{\\"label\\":\\"A\\"}]</next_actions>";',
        "```",
      ].join("\n")
    );
    expect(parsedCode.actions).toEqual([
      { label: "确认", prompt: "继续", send: true },
    ]);
  });

  it("extracts and strips directive-only fenced code blocks and guards streaming edge cases", () => {
    const rawFencedDirective = [
      "任务状态如下：",
      "```json",
      '<ui_cards>[{"type":"tasks","filter":"active"}]</ui_cards>',
      "```",
      "```",
      '<next_actions>[{"label":"查看","prompt":"查看详情","send":true}]</next_actions>',
      "```",
    ].join("\n");

    const parsed = parseMessageDirectives(rawFencedDirective);
    expect(parsed.cleanText).toBe("任务状态如下：");
    expect(parsed.cards).toEqual([{ type: "tasks", filter: "active" }]);
    expect(parsed.actions).toEqual([
      { label: "查看", prompt: "查看详情", send: true },
    ]);

    // Streaming inline backtick mention should not be cut mid-tag
    expect(parseMessageDirectives("禁止在 `<next_").cleanText).toBe(
      "禁止在 `<next_"
    );
    // Streaming unclosed directive fence is hidden, while normal code fence is preserved
    expect(
      parseMessageDirectives('状态如下：\n```json\n<next_actions>[{"label":"A"').cleanText
    ).toBe("状态如下：");
    expect(
      parseMessageDirectives("示例代码：\n```ts\nconst x = 1;").cleanText
    ).toBe("示例代码：\n```ts\nconst x = 1;");

    // Stray unclosed backtick in an earlier paragraph does not prevent stripping trailing directive
    const strayBacktick = [
      "前文漏了一个反引号 `foo",
      "",
      "正文结束。",
      '<next_actions>[{"label":"继续","prompt":"继续","send":true}]</next_actions>',
    ].join("\n");
    const parsedStray = parseMessageDirectives(strayBacktick);
    expect(parsedStray.cleanText).toBe("前文漏了一个反引号 `foo\n\n正文结束。");
    expect(parsedStray.actions).toEqual([
      { label: "继续", prompt: "继续", send: true },
    ]);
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
    expect(getWidgetLifecycle("repos")).toBe("snapshot");
    expect(getWidgetLifecycle("unknown_legacy")).toBe("snapshot");

    const owners = computeLatestSingletonOwners([
      {
        id: "m1",
        role: "assistant",
        content: '旧任务列表<ui_cards>[{"type":"tasks"}]</ui_cards>',
      },
      {
        id: "m2",
        role: "assistant",
        content: '项目列表<ui_cards>[{"type":"projects"},{"type":"repos","root":"~"}]</ui_cards>',
      },
      {
        id: "m3",
        role: "assistant",
        content: '最新任务列表<ui_cards>[{"type":"tasks"}]</ui_cards>',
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
        content: '用户贴了<ui_cards>[{"type":"tasks"},{"type":"projects"}]</ui_cards>',
      },
    ]);

    expect(owners).toEqual({
      tasks: "m3",
      projects: "m2",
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
