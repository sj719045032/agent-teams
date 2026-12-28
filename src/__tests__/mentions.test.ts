import { describe, expect, it } from "vitest";
import {
  addMentionUnique,
  buildMentionPaletteGroups,
  extractRelatedEntityIds,
  flattenMentionGroups,
  mentionKey,
  parseUserMessageContent,
  popLastMention,
  projectToMention,
  reconcileMentionsWithRelatedIds,
  refreshMentionsFromEntities,
  removeMentionByKey,
  resolveComposerPrefill,
  serializeComposerMentions,
  stripMentionTrigger,
  taskToMention,
  teamToMention,
} from "../components/composer/mentionHelpers";
import { MENTION_VISUAL_CONFIG } from "../components/composer/MentionChip";
import type { Project, Task, TeamDetail } from "../types";

const PROJECTS: Project[] = [
  {
    id: "proj-1",
    name: "TokenTable-Unlocker",
    path: "/repo/tokentable-unlocker",
    description: "Token unlock protocol",
    defaultMode: "auto",
    initScript: null,
    defaultInstructions: "",
    createdAt: 1000,
  },
  {
    id: "proj-2",
    name: "agent-teams",
    path: "/repo/agent-teams",
    description: "Multi-agent orchestrator",
    defaultMode: "turbo",
    initScript: null,
    defaultInstructions: "",
    createdAt: 2000,
  },
  {
    id: "proj-3",
    name: "My App Space",
    path: "/repo/my-app-space",
    description: "Project with spaces",
    defaultMode: "auto",
    initScript: null,
    defaultInstructions: "",
    createdAt: 3000,
  },
];

function makeTask(overrides: Partial<Task> & { id: string; title: string }): Task {
  return {
    projectId: "proj-2",
    projectName: "agent-teams",
    prompt: "do work",
    status: "running",
    mode: "auto",
    model: "gemini-4-hydrogen-low",
    provider: "agy",
    isolationType: "worktree",
    workdir: "/tmp/wt",
    branchName: "feat/test",
    baseBranch: "main",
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
    lastActivityAt: 1000,
    createdAt: 1000,
    updatedAt: 1000,
    ...overrides,
  };
}

const TASKS: Task[] = [
  makeTask({
    id: "task-1",
    title: "修复鉴权中间件",
    projectId: "proj-1",
    projectName: "TokenTable-Unlocker",
    status: "waiting_input",
    lastActivityAt: 5000,
  }),
  makeTask({
    id: "task-2",
    title: "优化输入框芯片栏",
    projectId: "proj-2",
    projectName: "agent-teams",
    status: "running",
    lastActivityAt: 4000,
  }),
  makeTask({
    id: "task-member",
    title: "@auditor · 安全审查",
    projectId: "proj-2",
    projectName: "agent-teams",
    status: "done",
    teamId: "team-1",
    memberName: "auditor",
    lastActivityAt: 6000,
  }),
  makeTask({
    id: "task-archived",
    title: "历史归档任务",
    projectId: "proj-2",
    projectName: "agent-teams",
    status: "archived",
    lastActivityAt: 9000,
  }),
];

const TEAMS: TeamDetail[] = [
  {
    team: {
      id: "team-1",
      title: "agent-teams 代码审计小队",
      goal: "并发安全与架构审计",
      status: "completed",
      maxHandoffRounds: 8,
      handoffRoundsUsed: 2,
      createdAt: 1000,
      updatedAt: 3000,
    },
    members: [TASKS[2]],
    messages: [],
  },
  {
    team: {
      id: "team-disbanded",
      title: "已解散旧小队",
      goal: "旧目标",
      status: "disbanded",
      maxHandoffRounds: 8,
      handoffRoundsUsed: 1,
      createdAt: 500,
      updatedAt: 900,
    },
    members: [],
    messages: [],
  },
];

