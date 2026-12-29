import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { AgentTimeline, parseToolEvent } from "../components/AgentTimeline";
import {
  StepActivityText,
  normalizeStepActivity,
} from "../components/StepActivityText";
import { resolveLatestTaskOutput } from "../components/TaskArtifactDrawer";
import { NativeSwarmPanel } from "../components/NativeSwarmPanel";
import type { NativeMultiAgentSnapshot, Task, TaskEvent } from "../types";

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-1",
    projectId: overrides.projectId ?? "proj-1",
    projectName: overrides.projectName ?? "agent-teams",
    title: overrides.title ?? "Swarm inspection",
    prompt: overrides.prompt ?? "Audit workspace",
    status: overrides.status ?? "done",
    mode: overrides.mode ?? "auto",
    model: overrides.model ?? "gemini-4-neon-high",
    provider: overrides.provider ?? "agy",
    isolationType: overrides.isolationType ?? "worktree",
    workdir: overrides.workdir ?? "/tmp/wt",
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

function makeToolEvent(id: number, content: string): TaskEvent {
  return {
    id,
    taskId: "task-1",
    eventType: "step",
    stepIndex: id,
    stepType: "tool",
    content,
    createdAt: 1_700_000_000_000 + id * 1000,
  };
}

describe("AgentTimeline parseToolEvent severity classification", () => {
  it("classifies benign shell non-zero exit tool_result events as warn", () => {
    const exit1 = parseToolEvent("[tool:tool_result ERROR] Exit code 1\n");
    expect(exit1.severity).toBe("warn");
    expect(exit1.label).toBe("命令返回非 0");

    const exit2 = parseToolEvent(
      "[tool:tool_result ERROR] Exit code 2: rg found no matches",
      "Command exited non-zero"
    );
    expect(exit2.severity).toBe("warn");
    expect(exit2.label).toBe("Command exited non-zero");

    const missingFile = parseToolEvent(
      "[tool:tool_result ERROR] cat: foo.txt: No such file or directory"
    );
    expect(missingFile.severity).toBe("warn");
    expect(missingFile.label).toBe("命令返回非 0");
  });

  it("keeps permission-denied, fatal crashes, and high exit codes as genuine errors", () => {
    expect(
      parseToolEvent("[tool:tool_result ERROR] Permission denied for Bash")
        .severity
    ).toBe("error");

    expect(
      parseToolEvent(
        "[tool:tool_result ERROR] Exit code 1\nrg: /secret: Permission denied"
      ).severity
    ).toBe("error");

    expect(
      parseToolEvent(
        "[tool:tool_result ERROR] Exit code 1\nthread 'main' panicked at src/main.rs:1"
      ).severity
    ).toBe("error");

    expect(
      parseToolEvent(
        "[tool:tool_result ERROR] Exit code 127\nfoo: command not found"
      ).severity
    ).toBe("error");

    expect(
      parseToolEvent(
        "[tool:tool_result ERROR] Exit code 139\nSegmentation fault (core dumped)"
      ).severity
    ).toBe("error");

    expect(
      parseToolEvent("[tool:edit_file ERROR] Exit code 1").severity
    ).toBe("error");
  });

  it("keeps ToolGroupCard header clean when collapsed group only contains benign warn results", () => {
    const task = makeTask({ status: "done" });
    const warnOnlyEvents = [
      makeToolEvent(1, "[tool:read_file DONE] a.ts"),
      makeToolEvent(2, "[tool:run_command DONE] rg foo src"),
      makeToolEvent(3, "[tool:tool_result ERROR] Exit code 1"),
      makeToolEvent(4, "[tool:read_file DONE] b.ts"),
      makeToolEvent(5, "[tool:read_file DONE] c.ts"),
    ];
    const htmlWarnOnly = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, {
          task,
          events: warnOnlyEvents,
        }),
      })
    );
    expect(htmlWarnOnly).toContain("text-emerald-400");
    expect(htmlWarnOnly).not.toContain("text-rose-400");

    const errorEvents = [
      ...warnOnlyEvents.slice(0, 4),
      makeToolEvent(5, "[tool:tool_result ERROR] Permission denied for Bash"),
    ];
    const htmlWithError = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, {
          task,
          events: errorEvents,
        }),
      })
    );
    expect(htmlWithError).toContain("text-rose-400");
  });

  it("extracts leading [@agent] attribution badge and renders subagent_report as concise milestone", () => {
    const parsed = parseToolEvent(
      "[@subagent-1] [tool:Bash ACTIVE] pnpm test"
    );
    expect(parsed.agentName).toBe("subagent-1");
    expect(parsed.toolName).toBe("Bash");
    expect(parsed.label).toBe("执行命令");
    expect(parsed.detail).toBe("pnpm test");
    expect(parsed.severity).toBe("normal");

    const codexParsed = parseToolEvent(
      "[@db_audit] [tool:command_execution completed] cargo test"
    );
    expect(codexParsed.agentName).toBe("db_audit");
    expect(codexParsed.toolName).toBe("command_execution");
    expect(codexParsed.label).toBe("执行命令");

    const task = makeTask({ status: "done" });
    const events: TaskEvent[] = [
      makeToolEvent(1, "[@db_audit] [tool:command_execution completed] git status"),
      {
        id: 2,
        taskId: "task-1",
        eventType: "step",
        stepIndex: null,
        stepType: "subagent_report",
        content: "[subagent_report:db_audit] SECRET_RAW_REPORT_BODY_SHOULD_NOT_LEAK",
        createdAt: 1_700_000_002_000,
      },
    ];
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, { task, events }),
      })
    );
    expect(html).toContain("@db_audit");
    expect(html).toContain("子 Agent @db_audit 已回报结果");
    expect(html).not.toContain("[subagent_report:db_audit]");
    expect(html).not.toContain("SECRET_RAW_REPORT_BODY_SHOULD_NOT_LEAK");
  });

  it("prepends task.prompt when events lack a dispatch event and avoids duplicating when dispatch exists", () => {
    const task = makeTask({
      prompt: "Investigate race condition in drawer",
      status: "done",
    });

    const eventsWithoutDispatch: TaskEvent[] = [
      {
        id: 10,
        taskId: task.id,
        eventType: "init",
        stepIndex: null,
        stepType: null,
        content: "会话已建立 (conv-1)",
        createdAt: 1_700_000_001_000,
      },
      makeToolEvent(11, "[tool:read_file DONE] src/App.tsx"),
      {
        id: 12,
        taskId: task.id,
        eventType: "done",
        stepIndex: null,
        stepType: "agent_response",
        content: "Root cause fixed.",
        createdAt: 1_700_000_003_000,
      },
    ];

    const htmlMissingDispatch = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, {
          task,
          events: eventsWithoutDispatch,
        }),
      })
    );
    expect(htmlMissingDispatch).toContain("Investigate race condition in drawer");
    expect(
      htmlMissingDispatch.indexOf("Investigate race condition in drawer")
    ).toBeLessThan(htmlMissingDispatch.indexOf("会话已建立 (conv-1)"));

    const eventsWithDispatch: TaskEvent[] = [
      {
        id: 9,
        taskId: task.id,
        eventType: "dispatch",
        stepIndex: null,
        stepType: "user_input",
        content: "派发任务到 agent-teams\n指令：Investigate race condition in drawer",
        createdAt: 1_700_000_000_000,
      },
      ...eventsWithoutDispatch,
    ];

    const htmlWithDispatch = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, {
          task,
          events: eventsWithDispatch,
        }),
      })
    );
    const occurrences = htmlWithDispatch.split(
      "Investigate race condition in drawer"
    ).length - 1;
    expect(occurrences).toBe(1);
  });

  it("exposes latest 4 tool steps live for active running tool groups while keeping completed groups collapsed", () => {
    const runningTask = makeTask({ status: "running" });
    const toolEvents: TaskEvent[] = Array.from({ length: 7 }, (_, i) => ({
      id: 100 + i,
      taskId: runningTask.id,
      eventType: "step",
      stepIndex: i + 1,
      stepType: "tool",
      content: `[tool:read_file completed] src/file_${i + 1}.ts`,
      createdAt: 1_700_000_001_000 + i * 1000,
    }));

    const runningHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, {
          task: runningTask,
          events: toolEvents,
        }),
      })
    );
    expect(runningHtml).toContain("已折叠前 3 步（共 7 步）");
    expect(runningHtml).toContain("src/file_4.ts");
    expect(runningHtml).toContain("src/file_7.ts");
    expect(runningHtml).not.toContain("src/file_1.ts");

    const doneTask = makeTask({ status: "done" });
    const doneHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, {
          task: doneTask,
          events: toolEvents,
        }),
      })
    );
    expect(doneHtml).toContain("执行了 7 步工具调用");
    expect(doneHtml).not.toContain("src/file_7.ts");
  });

  it("interleaves intermediate agent_response prose and milestone steps between tool groups", () => {
    const task = makeTask({ status: "running" });
    const events: TaskEvent[] = [
      {
        id: 1,
        taskId: task.id,
        eventType: "step",
        stepIndex: 1,
        stepType: "milestone",
        content: "正在排查状态机与滚动容器",
        createdAt: 1_700_000_001_000,
      },
      {
        id: 2,
        taskId: task.id,
        eventType: "step",
        stepIndex: 2,
        stepType: "agent_response",
        content: "已定位到两个根因，下面开始修改核心文件。",
        createdAt: 1_700_000_002_000,
      },
      {
        id: 3,
        taskId: task.id,
        eventType: "step",
        stepIndex: 3,
        stepType: "tool",
        content: "[tool:edit_file completed] src/hooks/useStickyAutoScroll.ts",
        createdAt: 1_700_000_003_000,
      },
    ];

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, { task, events }),
      })
    );
    expect(html).toContain("正在排查状态机与滚动容器");
    expect(html).toContain("已定位到两个根因，下面开始修改核心文件。");
    expect(html).toContain("src/hooks/useStickyAutoScroll.ts");
  });
});

