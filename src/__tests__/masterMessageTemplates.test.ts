import { describe, expect, it } from "vitest";
import { parseLeadingSkillTag } from "../components/composer/skillHelpers";
import {
  parseUserMessageContent,
  tokenizeUserMessageBody,
} from "../components/composer/mentionHelpers";
import {
  isRegisteredWidgetType,
  parseMessageDirectives,
} from "../components/widgets/widgetDirectives";
import {
  classifySystemReportTone,
  parseCompactionDividerContent,
  resolveMasterMessageTemplate,
} from "../components/masterMessageTemplates";
import type { Project, Task, TeamDetail } from "../types";

const PROJECTS: Project[] = [
  {
    id: "p1",
    name: "agent-teams",
    path: "/repo/agent-teams",
    description: "",
    defaultMode: "auto",
    initScript: null,
    defaultInstructions: "",
    createdAt: 1,
  },
  {
    id: "p2",
    name: "web-portal",
    path: "/repo/web-portal",
    description: "",
    defaultMode: "auto",
    initScript: null,
    defaultInstructions: "",
    createdAt: 2,
  },
];

function makeTask(overrides: Partial<Task> & { id: string; title: string }): Task {
  return {
    projectId: "p1",
    projectName: "agent-teams",
    prompt: "",
    status: "done",
    mode: "auto",
    model: "",
    provider: "agy",
    isolationType: "worktree",
    workdir: "/tmp/wt",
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
    teamId: null,
    lastActivityAt: 1,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  };
}

const TASKS: Task[] = [
  makeTask({ id: "t1", title: "修复鉴权中间件", status: "done" }),
  makeTask({ id: "t2", title: "排查重启重复消息", status: "error" }),
  makeTask({ id: "t3", title: "审批确认任务", status: "waiting_input" }),
];

const TEAMS: TeamDetail[] = [
  {
    team: {
      id: "team-1",
      title: "跨仓写审小队",
      goal: "联调修复",
      status: "active",
      maxHandoffRounds: 8,
      handoffRoundsUsed: 1,
      createdAt: 1,
      updatedAt: 2,
    },
    members: [makeTask({ id: "m1", title: "coder", status: "done", teamId: "team-1" })],
    messages: [],
  },
];

