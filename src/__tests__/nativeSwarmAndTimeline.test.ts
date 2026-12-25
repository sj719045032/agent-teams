import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { AgentTimeline, parseToolEvent } from "../components/AgentTimeline";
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
    mode: overrides.mode ?? "plan",
    model: overrides.model ?? "gemini-4-neon-high",
    provider: overrides.provider ?? "agy",
    isolationType: overrides.isolationType ?? "worktree",
    workdir: overrides.workdir ?? "/tmp/wt",
    branchName: overrides.branchName ?? null,
    baseBranch: overrides.baseBranch ?? null,
    agyConversationId: overrides.agyConversationId ?? null,
    latestStepText: overrides.latestStepText ?? "",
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
        },
        {
          name: "backend-mcp",
          role: "worker",
          model: "gemini-4-neon-high",
          status: "running",
          detail: "workspace: share",
        },
        {
          name: "qa-runner",
          role: "worker",
          model: "",
          status: "completed",
          detail: "",
        },
        {
          name: "monitor",
          role: "worker",
          model: "",
          status: "stopped",
          detail: "",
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
    expect(html).toContain("@coordinator");
    expect(html).toContain("@backend-mcp");
    expect(html).toContain("workspace: share");
    expect(html).toContain("status-pulse");
    expect(html).toContain("bg-amber-400");
    expect(html).toContain("bg-emerald-400");
    expect(html).toContain("bg-slate-500");
    expect(html).toContain("#1");
    expect(html).toContain("#2");
    expect(html).toContain("16:24:00");
    expect(html).toContain(">audit</strong>");
    expect(html).not.toContain("无独立共享留言板");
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
});