describe("resolveLatestTaskOutput", () => {
  it("prioritizes liveStreamText over persisted events and finalSummary", () => {
    const events: TaskEvent[] = [
      {
        id: 1,
        taskId: "task-1",
        eventType: "done",
        stepIndex: null,
        stepType: "agent_response",
        content: "Previous turn output",
        createdAt: 1_700_000_001_000,
      },
    ];
    expect(
      resolveLatestTaskOutput("Streaming chunk...", "Previous summary", events)
    ).toBe("Streaming chunk...");
  });

  it("prefers latest complete done / agent_response event to self-heal truncated finalSummary", () => {
    const truncated = "A".repeat(1800);
    const fullOutput = "A".repeat(1800) + "\n\n## Final Conclusion\nAll checks passed.";
    const events: TaskEvent[] = [
      {
        id: 1,
        taskId: "task-1",
        eventType: "done",
        stepIndex: null,
        stepType: "agent_response",
        content: "Earlier turn output",
        createdAt: 1_700_000_001_000,
      },
      {
        id: 2,
        taskId: "task-1",
        eventType: "done",
        stepIndex: null,
        stepType: "agent_response",
        content: fullOutput,
        createdAt: 1_700_000_002_000,
      },
    ];
    expect(resolveLatestTaskOutput("", truncated, events)).toBe(fullOutput);
  });

  it("ignores legacy assistant eventType and falls back to finalSummary when no done/agent_response exists", () => {
    const events: TaskEvent[] = [
      {
        id: 1,
        taskId: "task-1",
        eventType: "assistant",
        stepIndex: null,
        stepType: null,
        content: "Dead assistant event",
        createdAt: 1_700_000_001_000,
      },
    ];
    expect(resolveLatestTaskOutput("", "Persisted summary", events)).toBe(
      "Persisted summary"
    );
    expect(resolveLatestTaskOutput("", null, events)).toBe("");
  });
});