describe("mentionHelpers", () => {
  it("deduplicates, removes, and pops mention chips cleanly", () => {
    const p1 = projectToMention(PROJECTS[0]);
    const t1 = teamToMention(TEAMS[0]);
    const k1 = taskToMention(TASKS[0]);

    let list = addMentionUnique([], p1);
    list = addMentionUnique(list, p1);
    list = addMentionUnique(list, { ...p1, id: "synthetic-dup" });
    expect(list).toHaveLength(1);

    list = addMentionUnique(list, t1);
    list = addMentionUnique(list, k1);
    expect(list.map((m) => m.kind)).toEqual(["project", "team", "task"]);

    const withoutTeam = removeMentionByKey(list, mentionKey(t1));
    expect(withoutTeam.map((m) => m.kind)).toEqual(["project", "task"]);

    const popped = popLastMention(withoutTeam);
    expect(popped.map((m) => m.kind)).toEqual(["project"]);
    expect(popLastMention([])).toEqual([]);
  });

  it("strips active @query trigger while preserving preceding user prose", () => {
    expect(stripMentionTrigger("@tok", 0)).toBe("");
    expect(stripMentionTrigger("   @tok", 3)).toBe("");
    expect(stripMentionTrigger("请帮我看看 @aud", 6)).toBe("请帮我看看 ");
  });

  it("groups @ candidates in active-first order (Teams -> Tasks -> Projects by recency), caps unfiltered groups, and lifts cap on query/category filter", () => {
    const groups = buildMentionPaletteGroups({
      projects: PROJECTS,
      teams: TEAMS,
      tasks: TASKS,
      query: "",
    });

    expect(groups.map((g) => g.kind)).toEqual(["team", "task", "project"]);
    // Disbanded team is excluded
    expect(groups[0].items.map((x) => x.mention.id)).toEqual(["team-1"]);
    // Archived task and team-member sub-task are excluded; waiting_input ranks before running
    expect(groups[1].items.map((x) => x.mention.id)).toEqual([
      "task-1",
      "task-2",
    ]);
    // Projects sorted by most recent task activity: proj-2 (archived task-archived=9000 / member=6000) -> proj-1 (5000) -> proj-3 (0)
    expect(groups[2].items.map((x) => x.mention.id)).toEqual([
      "proj-2",
      "proj-1",
      "proj-3",
    ]);
    expect(groups[2].totalCount).toBe(3);

    // Already mounted mentions are filtered out from candidates
    const filtered = buildMentionPaletteGroups({
      projects: PROJECTS,
      teams: TEAMS,
      tasks: TASKS,
      query: "agent-teams",
      selectedMentions: [projectToMention(PROJECTS[1])],
    });
    expect(filtered.map((g) => g.kind)).toEqual(["team", "task"]);
    expect(flattenMentionGroups(filtered).map((x) => x.key)).toEqual([
      "team:team-1",
      "task:task-2",
    ]);

    // Unfiltered view caps large project lists at 5 while preserving totalCount;
    // picking categoryFilter="project" lifts the cap to show every project.
    const manyProjects: Project[] = Array.from({ length: 8 }, (_, idx) => ({
      id: `p-${idx}`,
      name: `repo-${idx}`,
      path: `/tmp/repo-${idx}`,
      description: "",
      defaultMode: "auto",
      initScript: null,
      defaultInstructions: "",
      createdAt: idx + 1,
    }));
    const capped = buildMentionPaletteGroups({
      projects: manyProjects,
      teams: [],
      tasks: [],
      query: "",
    });
    expect(capped[0].items).toHaveLength(5);
    expect(capped[0].totalCount).toBe(8);

    const expanded = buildMentionPaletteGroups({
      projects: manyProjects,
      teams: [],
      tasks: [],
      query: "",
      categoryFilter: "project",
    });
    expect(expanded[0].items).toHaveLength(8);
    expect(expanded[0].totalCount).toBe(8);
  });

  it("serializes mentions cleanly for Master compatibility and round-trips into structured bubble chips", () => {
    const mentions = [
      projectToMention(PROJECTS[0]),
      teamToMention(TEAMS[0]),
      taskToMention(TASKS[0]),
    ];

    const zhPayload = serializeComposerMentions(
      mentions,
      "帮我汇总最新结论并合并改动",
      "zh-CN"
    );
    expect(zhPayload).toBe(
      "@TokenTable-Unlocker 小队「agent-teams 代码审计小队」 任务「修复鉴权中间件」(TokenTable-Unlocker) 帮我汇总最新结论并合并改动"
    );

    const parsedZh = parseUserMessageContent(`[/audit] ${zhPayload}`, {
      projects: PROJECTS,
      teams: TEAMS,
      tasks: TASKS,
    });
    expect(parsedZh.skillCmd).toBe("/audit");
    expect(parsedZh.mentions).toEqual(mentions);
    expect(parsedZh.body).toBe("帮我汇总最新结论并合并改动");

    const enPayload = serializeComposerMentions(
      [projectToMention(PROJECTS[2]), teamToMention(TEAMS[0]), taskToMention(TASKS[1])],
      "Summarize latest status",
      "en-US"
    );
    expect(enPayload).toBe(
      'Project "My App Space" Team "agent-teams 代码审计小队" Task "优化输入框芯片栏" (agent-teams) Summarize latest status'
    );

    const parsedEn = parseUserMessageContent(enPayload, {
      projects: PROJECTS,
      teams: TEAMS,
      tasks: TASKS,
    });
    expect(parsedEn.skillCmd).toBeNull();
    expect(parsedEn.mentions.map((m) => [m.kind, m.id])).toEqual([
      ["project", "proj-3"],
      ["team", "team-1"],
      ["task", "task-2"],
    ]);
    expect(parsedEn.body).toBe("Summarize latest status");
  });

  it("parses legacy plain-text mentions cleanly without falsely converting normal quoted prose", () => {
    const legacy = parseUserMessageContent(
      "@TokenTable-Unlocker 「agent-teams 代码审计小队」(agent-teams) 帮我看看进展",
      { projects: PROJECTS, teams: TEAMS, tasks: TASKS }
    );
    expect(legacy.mentions).toEqual([
      projectToMention(PROJECTS[0]),
      teamToMention(TEAMS[0]),
    ]);
    expect(legacy.body).toBe("帮我看看进展");

    const deletedEntityExplicit = parseUserMessageContent(
      '小队「历史小队」 任务「旧任务」(old-repo) 查看记录',
      { projects: [], teams: [], tasks: [] }
    );
    expect(deletedEntityExplicit.mentions).toEqual([
      { kind: "team", id: "team:历史小队", label: "历史小队" },
      {
        kind: "task",
        id: "task:旧任务:old-repo",
        label: "旧任务",
        subtitle: "old-repo",
      },
    ]);
    expect(deletedEntityExplicit.body).toBe("查看记录");

    const normalProse = parseUserMessageContent(
      "「React 19」有哪些重要更新？",
      { projects: PROJECTS, teams: TEAMS, tasks: TASKS }
    );
    expect(normalProse.mentions).toEqual([]);
    expect(normalProse.body).toBe("「React 19」有哪些重要更新？");
  });

  it("defines distinct lucide icons and semantic color schemes for all three entity kinds", () => {
    expect(MENTION_VISUAL_CONFIG.project.icon).toBeDefined();
    expect(MENTION_VISUAL_CONFIG.team.icon).toBeDefined();
    expect(MENTION_VISUAL_CONFIG.task.icon).toBeDefined();
    expect(MENTION_VISUAL_CONFIG.project.icon).not.toBe(
      MENTION_VISUAL_CONFIG.team.icon
    );
    expect(MENTION_VISUAL_CONFIG.team.icon).not.toBe(
      MENTION_VISUAL_CONFIG.task.icon
    );
    expect(MENTION_VISUAL_CONFIG.project.composerPill).toContain("sky");
    expect(MENTION_VISUAL_CONFIG.team.composerPill).toContain("violet");
    expect(MENTION_VISUAL_CONFIG.task.composerPill).toContain("teal");
  });

  it("resolves structured ComposerPrefill directly into deduplicated chips without string round-tripping", () => {
    const ctx = { projects: PROJECTS, teams: TEAMS, tasks: TASKS };

    // Task quote (including archived task + optional diff hint) mounts as structured task chip
    const quotedArchived = resolveComposerPrefill(
      { mentions: [taskToMention(TASKS[3])], text: "请总结这次改动" },
      [],
      ctx,
      []
    );
    expect(quotedArchived.mentions).toEqual([taskToMention(TASKS[3])]);
    expect(quotedArchived.nextInput).toBe("请总结这次改动");

    // Project quote with spaces mounts directly as project chip and preserves existing chips without duplicates
    const quotedSpaceProject = resolveComposerPrefill(
      { mentions: [projectToMention(PROJECTS[2])] },
      quotedArchived.mentions,
      ctx,
      []
    );
    expect(quotedSpaceProject.mentions).toEqual([
      taskToMention(TASKS[3]),
      projectToMention(PROJECTS[2]),
    ]);
    expect(quotedSpaceProject.nextInput).toBeNull();

    // Duplicate quote does not add a second chip
    const dup = resolveComposerPrefill(
      { mentions: [projectToMention(PROJECTS[2])] },
      quotedSpaceProject.mentions,
      ctx,
      []
    );
    expect(dup.mentions).toHaveLength(2);
  });

  it("refreshes in-flight composer chips and reconciles persisted user bubbles after task rename", () => {
    const renamedTasks = TASKS.map((t) =>
      t.id === "task-1" ? { ...t, title: "Cbdc 需求反馈" } : t
    );

    // 1. Composer chip updates live by ID
    const liveChips = refreshMentionsFromEntities([taskToMention(TASKS[0])], {
      projects: PROJECTS,
      teams: TEAMS,
      tasks: renamedTasks,
    });
    expect(liveChips[0].id).toBe("task-1");
    expect(liveChips[0].label).toBe("Cbdc 需求反馈");

    // 2. Sending extracts authoritative entity IDs from chips and inline tokens
    const relatedIds = extractRelatedEntityIds(
      [taskToMention(TASKS[0])],
      "查看 任务「修复鉴权中间件」(TokenTable-Unlocker) 详情",
      { projects: PROJECTS, teams: TEAMS, tasks: TASKS }
    );
    expect(relatedIds).toEqual(["task-1"]);

    // 3. Persisted user bubble re-binds renamed task via relatedTaskIds so title updates and stays clickable
    const parsedAfterRename = parseUserMessageContent(
      "任务「修复鉴权中间件」(TokenTable-Unlocker) 针对 Phase 0 输出计划",
      { projects: PROJECTS, teams: TEAMS, tasks: renamedTasks }
    );
    expect(parsedAfterRename.mentions[0].id.startsWith("task:")).toBe(true);
    const reconciled = reconcileMentionsWithRelatedIds(
      parsedAfterRename.mentions,
      relatedIds,
      { projects: PROJECTS, teams: TEAMS, tasks: renamedTasks }
    );
    expect(reconciled[0].id).toBe("task-1");
    expect(reconciled[0].label).toBe("Cbdc 需求反馈");
  });
});
