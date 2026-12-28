import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  buildCollapsedMarkdownPreview,
  isTrivialPlainText,
  splitStreamingMarkdownBlocks,
} from "../lib/markdownBlocks";
import { MarkdownBlock } from "../components/MarkdownBlock";
import { CollapsibleMarkdown } from "../components/CollapsibleMarkdown";
import { AgentTimeline } from "../components/AgentTimeline";
import { ApprovalBanner } from "../components/ApprovalBanner";
import { MasterMessageRow } from "../components/MasterMessageRow";
import { SessionsWidget } from "../components/widgets/SessionsWidget";
import { appStore } from "../store/appStore";
import type {
  MasterMessage,
  PendingApproval,
  Project,
  Task,
  TaskEvent,
} from "../types";
import type { WidgetContext } from "../components/widgets/WidgetRegistry";

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-md-1",
    projectId: overrides.projectId ?? "proj-1",
    projectName: overrides.projectName ?? "agent-teams",
    title: overrides.title ?? "Markdown upgrade",
    prompt: overrides.prompt ?? "Default prompt",
    status: overrides.status ?? "done",
    mode: overrides.mode ?? "auto",
    model: overrides.model ?? "gemini-4-neon-high",
    provider: overrides.provider ?? "agy",
    isolationType: overrides.isolationType ?? "worktree",
    workdir: overrides.workdir ?? "/tmp/agent-teams",
    branchName: overrides.branchName ?? null,
    baseBranch: overrides.baseBranch ?? null,
    agyConversationId: overrides.agyConversationId ?? null,
    latestStepText: overrides.latestStepText ?? "",
    latestStepKind: overrides.latestStepKind,
    finalSummary: overrides.finalSummary ?? null,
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

const dummyWidgetContext: WidgetContext = {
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
};