describe("NativeSwarmPanel", () => {
  it("renders AGY Swarm roster and chronological board messages", () => {
    const snapshot: NativeMultiAgentSnapshot = {
      engine: "agy_swarm",
      title: "Architecture Audit",
      agents: [
        {
          name: "coordinator",
          role: "coordinator",
          model: "gemini-4-neon-high",
          status: "waiting",
          detail: "",
          steps: [],
          output: "",
        },
        {
          name: "backend-mcp",
          role: "worker",
          model: "gemini-4-neon-high",
          status: "running",
          detail: "workspace: share",
          steps: [
            { label: "read_file", detail: "src/mcp/mod.rs", status: "done" },
            { label: "run_command", detail: "cargo test", status: "running" },
          ],
          output: "@coordinator [done] finished",
        },
        {
          name: "qa-runner",
          role: "worker",
          model: "",
          status: "completed",
          detail: "",
          steps: [],
          output: "",
        },
        {
          name: "monitor",
          role: "worker",
          model: "",
          status: "stopped",
          detail: "",
          steps: [],
          output: "",
        },
      ],
      boardMessages: [
        {
          seq: 1,
          agent: "coordinator",
          text: "@backend-mcp start **audit**",
          time: "16:24:00",
          kind: "brief",
        },
        {
          seq: 2,
          agent: "backend-mcp",
          text: "@coordinator [done] finished",
          time: "16:25:00",
          kind: "message",
        },
      ],
    };

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(NativeSwarmPanel, {
          snapshot,
          onRefresh: () => {},
        }),
      })
    );

    expect(html).toContain("AGY Swarm");
    expect(html).toContain("Architecture Audit");
    expect(html).toContain("全局留言板");
    expect(html).toContain("@coordinator");
    expect(html).toContain("@backend-mcp");
    expect(html).toContain("2 步");
    expect(html).toContain("status-pulse");
    expect(html).toContain("bg-amber-400");
    expect(html).toContain("bg-emerald-400");
    expect(html).toContain("bg-slate-500");
    expect(html).toContain("#1");
    expect(html).toContain("#2");
    expect(html).toContain("16:24:00");
    expect(html).toContain(">audit</strong>");
    expect(html).not.toContain("无独立共享留言板");

    // Selecting a member switches the dedicated viewport to that member and shows Back to Board
    const htmlMember = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(NativeSwarmPanel, {
          snapshot,
          initialSelectedAgent: "backend-mcp",
        }),
      })
    );
    expect(htmlMember).toContain("返回留言板");
    expect(htmlMember).toContain("workspace: share");
    expect(htmlMember).toContain("src/mcp/mod.rs");
    expect(htmlMember).not.toContain("16:24:00");
    expect(htmlMember).not.toContain(">audit</strong>");
  });

  it("renders compact delegation note when boardMessages is empty", () => {
    const snapshot: NativeMultiAgentSnapshot = {
      engine: "claude_subagents",
      title: "Parallel Check",
      agents: [
        {
          name: "subagent-1",
          role: "subagent",
          model: "claude-sonnet-4-6",
          status: "completed",
          detail: "Frontend event bridge check",
          steps: [],
          output: "",
        },
      ],
      boardMessages: [],
    };

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(NativeSwarmPanel, { snapshot }),
      })
    );

    expect(html).toContain("Claude Subagents");
    expect(html).toContain("Frontend event bridge check");
    expect(html).toContain("parent-child subagent delegation");
  });

  it("renders selected member detail drilldown with output, steps, and empty historical hint", () => {
    const snapshot: NativeMultiAgentSnapshot = {
      engine: "codex_multi_agent",
      title: "DB & UI Audit",
      agents: [
        {
          name: "db_audit",
          role: "subagent",
          model: "gpt-5.4",
          status: "completed",
          detail: "/root/db_audit",
          steps: [
            { label: "command_execution", detail: "cargo test --workspace", status: "done" },
            { label: "file_change", detail: "crates/agent-teams-core/src/db.rs", status: "error" },
          ],
          output: "## Audit Report\n\nAll **migrations** verified.",
        },
        {
          name: "legacy_agent",
          role: "subagent",
          model: "gpt-5.4",
          status: "completed",
          detail: "/root/legacy_agent",
          steps: [],
          output: "",
        },
      ],
      boardMessages: [],
    };

    const htmlSelected = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(NativeSwarmPanel, {
          snapshot,
          initialSelectedAgent: "db_audit",
        }),
      })
    );
    expect(htmlSelected).toContain("ring-violet-400");
    expect(htmlSelected).toContain("2 steps");
    expect(htmlSelected).toContain("Output / Report");
    expect(htmlSelected).toContain(">migrations</strong>");
    expect(htmlSelected).toContain("Execution Steps");
    expect(htmlSelected).toContain("Run command");
    expect(htmlSelected).toContain("cargo test --workspace");
    expect(htmlSelected).toContain("Edit code");
    expect(htmlSelected).toContain("text-rose-400");

    const htmlEmpty = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(NativeSwarmPanel, {
          snapshot,
          initialSelectedAgent: "legacy_agent",
        }),
      })
    );
    expect(htmlEmpty).toContain("暂未捕获该成员的独立执行步骤或汇报");
  });
});

