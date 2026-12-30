import { describe, expect, it } from "vitest";
import { parseLeadingSkillTag } from "../components/composer/skillHelpers";
import {
  parseUserMessageContent,
  tokenizeUserMessageBody,
} from "../components/composer/mentionHelpers";
import { isRegisteredWidgetType } from "../components/widgets/widgetDirectives";
import {
  classifySystemReportSource,
  classifySystemReportTone,
  parseCompactionDividerContent,
  resolveMasterMessageTemplate,
  resolveSystemReportHeaderKey,
} from "../components/masterMessageTemplates";
import { createTranslator } from "../i18n/core";
import { resolveComposerNextActions } from "../components/masterChatUtils";
import type { MasterMessage, Project, Task, TeamDetail } from "../types";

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

  it("distinguishes standalone task callbacks from collaboration team callbacks and resolves localized sender labels", () => {
    const tZh = createTranslator("zh-CN");
    const tEn = createTranslator("en-US");

    // 1. Live standalone task in progress (e.g. autonomous hop or retried) whose prose mentions "协作小队" / "team"
    const runningSolo = makeTask({
      id: "t-solo-run",
      title: "修复协作小队汇报文案",
      status: "running",
    });
    const soloProgressTpl = resolveMasterMessageTemplate({
      msg: {
        role: "system_event",
        content: "已更新 agent-team 前端协作小队汇报逻辑，正在继续运行下一阶段验证。",
        relatedTaskIds: [runningSolo.id],
      },
      relatedTeams: [],
      relatedTasks: [runningSolo],
    });
    expect(soloProgressTpl.kind).toBe("system_report");
    expect(soloProgressTpl.reportSource).toBe("task");
    expect(soloProgressTpl.reportTone).toBe("info");
    const soloProgressKey = resolveSystemReportHeaderKey(
      soloProgressTpl.reportTone!,
      soloProgressTpl.reportSource
    );
    expect(tZh(soloProgressKey)).toBe("任务进度汇报");
    expect(tEn(soloProgressKey)).toBe("Task Progress Report");

    // 2. Archived standalone task (e.g. HandsFree auto-merged & archived) must NEVER fall through to text regex ("team" or "error")
    const archivedSolo = makeTask({
      id: "t-solo-archived",
      title: "修复 team 报错提示",
      status: "archived",
    });
    const archivedSoloTpl = resolveMasterMessageTemplate({
      msg: {
        role: "system_event",
        content: "已修复协作小队报错并自动合入主分支。",
        relatedTaskIds: [archivedSolo.id],
      },
      relatedTeams: [],
      relatedTasks: [archivedSolo],
    });
    expect(archivedSoloTpl.reportSource).toBe("task");
    expect(archivedSoloTpl.reportTone).toBe("done");
    expect(
      tZh(
        resolveSystemReportHeaderKey(
          archivedSoloTpl.reportTone!,
          archivedSoloTpl.reportSource
        )
      )
    ).toBe("后台任务完成");

    // 3. Deleted standalone task (structural non-team relatedTaskIds) mentioning "team" / "小队" stays task report
    const deletedSoloTpl = resolveMasterMessageTemplate({
      msg: {
        role: "system_event",
        content: "已处理前端协作小队汇报文案，继续推进后续检查。",
        relatedTaskIds: ["deleted-task-uuid-1"],
      },
      relatedTeams: [],
      relatedTasks: [],
    });
    expect(deletedSoloTpl.reportSource).toBe("task");
    expect(deletedSoloTpl.reportTone).toBe("info");
    expect(
      tZh(
        resolveSystemReportHeaderKey(
          deletedSoloTpl.reportTone!,
          deletedSoloTpl.reportSource
        )
      )
    ).toBe("任务进度汇报");
    expect(
      tEn(
        resolveSystemReportHeaderKey(
          deletedSoloTpl.reportTone!,
          deletedSoloTpl.reportSource
        )
      )
    ).toBe("Task Progress Report");

    // 4. Live collaboration team callback resolves to team report
    const liveTeamTpl = resolveMasterMessageTemplate({
      msg: {
        role: "system_event",
        content: "跨仓写审小队本轮协作已收敛。",
        relatedTaskIds: ["team:team-1"],
      },
      relatedTeams: TEAMS,
      relatedTasks: [],
    });
    expect(liveTeamTpl.reportSource).toBe("team");
    expect(liveTeamTpl.reportTone).toBe("team");
    const liveTeamKey = resolveSystemReportHeaderKey(
      liveTeamTpl.reportTone!,
      liveTeamTpl.reportSource
    );
    expect(tZh(liveTeamKey)).toBe("协作小队汇报");
    expect(tEn(liveTeamKey)).toBe("Team Report");

    // 5. Deleted collaboration team preserves team source structurally via `team:` prefix
    const deletedTeamTpl = resolveMasterMessageTemplate({
      msg: {
        role: "system_event",
        content: "本轮结果已汇总完毕。",
        relatedTaskIds: ["team:deleted-team-9"],
      },
      relatedTeams: [],
      relatedTasks: [],
    });
    expect(deletedTeamTpl.reportSource).toBe("team");
    expect(deletedTeamTpl.reportTone).toBe("team");
    expect(
      tZh(
        resolveSystemReportHeaderKey(
          deletedTeamTpl.reportTone!,
          deletedTeamTpl.reportSource
        )
      )
    ).toBe("协作小队汇报");

    // 6. Historical entity-less messages only classify as team when text is an actual team report subject
    expect(
      classifySystemReportSource("已修复前端协作小队汇报文案", [], [], [])
    ).toBe("task");
    expect(
      classifySystemReportSource("Fixed team report sender label", [], [], [])
    ).toBe("task");
    expect(
      classifySystemReportSource("• [协作小队] 《写审队》(done)：全部完成", [], [], [])
    ).toBe("team");
    expect(
      classifySystemReportSource('Collaboration team "API Audit" completed', [], [], [])
    ).toBe("team");

    // 7. Streaming system_event role label uses neutral task progress report copy
    expect(tZh("masterChat.roleSystem")).toBe("任务进度汇报");
    expect(tEn("masterChat.roleSystem")).toBe("Task Progress Report");

    // 8. Defensive guard: even if tone="team" is passed with source="task", never emit team header
    expect(resolveSystemReportHeaderKey("team", "task")).toBe(
      "masterChat.templates.reportTask"
    );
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

    // Legacy unregistered structured uiCards (e.g. removed `settings`) must NOT collapse prose into emptiness
    expect(isRegisteredWidgetType("tasks")).toBe(true);
    expect(isRegisteredWidgetType("settings")).toBe(false);
    const legacyCardTpl = resolveMasterMessageTemplate({
      msg: {
        role: "assistant",
        content: "当前设置如下：\n- 总控模型：default\n- 工作模式：auto",
        relatedTaskIds: [],
        uiCards: [{ type: "settings" }],
      },
      relatedTeams: [],
      relatedTasks: [],
    });
    expect(legacyCardTpl.kind).toBe("assistant_standard");
    expect(legacyCardTpl.renderableCards).toEqual([]);
    expect(legacyCardTpl.collapsedCardProse).toBeNull();
  });

  it("preserves scoped tasks cards alongside related team/task cards while keeping unscoped tasks suppression", () => {
    // 1. Related team + scoped tasks card (`<ui_cards type="tasks" ids="t1,t2" />`) -> BOTH preserved
    const teamAndScopedTasks = resolveMasterMessageTemplate({
      msg: {
        role: "assistant",
        content: "已创建小队并列出关联任务：",
        relatedTaskIds: ["team:team-1"],
        uiCards: [{ type: "tasks", taskIds: ["t1", "t2"] }],
      },
      relatedTeams: TEAMS,
      relatedTasks: [],
    });
    expect(teamAndScopedTasks.kind).toBe("assistant_dispatch");
    expect(teamAndScopedTasks.dispatchScope).toBe("team");
    expect(teamAndScopedTasks.hasTasksCard).toBe(true);
    expect(teamAndScopedTasks.hasUnscopedTasksCard).toBe(false);
    expect(teamAndScopedTasks.renderableCards).toEqual([
      { type: "tasks", taskIds: ["t1", "t2"] },
    ]);
    expect(Array.from(teamAndScopedTasks.scopedTasksCardIds)).toEqual([
      "t1",
      "t2",
    ]);

    // 2. Exact overlap between relatedTasks and scoped tasks card -> card renders cleanly, no dispatch duplication
    const overlapTasks = resolveMasterMessageTemplate({
      msg: {
        role: "assistant",
        content: "这是你要的两个任务：",
        relatedTaskIds: ["t1", "t2"],
        uiCards: [{ type: "tasks", taskIds: ["t1", "t2"] }],
      },
      relatedTeams: [],
      relatedTasks: [TASKS[0], TASKS[1]],
    });
    expect(overlapTasks.kind).toBe("assistant_card");
    expect(overlapTasks.renderableCards).toEqual([
      { type: "tasks", taskIds: ["t1", "t2"] },
    ]);

    // 3. Unscoped global tasks card alongside related team continues to be suppressed
    const teamAndUnscopedTasks = resolveMasterMessageTemplate({
      msg: {
        role: "assistant",
        content: "已拉起小队处理此任务。",
        relatedTaskIds: ["team:team-1"],
        uiCards: [{ type: "tasks", filter: "active" }],
      },
      relatedTeams: TEAMS,
      relatedTasks: [],
    });
    expect(teamAndUnscopedTasks.kind).toBe("assistant_dispatch");
    expect(teamAndUnscopedTasks.renderableCards).toEqual([]);
    expect(teamAndUnscopedTasks.hasTasksCard).toBe(false);
  });

  it("preserves prior turn nextActions after cancelling a Master turn and respects compaction boundaries", () => {
    const runningTask = makeTask({
      id: "t-run",
      title: "核查镜像并生成测试部署包",
      status: "running",
    });
    const taskMap = new Map<string, Task>([[runningTask.id, runningTask]]);

    const priorAssistant: MasterMessage = {
      id: "m1",
      role: "assistant",
      content: "已通知 Worker 修复并验证。",
      relatedTaskIds: [runningTask.id],
      nextActions: [
        { label: "再次刷新任务详情", prompt: "查看进展", send: true },
        { label: "停止该任务", prompt: "停止任务", send: true },
      ],
      createdAt: 1000,
    };
    const userTurn: MasterMessage = {
      id: "m2",
      role: "user",
      content: "查看任务详情",
      relatedTaskIds: [],
      createdAt: 2000,
    };
    const cancelledTurn: MasterMessage = {
      id: "m3",
      role: "assistant",
      content: "已手动取消本轮请求（取消前可能已触发部分工具调用，请留意任务看板）。",
      relatedTaskIds: [runningTask.id],
      nextActions: [],
      createdAt: 3000,
    };

    // Preserves prior explicit suggestions after cancellation instead of vanishing
    const resolvedAfterCancel = resolveComposerNextActions(
      [priorAssistant, userTurn, cancelledTurn],
      taskMap,
      TEAMS,
      "zh-CN"
    );
    expect(resolvedAfterCancel.map((c) => c.label)).toEqual([
      "再次刷新任务详情",
      "停止该任务",
    ]);

    // Falls back to running-task actions when cancelled on the very first turn
    const firstTurnCancelled = resolveComposerNextActions(
      [userTurn, cancelledTurn],
      taskMap,
      TEAMS,
      "zh-CN"
    );
    expect(firstTurnCancelled.map((c) => c.label)).toEqual([
      "刷新任务进展",
      "停止该任务",
    ]);

    // Never leaks pre-compaction suggestions across a compaction divider
    const compactionDivider: MasterMessage = {
      id: "m4",
      role: "system_event",
      content:
        "📦 已压缩会话上下文（底层会话已重建，后续对话更轻快）\n\n### 摘要\n- ok",
      relatedTaskIds: [],
      createdAt: 4000,
    };
    expect(
      resolveComposerNextActions(
        [priorAssistant, compactionDivider],
        taskMap,
        TEAMS,
        "zh-CN"
      )
    ).toEqual([]);
  });

  it("generates fallback merge/diff action chip for completed main_branch tasks just like worktree", () => {
    const doneMainBranch = makeTask({
      id: "t-main-done",
      title: "统一主目录分配",
      status: "done",
      isolationType: "main_branch",
      workdir: "/repo/agent-teams",
      branchName: "feat/unified-1234",
      baseBranch: "main",
      diffFilesCount: 3,
      diffAdditions: 42,
      diffDeletions: 8,
    });
    const taskMap = new Map<string, Task>([[doneMainBranch.id, doneMainBranch]]);
    const assistantMsg: MasterMessage = {
      id: "m-main-done",
      role: "assistant",
      content: "任务已完成，请验收。",
      relatedTaskIds: [doneMainBranch.id],
      nextActions: [],
      createdAt: 5000,
    };

    const actions = resolveComposerNextActions(
      [assistantMsg],
      taskMap,
      TEAMS,
      "zh-CN"
    );
    expect(actions.map((c) => c.label)).toContain("检查 Diff 并合回主分支");
  });
});
