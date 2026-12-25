import { describe, expect, it } from "vitest";
import {
  filterSkills,
  groupSkills,
  parseLeadingSkillTag,
  resolveDirectDiffTarget,
} from "../components/composer/skillHelpers";
import type { Project, SkillDef, Task } from "../types";

const SAMPLE_SKILLS: SkillDef[] = [
  {
    id: "guide",
    cmd: "/guide",
    category: "workspace",
    categoryLabel: "工作台",
    label: "打开新手指引",
    desc: "打开 60 秒交互式快速上手清单",
    placeholder: "",
    icon: "help-circle",
    executionMode: "direct_action",
    source: "builtin",
    requiresTarget: false,
    autoSend: false,
    directAction: "open_onboarding",
    promptSeed: null,
    aliases: ["guide", "help", "新手", "指引"],
  },
  {
    id: "audit",
    cmd: "/audit",
    category: "orchestrate",
    categoryLabel: "派活与协作",
    label: "并行只读深度审计",
    desc: "多视角只读排查架构、安全与并发风险",
    placeholder: "选择 @项目...",
    icon: "shield-check",
    executionMode: "playbook",
    source: "builtin",
    requiresTarget: true,
    autoSend: false,
    directAction: null,
    promptSeed: "发起并行只读深度审计",
    aliases: ["audit", "审计", "体检", "并发"],
  },
  {
    id: "diff",
    cmd: "/diff",
    category: "inspect",
    categoryLabel: "代码与版本",
    label: "直出最新 Diff",
    desc: "0 延迟打开项目或任务双栏 Diff",
    placeholder: "选择 @项目...",
    icon: "file-diff",
    executionMode: "direct_or_playbook",
    source: "builtin",
    requiresTarget: true,
    autoSend: false,
    directAction: "open_diff_view",
    promptSeed: "直接打开最新代码 Diff",
    aliases: ["diff", "改动", "差异"],
  },
  {
    id: "merge",
    cmd: "/merge",
    category: "ship",
    categoryLabel: "验收与收尾",
    label: "验收并合并分支",
    desc: "汇总已完成 Worktree Diff 并合回主分支",
    placeholder: "回车检查全部...",
    icon: "git-merge",
    executionMode: "playbook",
    source: "builtin",
    requiresTarget: false,
    autoSend: false,
    directAction: null,
    promptSeed: "检查已完成 Worktree 并协助合并",
    aliases: ["merge", "合并", "worktree"],
  },
];

function makeProject(id: string, name: string): Project {
  return {
    id,
    name,
    path: `/workspace/${name}`,
    description: "",
    defaultMode: "auto",
    initScript: null,
    defaultInstructions: "",
    createdAt: 1,
  };
}

function makeTask(id: string, title: string, projectName: string): Task {
  return {
    id,
    projectId: `p-${projectName}`,
    projectName,
    title,
    prompt: "p",
    status: "done",
    mode: "auto",
    model: "m",
    isolationType: "worktree",
    workdir: `/wt/${id}`,
    branchName: `agent/${id}`,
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
    memberName: "",
    lastActivityAt: 1,
    createdAt: 1,
    updatedAt: 1,
  };
}

describe("skillHelpers", () => {
  it("filters skills by cmd slug, localized text, and Chinese/English aliases", () => {
    expect(filterSkills(SAMPLE_SKILLS, "").length).toBe(4);
    expect(filterSkills(SAMPLE_SKILLS, "体检").map((s) => s.id)).toEqual(["audit"]);
    expect(filterSkills(SAMPLE_SKILLS, "DIFF")[0]?.id).toBe("diff");
    expect(filterSkills(SAMPLE_SKILLS, "差异").map((s) => s.id)).toEqual(["diff"]);
    expect(filterSkills(SAMPLE_SKILLS, "新手").map((s) => s.id)).toEqual(["guide"]);
    expect(filterSkills(SAMPLE_SKILLS, "worktree").map((s) => s.id)).toEqual(["merge"]);
    expect(filterSkills(SAMPLE_SKILLS, "nonexistent")).toEqual([]);
  });

  it("groups skills into canonical workflow category order", () => {
    const groups = groupSkills(SAMPLE_SKILLS);
    expect(groups.map((g) => g.category)).toEqual([
      "orchestrate",
      "inspect",
      "ship",
      "workspace",
    ]);
    expect(groups[0].items[0].id).toBe("audit");
  });

  it("resolves unambiguous single targets for zero-latency /diff and falls back on questions", () => {
    const projects = [
      makeProject("p1", "agent-teams"),
      makeProject("p2", "cbdc-chain"),
    ];
    const tasks = [
      makeTask("t1", "更新README功能与特色", "agent-teams"),
      makeTask("t2", "同名任务", "agent-teams"),
      makeTask("t3", "同名任务", "cbdc-chain"),
    ];

    // Exact @project and bare project name open immediately
    expect(resolveDirectDiffTarget("@agent-teams", projects, tasks)).toEqual({
      kind: "project",
      projectId: "p1",
    });
    expect(resolveDirectDiffTarget("cbdc-chain", projects, tasks)).toEqual({
      kind: "project",
      projectId: "p2",
    });

    // Exact task mention opens task diff directly
    expect(
      resolveDirectDiffTarget("「更新README功能与特色」", projects, tasks)
    ).toEqual({ kind: "task", taskId: "t1" });

    // Disambiguated duplicate task title opens the exact project's task
    expect(
      resolveDirectDiffTarget("「同名任务」(cbdc-chain)", projects, tasks)
    ).toEqual({ kind: "task", taskId: "t3" });
    // Ambiguous duplicate title without project hint falls back to Master
    expect(resolveDirectDiffTarget("「同名任务」", projects, tasks)).toBeNull();

    // Extra natural-language question falls back to Master open_diff_view + summary
    expect(
      resolveDirectDiffTarget("@agent-teams 顺便总结改动风险", projects, tasks)
    ).toBeNull();

    // Empty input with multiple projects falls back, but sole project opens directly
    expect(resolveDirectDiffTarget("", projects, tasks)).toBeNull();
    expect(resolveDirectDiffTarget("", [projects[0]], tasks)).toEqual({
      kind: "project",
      projectId: "p1",
    });
  });

  it("parses leading [/cmd] skill tag cleanly for message badge rendering", () => {
    expect(parseLeadingSkillTag("[/audit] @agent-teams 检查安全")).toEqual({
      cmd: "/audit",
      body: "@agent-teams 检查安全",
    });
    expect(parseLeadingSkillTag("[/status]")).toEqual({
      cmd: "/status",
      body: "",
    });
    expect(parseLeadingSkillTag("普通自然语言消息")).toBeNull();
  });
});