describe("masterMessageTemplates & historical/new rendering parity", () => {
  it("parses both bracketed [/cmd] and historical bare /cmd without misparsing Unix paths", () => {
    expect(parseLeadingSkillTag("[/audit] @agent-teams 审计")).toEqual({
      cmd: "/audit",
      body: "@agent-teams 审计",
    });
    expect(parseLeadingSkillTag("/audit @agent-teams 审计")).toEqual({
      cmd: "/audit",
      body: "@agent-teams 审计",
    });
    expect(parseLeadingSkillTag("/status")).toEqual({
      cmd: "/status",
      body: "",
    });
    expect(parseLeadingSkillTag("/Users/dev/project/src/App.tsx")).toBeNull();

    const parsedBare = parseUserMessageContent("/audit @agent-teams 检查并发", {
      projects: PROJECTS,
      teams: TEAMS,
      tasks: TASKS,
    });
    expect(parsedBare.skillCmd).toBe("/audit");
    expect(parsedBare.mentions.map((m) => m.label)).toEqual(["agent-teams"]);
    expect(parsedBare.body).toBe("检查并发");
  });

  it("tokenizes inline mentions in both historical and new user messages cleanly", () => {
    const segs = tokenizeUserMessageBody(
      "联动 @agent-teams 和 @web-portal，检查《修复鉴权中间件》与 小队「跨仓写审小队」",
      { projects: PROJECTS, teams: TEAMS, tasks: TASKS }
    );
    const mentions = segs
      .filter((s) => s.kind === "mention")
      .map((s) => [s.mention.kind, s.mention.label]);
    expect(mentions).toEqual([
      ["project", "agent-teams"],
      ["project", "web-portal"],
      ["task", "修复鉴权中间件"],
      ["team", "跨仓写审小队"],
    ]);

    // Email addresses & unrelated quoted prose must NOT be converted into chips
    const plainSegs = tokenizeUserMessageBody(
      "联系 dev@agent-teams.io 了解「React 19」更新",
      { projects: PROJECTS, teams: TEAMS, tasks: TASKS }
    );
    expect(plainSegs.every((s) => s.kind === "text")).toBe(true);
  });

  it("strips fenced <ui_cards> and <next_actions> blocks cleanly without leaking empty fences", () => {
    const raw = [
      "已完成检查。",
      "```json",
      '<ui_cards>[{"type":"projects"}]</ui_cards>',
      "```",
      "```",
      '<next_actions>[{"label":"继续","prompt":"继续执行","send":true}]</next_actions>',
      "```",
    ].join("\n");
    const parsed = parseMessageDirectives(raw);
    expect(parsed.cleanText).toBe("已完成检查。");
    expect(parsed.cards).toEqual([{ type: "projects" }]);
    expect(parsed.actions).toHaveLength(1);
  });

  it("classifies compaction dividers cleanly for both zh-CN and en-US messages", () => {
    const tpl = resolveMasterMessageTemplate({
      msg: {
        role: "system_event",
        content:
          "📦 已压缩会话上下文（底层会话已重建，后续对话更轻快）\n\n### 摘要\n- 完成了幂等去重",
        relatedTaskIds: [],
      },
      relatedTeams: [],
      relatedTasks: [],
    });
    expect(tpl.kind).toBe("compaction_divider");
    expect(tpl.compaction).toEqual({
      header: "已压缩会话上下文（底层会话已重建，后续对话更轻快）",
      summary: "### 摘要\n- 完成了幂等去重",
    });

    expect(
      parseCompactionDividerContent("📦 Session context compacted\n\nSummary body")
    ).toEqual({
      header: "Session context compacted",
      summary: "Summary body",
    });
  });

  it("classifies system_event reports by live entity status and historical text fallback", () => {
    expect(classifySystemReportTone("ok", [], [TASKS[1]])).toBe("error");
    expect(classifySystemReportTone("ok", [], [TASKS[2]])).toBe("attention");
    expect(classifySystemReportTone("ok", TEAMS, [])).toBe("team");
    expect(classifySystemReportTone("ok", [], [TASKS[0]])).toBe("done");

    // Historical deleted entity fallbacks
    expect(classifySystemReportTone("任务执行出错：编译失败", [], [])).toBe("error");
    expect(classifySystemReportTone("任务正在等待权限审批", [], [])).toBe("attention");
    expect(classifySystemReportTone("协作小队已完成本轮收敛", [], [])).toBe("team");
    expect(classifySystemReportTone("后台任务已完成全部检查", [], [])).toBe("done");
  });

  it("classifies assistant error, cancelled, dispatch, card, and legacy unregistered card messages", () => {
    const errTpl = resolveMasterMessageTemplate({
      msg: {
        role: "assistant",
        content: "总控执行出错：ACP 连接已断开",
        relatedTaskIds: [],
      },
      relatedTeams: [],
      relatedTasks: [],
    });
    expect(errTpl.kind).toBe("assistant_error");
    expect(errTpl.cleanText).toBe("ACP 连接已断开");

    const cancelTpl = resolveMasterMessageTemplate({
      msg: {
        role: "assistant",
        content: "已手动取消本轮请求。",
        relatedTaskIds: [],
      },
      relatedTeams: [],
      relatedTasks: [],
    });
    expect(cancelTpl.kind).toBe("assistant_cancelled");

    const dispatchTpl = resolveMasterMessageTemplate({
      msg: {
        role: "assistant",
        content: "已拉起小队处理此任务。",
        relatedTaskIds: ["team:team-1"],
      },
      relatedTeams: TEAMS,
      relatedTasks: [],
    });
    expect(dispatchTpl.kind).toBe("assistant_dispatch");
    expect(dispatchTpl.dispatchScope).toBe("team");

    // Legacy unregistered <ui_cards> (e.g. removed `settings`) must NOT collapse prose into emptiness
    expect(isRegisteredWidgetType("tasks")).toBe(true);
    expect(isRegisteredWidgetType("settings")).toBe(false);
    const legacyCardTpl = resolveMasterMessageTemplate({
      msg: {
        role: "assistant",
        content:
          "当前设置如下：\n- 总控模型：default\n- 工作模式：auto\n<ui_cards>[{\"type\":\"settings\"}]</ui_cards>",
        relatedTaskIds: [],
      },
      relatedTeams: [],
      relatedTasks: [],
    });
    expect(legacyCardTpl.kind).toBe("assistant_standard");
    expect(legacyCardTpl.renderableCards).toEqual([]);
    expect(legacyCardTpl.collapsedCardProse).toBeNull();
  });
});