describe("markdownBlocks pure utilities", () => {
  it("detects genuinely trivial plain text while routing any Markdown syntax through ReactMarkdown", () => {
    expect(isTrivialPlainText("确认继续执行")).toBe(true);
    expect(isTrivialPlainText("Use default workspace")).toBe(true);
    expect(isTrivialPlainText("")).toBe(true);

    expect(isTrivialPlainText("Line 1\nLine 2")).toBe(false);
    expect(isTrivialPlainText("Use `pnpm test`")).toBe(false);
    expect(isTrivialPlainText("This is **bold**")).toBe(false);
    expect(isTrivialPlainText("See https://example.com")).toBe(false);
    expect(isTrivialPlainText("- list item")).toBe(false);
    expect(isTrivialPlainText("1. ordered item")).toBe(false);
    expect(isTrivialPlainText("[link](docs/a.md)")).toBe(false);
  });

  it("splits long streaming Markdown into stable prefix blocks without splitting fenced code or blockquotes", () => {
    const shortDoc = "Hello world\n\nSecond paragraph.";
    expect(splitStreamingMarkdownBlocks(shortDoc)).toEqual([shortDoc]);

    const para1 = `## 第一节\n\n${"第一段正文内容用于验证流式分块记忆化稳定切分。".repeat(20)}`;
    const codeBlock = [
      "```ts",
      "function demo() {",
      "  const a = 1;",
      "",
      "  return a + 2;",
      "}",
      "```",
    ].join("\n");
    const quoteBlock = "> 引用第一段\n>\n> 引用第二段";

    const t1 = `${para1}\n\n${codeBlock}\n\n${quoteBlock}\n\n正在输出尾段`;
    const t2 = `${para1}\n\n${codeBlock}\n\n${quoteBlock}\n\n正在输出尾段，并且不断追加新 token...`;

    const blocks1 = splitStreamingMarkdownBlocks(t1);
    const blocks2 = splitStreamingMarkdownBlocks(t2);

    expect(blocks1.length).toBeGreaterThanOrEqual(4);
    expect(blocks2.length).toBe(blocks1.length);
    // All finalized prefix blocks must stay byte-for-byte identical across streaming updates
    for (let i = 0; i < blocks1.length - 1; i++) {
      expect(blocks2[i]).toBe(blocks1[i]);
    }
    // Fenced code block containing an internal blank line must stay intact in one block
    expect(blocks1.some((b) => b.includes("const a = 1;\n\n  return a + 2;"))).toBe(
      true
    );
    // Blockquote continuation stays intact
    expect(blocks1.some((b) => b.includes("> 引用第一段\n>\n> 引用第二段"))).toBe(
      true
    );
  });

  it("keeps documents with reference-style link definitions unsplit", () => {
    const doc = `${"测试内容 ".repeat(120)}\n\n参见 [架构文档][arch]\n\n[arch]: https://example.com/arch`;
    expect(splitStreamingMarkdownBlocks(doc)).toEqual([doc]);
  });

  it("builds fence-safe collapsed previews for long prompts and leaves short prompts untouched", () => {
    const short = "请帮我修复 `MarkdownBlock.tsx` 的样式。";
    const shortRes = buildCollapsedMarkdownPreview(short);
    expect(shortRes.isCollapsible).toBe(false);
    expect(shortRes.preview).toBe(short);

    const longWithCode = [
      "## 修复目标",
      "请处理以下逻辑：",
      "```ts",
      ...Array.from({ length: 25 }, (_, i) => `const line${i} = ${i};`),
      "```",
    ].join("\n");
    const collapsed = buildCollapsedMarkdownPreview(longWithCode);
    expect(collapsed.isCollapsible).toBe(true);
    expect(collapsed.totalLines).toBe(29);
    // Unclosed fence inside preview must be auto-closed
    const fenceMatches = collapsed.preview.match(/```/g) ?? [];
    expect(fenceMatches.length).toBe(2);
  });
});

describe("MarkdownBlock upgraded densities, tones, soft breaks, and streaming", () => {
  it("preserves single newlines as <br> when preserveLineBreaks is enabled while keeping code blocks intact", () => {
    const html = renderToStaticMarkup(
      React.createElement(MarkdownBlock, {
        content: "第一行\n第二行\n\n```js\nconst a = 1;\nconst b = 2;\n```",
        preserveLineBreaks: true,
        tone: "user-bubble",
      })
    );
    expect(html).toMatch(/第一行<br\s*\/>\s*第二行/);
    const preMatch = html.match(/<pre[\s\S]*?<\/pre>/);
    expect(preMatch).not.toBeNull();
    // Code block must preserve raw newline without injecting <br/> tags
    expect(preMatch![0]).not.toContain("<br");
    expect(preMatch![0].replace(/<[^>]+>/g, "")).toBe(
      "const a = 1;\nconst b = 2;"
    );
  });

  it("renders inline & disableLinks quote mode without <a> or <p> (safe inside <button>)", () => {
    const html = renderToStaticMarkup(
      React.createElement(MarkdownBlock, {
        content: "使用 `pnpm test` 验证，参见 [文档](https://example.com)",
        density: "quote",
        tone: "inherit",
        inline: true,
        disableLinks: true,
      })
    );
    expect(html).toContain("<code");
    expect(html).toContain("pnpm test");
    expect(html).not.toContain("<a ");
    expect(html).not.toContain("<p");
  });

  it("renders segmented streaming Markdown blocks seamlessly when isStreaming is true", () => {
    const longStream = [
      "## 排查结论",
      "第一段包含 **加粗** 与 `MarkdownBlock.tsx` 关键说明。".repeat(10),
      "```ts\nconst ok = true;\n```",
      "尾段正在流式输出中…",
    ].join("\n\n");

    const html = renderToStaticMarkup(
      React.createElement(MarkdownBlock, {
        content: longStream,
        isStreaming: true,
      })
    );
    expect(html).toContain("<h2");
    expect(html).toContain("排查结论");
    expect(html).toContain("<strong");
    expect(html).toContain("const ok = true;");
    expect(html).toContain("尾段正在流式输出中…");
  });
});

describe("UI Markdown integrations & isolated streaming", () => {
  afterEach(() => {
    appStore.setTaskStream({ taskId: "task-stream-iso", active: false, text: "" });
  });

  it("renders AgentTimeline task prompt bubbles with Markdown, local file links, and long-prompt folding", () => {
    const longPrompt = [
      "## 任务目标",
      "请检查 `src/components/MarkdownBlock.tsx` 与 [架构文档](docs/ARCHITECTURE.md)。",
      ...Array.from(
        { length: 18 },
        (_, i) => `- 第 ${i + 1} 项检查内容：确认 **阶段 ${i + 1}** 正常`
      ),
    ].join("\n");

    const task = makeTask({ prompt: longPrompt, workdir: "/repo/demo" });
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, { task, events: [] }),
      })
    );

    expect(html).toContain("<h2");
    expect(html).toContain("任务目标");
    expect(html).toContain("src/components/MarkdownBlock.tsx");
    expect(html).toContain('href="docs/ARCHITECTURE.md"');
    expect(html).toContain('data-testid="collapsible-markdown-toggle"');
    expect(html).toContain("展开全文（共 20 行）");
    // Tail lines beyond preview must not be parsed while collapsed
    expect(html).not.toContain("第 18 项检查内容");
  });

  it("renders isolated worker live streaming from appStore without passing liveStreamText prop", () => {
    const task = makeTask({
      id: "task-stream-iso",
      status: "running",
      prompt: "Check live stream",
    });
    appStore.setTaskStream({
      taskId: task.id,
      active: true,
      text: "正在分析 **核心模块** 与 `AgentTimeline.tsx`",
    });

    const events: TaskEvent[] = [];
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, { task, events }),
      })
    );

    expect(html).toContain("子 Agent 实时输出中…");
    expect(html).toContain("<strong");
    expect(html).toContain("核心模块");
    expect(html).toContain("AgentTimeline.tsx");
    // Standalone running indicator should stay hidden while live stream is active
    expect(html).not.toContain('data-testid="standalone-running-indicator"');
  });

  it("renders MasterMessageRow user bubbles with Markdown AND preserves inline MentionChips outside code", () => {
    const projects: Project[] = [
      {
        id: "p1",
        name: "agent-teams",
        path: "/repo/agent-teams",
        description: "Multi-agent desktop app",
        defaultMode: "auto",
        initScript: null,
        defaultInstructions: "",
        createdAt: 1_700_000_000_000,
      },
    ];
    const msg: MasterMessage = {
      id: "m-user-1",
      role: "user",
      content:
        "请联动 @agent-teams 处理：\n- 修复 **渲染** 问题\n- 保留 `@agent-teams` 行内代码原样",
      relatedTaskIds: [],
      createdAt: 1_700_000_001_000,
    };

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(MasterMessageRow, {
          msg,
          projects,
          allTasks: [],
          allTeams: [],
          taskMap: new Map(),
          teamMap: new Map(),
          widgetContext: dummyWidgetContext,
          onInspectTask: () => {},
          onStopTask: () => {},
          onResumeTask: () => {},
          onQuickApprove: () => {},
          onArchiveTask: () => {},
          onQuoteTaskToMaster: () => {},
        }),
      })
    );

    expect(html).toContain("user-mention-chip");
    expect(html).toContain("<strong");
    expect(html).toContain("渲染</strong>");
    expect(html).toContain("user-bubble-code");
    expect(html).toContain("@agent-teams</code>");
  });

  it("renders ApprovalBanner questions, option descriptions, and elevation previews as Markdown without nested links in buttons", () => {
    const questionApproval: PendingApproval = {
      approvalId: "ap-q1",
      taskId: "t1",
      taskTitle: "Design choice",
      projectName: "agent-teams",
      provider: "agy",
      toolName: "ask_question",
      kind: "question",
      interactionType: "question",
      title: "需要确认方案",
      detail: "",
      createdAt: 1_700_000_000_000,
      questions: [
        {
          id: "q1",
          header: "渲染策略",
          question: "是否启用 **按块记忆化** 并优化 `MarkdownBlock.tsx`？",
          multiSelect: false,
          allowOther: false,
          isSecret: false,
          options: [
            {
              id: "opt1",
              label: "启用 `splitStreamingMarkdownBlocks`",
              description:
                "显著降低长流式输出复杂度，详见 [说明](https://example.com)",
            },
          ],
        },
      ],
    };

    const qHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(ApprovalBanner, {
          approvals: [questionApproval],
          onResolve: async () => {},
          onInspectTask: () => {},
        }),
      })
    );

    expect(qHtml).toContain("按块记忆化</strong>");
    expect(qHtml).toContain("MarkdownBlock.tsx</code>");
    expect(qHtml).toContain("splitStreamingMarkdownBlocks</code>");
    // Option button must NOT contain nested <a> tags
    expect(qHtml).not.toContain('<a href="https://example.com"');

    const elevApproval: PendingApproval = {
      approvalId: "ap-e1",
      taskId: "t2",
      taskTitle: "Plan upgrade",
      projectName: "agent-teams",
      provider: "claude",
      toolName: "plan_upgrade",
      kind: "elevation",
      interactionType: "elevation",
      title: "升级为可写执行",
      detail: "## 执行计划\n- 修改 `src/App.tsx`\n- 运行 **全量测试**",
      createdAt: 1_700_000_000_000,
    };

    const eHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(ApprovalBanner, {
          approvals: [elevApproval],
          onResolve: async () => {},
          onInspectTask: () => {},
        }),
      })
    );

    expect(eHtml).toContain("<h2");
    expect(eHtml).toContain("执行计划");
    expect(eHtml).toContain("src/App.tsx</code>");
    expect(eHtml).toContain("全量测试</strong>");
  });

  it("renders SessionsWidget preview snippets and CollapsibleMarkdown cleanly", () => {
    const widgetHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(SessionsWidget, {
          card: {
            type: "sessions",
            sessions: [
              {
                sessionId: "s1",
                title: "Markdown 性能优化",
                summary: "完成了 **流式隔离** 与 `MarkdownBlock` 改造",
                messageCount: 12,
                archivedAt: 1_700_000_000_000,
              },
            ],
          },
          ctx: dummyWidgetContext,
        }),
      })
    );

    expect(widgetHtml).toContain("流式隔离</strong>");
    expect(widgetHtml).toContain("MarkdownBlock</code>");

    const shortCollapseHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(CollapsibleMarkdown, {
          content: "Short **markdown** prompt",
        }),
      })
    );
    expect(shortCollapseHtml).toContain("markdown</strong>");
    expect(shortCollapseHtml).not.toContain('data-testid="collapsible-markdown-toggle"');
  });
});
