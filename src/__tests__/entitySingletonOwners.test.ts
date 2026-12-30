import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { appStoreActions } from "../store/appStore";
import {
  computeLatestEntityOwners,
  computeLatestSingletonOwners,
} from "../components/widgets/widgetDirectives";
import { MasterMessageRow } from "../components/MasterMessageRow";
import type { WidgetContext } from "../components/widgets/WidgetRegistry";
import type { MasterMessage, Task, TeamDetail } from "../types";

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: overrides.id ?? "task-1",
    projectId: overrides.projectId ?? "proj-1",
    projectName: overrides.projectName ?? "cbdc-chain",
    title: overrides.title ?? "核查镜像并生成测试部署包",
    prompt: "check images",
    status: overrides.status ?? "running",
    mode: "turbo",
    model: "gemini-4-neon-high",
    provider: "agy",
    isolationType: "direct",
    workdir: "/tmp/cbdc-chain",
    branchName: null,
    baseBranch: "dev",
    agyConversationId: null,
    latestStepText: overrides.latestStepText ?? "执行命令: cat cbdc-deployment/...",
    finalSummary: null,
    errorMessage: null,
    waitingReason: null,
    totalTokens: 0,
    diffFilesCount: 0,
    diffAdditions: 0,
    diffDeletions: 0,
    teamId: overrides.teamId ?? null,
    memberName: overrides.memberName ?? "",
    lastActivityAt: 1_700_000_002_000,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_002_000,
    ...overrides,
  };
}

function makeTeam(id: string, title: string, memberTaskId: string): TeamDetail {
  return {
    team: {
      id,
      title,
      goal: "ship",
      status: "active",
      maxHandoffRounds: 8,
      handoffRoundsUsed: 1,
      createdAt: 1_700_000_000_000,
      updatedAt: 1_700_000_001_000,
    },
    members: [makeTask({ id: memberTaskId, teamId: id, memberName: "coder" })],
    messages: [],
  };
}

const dummyWidgetContext: WidgetContext = {
  onInspectTask: () => {},
  onOpenTeamBoard: () => {},
  onStopTask: () => {},
  onResumeTask: () => {},
  onResumeTeam: () => {},
  onDisbandTeam: () => {},
  onQuickApprove: () => {},
  onQuickMerge: () => {},
  onArchiveTask: () => {},
  onArchiveAllDone: () => {},
  onQuoteTaskToMaster: () => {},
  onQuoteProjectToMaster: () => {},
  onDeleteProject: () => {},
  onRegisterRepo: async () => {},
  onPromptMaster: () => {},
};