describe("StepActivityText and active ToolGroupCard polish", () => {
  it("normalizes structured thinking kind and legacy emoji without leaking color emoji", () => {
    expect(
      normalizeStepActivity("CoreDNS regex rewrite rules", "thinking")
    ).toEqual({
      isThinking: true,
      text: "CoreDNS regex rewrite rules",
    });

    expect(normalizeStepActivity("💭 Legacy thinking hint", "step")).toEqual({
      isThinking: true,
      text: "Legacy thinking hint",
    });

    expect(normalizeStepActivity("执行命令: cargo test", "step")).toEqual({
      isThinking: false,
      text: "执行命令: cargo test",
    });

    const thinkingHtml = renderToStaticMarkup(
      React.createElement(StepActivityText, {
        text: "CoreDNS regex rewrite rules",
        kind: "thinking",
      })
    );
    expect(thinkingHtml).toContain('data-testid="thinking-step-icon"');
    expect(thinkingHtml).toContain("CoreDNS regex rewrite rules");
    expect(thinkingHtml).not.toContain("💭");
  });

  it("deduplicates running->completed commands across intermediate tools, filters update_steps, and embeds live thinking footer inside active ToolGroupCard", () => {
    const task = makeTask({
      status: "running",
      latestStepText: "CoreDNS regex rewrite rules cleanly map internal hosts",
      latestStepKind: "thinking",
    });

    const events: TaskEvent[] = [
      makeToolEvent(1, "[tool:run_command completed] bash test-packages.sh"),
      makeToolEvent(2, '[tool:run_command in_progress] echo "=== COREDNS ==="'),
      makeToolEvent(3, "[tool:update_steps running] Run update_steps"),
      makeToolEvent(4, '[tool:run_command completed] echo "=== COREDNS ==="'),
    ];

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, { task, events }),
      })
    );

    // update_steps noise is completely filtered out
    expect(html).not.toContain("update_steps");
    // echo "=== COREDNS ===" was updated in place from in_progress -> completed (rendered once, not twice)
    const corednsMatches = html.match(/=== COREDNS ===/g) ?? [];
    expect(corednsMatches.length).toBe(2); // title attribute + text content for 1 single row
    // Completed tool rows must NOT show spinning loaders
    expect(html).not.toContain('data-testid="tool-row-spinner"');
    // Live thinking status is integrated into the active ToolGroupCard footer (no duplicate standalone bottom card)
    expect(html).toContain('data-testid="tool-group-live-footer"');
    expect(html).toContain('data-testid="thinking-step-icon"');
    expect(html).toContain("CoreDNS regex rewrite rules cleanly map internal hosts");
    expect(html).not.toContain('data-testid="standalone-running-indicator"');
    expect(html).not.toContain("💭");
  });

  it("shows spinning loader only on genuinely running tool rows and omits redundant footer while tool runs", () => {
    const task = makeTask({
      status: "running",
      latestStepText: "执行命令: cargo test",
      latestStepKind: "step",
    });

    const events: TaskEvent[] = [
      makeToolEvent(1, "[tool:read_file completed] src/App.tsx"),
      makeToolEvent(2, "[tool:run_command in_progress] cargo test --workspace"),
    ];

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, { task, events }),
      })
    );

    const spinnerMatches = html.match(/data-testid="tool-row-spinner"/g) ?? [];
    expect(spinnerMatches.length).toBe(1);
    expect(html).not.toContain('data-testid="tool-group-live-footer"');
    expect(html).not.toContain('data-testid="standalone-running-indicator"');
  });

  it("renders standalone running indicator with monochrome thinking icon when last item is not a tool group", () => {
    const task = makeTask({
      status: "running",
      latestStepText: "Analyzing deployment topology",
      latestStepKind: "thinking",
    });

    const events: TaskEvent[] = [
      {
        id: 1,
        taskId: "task-1",
        eventType: "step",
        stepIndex: 1,
        stepType: "agent_response",
        content: "Starting cluster check.",
        createdAt: 1_700_000_001_000,
      },
    ];

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, { task, events }),
      })
    );

    expect(html).toContain('data-testid="standalone-running-indicator"');
    expect(html).toContain('data-testid="thinking-step-icon"');
    expect(html).toContain("Analyzing deployment topology");
    expect(html).not.toContain("💭");
  });

  it("shows active background tool instead of echoing intermediate prose bubble and renders silent wait duration", () => {
    const baseTs = 1_700_000_000_000;
    const prose =
      "`--render-only` 预演校验已通过，现已启动容器 `cbdc-idev-installer` 执行 Stage 1–12 部署。";
    const task = makeTask({
      status: "running",
      lastActivityAt: baseTs + 19_000,
      latestStepText: "`--render-only` 预演校验已通过，现已启动容器…",
      latestStepKind: "step",
    });

    const events: TaskEvent[] = [
      {
        ...makeToolEvent(
          1,
          "[tool:run_command in_progress] docker run --name cbdc-idev-installer deploy"
        ),
        createdAt: baseTs,
      },
      {
        id: 2,
        taskId: "task-1",
        eventType: "step",
        stepIndex: 2,
        stepType: "agent_response",
        content: prose,
        createdAt: baseTs + 19_000,
      },
    ];

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, {
          task,
          events,
          nowTs: baseTs + 19_000 + 425_000, // 7m 05s later
        }),
      })
    );

    expect(html).toContain('data-testid="standalone-running-indicator"');
    expect(html).toContain("等待后台命令完成");
    expect(html).toContain("docker run --name cbdc-idev-installer deploy");
    expect(html).toContain('data-testid="running-quiet-elapsed"');
    expect(html).toContain("已等待 7m 05s");
    // Must not echo raw markdown backticks inside the bottom running indicator
    const indicatorIdx = html.indexOf('data-testid="standalone-running-indicator"');
    expect(html.slice(indicatorIdx)).not.toContain("`--render-only`");
  });

  it("suppresses verbatim duplicate prose echo when no background tool is active", () => {
    const baseTs = 1_700_000_000_000;
    const prose = "已完成环境清理，马上继续下一步分析。";
    const task = makeTask({
      status: "running",
      lastActivityAt: baseTs + 1_000,
      latestStepText: prose,
      latestStepKind: "step",
    });

    const events: TaskEvent[] = [
      {
        id: 1,
        taskId: "task-1",
        eventType: "step",
        stepIndex: 1,
        stepType: "agent_response",
        content: prose,
        createdAt: baseTs + 1_000,
      },
    ];

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, {
          task,
          events,
          nowTs: baseTs + 5_000, // < 15s threshold -> no quiet elapsed badge
        }),
      })
    );

    expect(html).toContain('data-testid="standalone-running-indicator"');
    expect(html).toContain("等待子 Agent 继续输出…");
    expect(html).not.toContain('data-testid="running-quiet-elapsed"');
    const indicatorIdx = html.indexOf('data-testid="standalone-running-indicator"');
    expect(html.slice(indicatorIdx)).not.toContain(prose);
  });

  it("surfaces true background tool elapsed time, renders stall_warning alert banner, and parses cancelled/timed_out tool statuses", () => {
    expect(parseToolEvent("[tool:run_command cancelled] grep -rn foo crates/")).toMatchObject({
      status: "warn",
      severity: "warn",
    });
    expect(parseToolEvent("[tool:run_command timed_out] grep -rn foo crates/")).toMatchObject({
      status: "error",
      severity: "error",
    });

    const t0 = 1_700_000_000_000;
    const proseAt = t0 + 201_000; // 3m 21s after grep started
    const stallAt = t0 + 480_000; // 8m 00s after grep started
    const nowTs = proseAt + 296_000; // 4m 56s quiet, 8m 17s total grep runtime

    const task = makeTask({
      status: "running",
      lastActivityAt: proseAt,
      latestStepText: "已完成前端 Markdown 渲染遗漏与性能风险评估",
      latestStepKind: "step",
    });

    const events: TaskEvent[] = [
      {
        ...makeToolEvent(
          1,
          '[tool:run_command pending] grep -rn "task-stream" crates/ src-tauri/'
        ),
        createdAt: t0,
      },
      {
        id: 2,
        taskId: "task-1",
        eventType: "step",
        stepIndex: 2,
        stepType: "agent_response",
        content: "已完成前端 Markdown 渲染遗漏与性能风险评估。",
        createdAt: proseAt,
      },
      {
        id: 3,
        taskId: "task-1",
        eventType: "stall_warning",
        stepIndex: null,
        stepType: "stall_warning",
        content:
          "**疑似卡在后台命令**：子 Agent 已输出结论并静默 4 分钟，但更早启动的 `grep -rn` 已运行 **8 分钟** 仍未退出。",
        createdAt: stallAt,
      },
    ];

    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AgentTimeline, {
          task,
          events,
          nowTs,
        }),
      })
    );

    expect(html).toContain("疑似卡在后台命令");
    expect(html).toContain('data-testid="standalone-running-indicator"');
    expect(html).toContain("border-amber-400/35");
    expect(html).toContain("命令已运行 8m 17s · 静默 4m 56s");
  });
});