describe("computeLatestEntityOwners & MasterMessageRow live-singleton deduplication", () => {
  it("assigns ownership strictly to the newest message per task and team (including member->team)", () => {
    const t1 = makeTask({ id: "t-1" });
    const t2 = makeTask({ id: "t-2", title: "另一项任务" });
    const team = makeTeam("tm-1", "修复小队", "t-mem-1");
    const taskMap = new Map<string, Task>([
      [t1.id, t1],
      [t2.id, t2],
      ["t-mem-1", team.members[0]],
    ]);
    const teamMap = new Map<string, TeamDetail>([[team.team.id, team]]);

    const messages = [
      { id: "m-1", role: "assistant", relatedTaskIds: ["t-1", "team:tm-1"] },
      { id: "m-2", role: "user", relatedTaskIds: ["t-1"] },
      { id: "m-3", role: "assistant", relatedTaskIds: ["t-1", "t-2"] },
      { id: "m-4", role: "assistant", relatedTaskIds: ["t-mem-1"] },
    ];

    const owners = computeLatestEntityOwners(messages, taskMap, teamMap);
    expect(owners["task:t-1"]).toBe("m-3");
    expect(owners["task:t-2"]).toBe("m-3");
    expect(owners["team:tm-1"]).toBe("m-4");
  });

  it("renders a sleek static reference chip on superseded older messages and a full live InlineTaskCard only on the newest message", () => {
    const task = makeTask({
      id: "t-cbdc",
      projectName: "cbdc-chain",
      title: "核查镜像并生成测试部署包",
      latestStepText: "执行命令: cat cbdc-deployment/charts/rb.yaml",
    });
    const taskMap = new Map<string, Task>([[task.id, task]]);
    const teamMap = new Map<string, TeamDetail>();

    const olderMsg: MasterMessage = {
      id: "m-old",
      role: "assistant",
      content: "Stage 1-10 已通过，Stage 11 受阻。",
      relatedTaskIds: [task.id],
      createdAt: 1_700_000_001_000,
    };
    const newerMsg: MasterMessage = {
      id: "m-new",
      role: "assistant",
      content: "已通知 Worker 评估是否通过修改 cbdc-tool 解决。",
      relatedTaskIds: [task.id],
      createdAt: 1_700_000_002_000,
    };

    const owners = computeLatestEntityOwners(
      [olderMsg, newerMsg],
      taskMap,
      teamMap
    );

    const renderRow = (msg: MasterMessage) =>
      renderToStaticMarkup(
        React.createElement(I18nProvider, {
          initialLocale: "zh-CN",
          children: React.createElement(MasterMessageRow, {
            msg,
            projects: [],
            allTasks: [task],
            allTeams: [],
            taskMap,
            teamMap,
            widgetContext: dummyWidgetContext,
            latestEntityOwners: owners,
            onInspectTask: () => {},
            onStopTask: () => {},
            onResumeTask: () => {},
            onQuickApprove: () => {},
            onArchiveTask: () => {},
            onQuoteTaskToMaster: () => {},
          }),
        })
      );

    const olderHtml = renderRow(olderMsg);
    const newerHtml = renderRow(newerMsg);

    // Older superseded message: renders compact static reference chip, NO live step / Stop button
    expect(olderHtml).toContain('data-entity-superseded="true"');
    expect(olderHtml).toContain("cbdc-chain");
    expect(olderHtml).toContain("核查镜像并生成测试部署包");
    expect(olderHtml).not.toContain("执行命令: cat cbdc-deployment/charts/rb.yaml");
    expect(olderHtml).not.toContain("inline-task-overflow-");

    // Newest owner message: renders full live InlineTaskCard with live step & actions
    expect(newerHtml).not.toContain('data-entity-superseded="true"');
    expect(newerHtml).toContain("执行命令: cat cbdc-deployment/charts/rb.yaml");
    expect(newerHtml).toContain("停止");
    expect(newerHtml).toContain("inline-task-overflow-");
  });

  it("renders both related team card and scoped TasksWidget in the same message without singleton collapse or entity duplication", () => {
    appStoreActions.resetStore();
    try {
      const archivedTask = makeTask({
        id: "t-archived",
        title: "已归档历史任务",
        status: "archived",
      });
      const activeTask = makeTask({
        id: "t-active",
        title: "正在执行的任务",
        status: "running",
      });
      const team = makeTeam("tm-9", "写审联调小队", "t-team-mem");
      const allTasks = [archivedTask, activeTask, ...team.members];
      const allTeams = [team];
      appStoreActions.setTasks(allTasks);
      appStoreActions.setTeams(allTeams);

      const taskMap = new Map<string, Task>(allTasks.map((t) => [t.id, t]));
      const teamMap = new Map<string, TeamDetail>([[team.team.id, team]]);

      // Earlier message owns global `"tasks"` live-singleton slot
      const earlierGlobalTasksMsg: MasterMessage = {
        id: "m-global",
        role: "assistant",
        content: "当前全局任务看板：",
        relatedTaskIds: [],
        uiCards: [{ type: "tasks", filter: "active" }],
        createdAt: 1_700_000_001_000,
      };
      // Newer message has BOTH a related team + overlapping related task AND a scoped `tasks` card
      const combinedMsg: MasterMessage = {
        id: "m-combined",
        role: "assistant",
        content: "已拉起小队，同时展示指定任务卡片：",
        relatedTaskIds: ["team:tm-9", "t-active"],
        uiCards: [{ type: "tasks", taskIds: ["t-active", "t-archived"] }],
        createdAt: 1_700_000_002_000,
      };

      const singletonOwners = computeLatestSingletonOwners(
        [earlierGlobalTasksMsg, combinedMsg],
        taskMap,
        teamMap
      );
      expect(singletonOwners.tasks).toBe("m-global");

      const entityOwners = computeLatestEntityOwners(
        [earlierGlobalTasksMsg, combinedMsg],
        taskMap,
        teamMap
      );

      const html = renderToStaticMarkup(
        React.createElement(I18nProvider, {
          initialLocale: "zh-CN",
          children: React.createElement(MasterMessageRow, {
            msg: combinedMsg,
            projects: [],
            allTasks,
            allTeams,
            taskMap,
            teamMap,
            widgetContext: dummyWidgetContext,
            latestSingletonOwners: singletonOwners,
            latestEntityOwners: entityOwners,
            onInspectTask: () => {},
            onStopTask: () => {},
            onResumeTask: () => {},
            onQuickApprove: () => {},
            onArchiveTask: () => {},
            onQuoteTaskToMaster: () => {},
          }),
        })
      );

      // Must NOT collapse into SupersededWidgetStub pointing to m-global
      expect(html).not.toContain("最新视图已在下方更新");
      // Must render BOTH the related team card AND the scoped TasksWidget (including archived task!)
      expect(html).toContain("写审联调小队");
      expect(html).toContain("正在执行的任务");
      expect(html).toContain("已归档历史任务");
      // Overlapping `t-active` must appear inside TasksWidget only once (not duplicated in MasterRelatedEntities)
      expect(html.split("正在执行的任务").length - 1).toBe(1);
    } finally {
      appStoreActions.resetStore();
    }
  });
});
