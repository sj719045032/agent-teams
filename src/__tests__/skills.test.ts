import { describe, expect, it } from "vitest";
import {
  filterSkills,
  groupSkills,
  parseLeadingSkillTag,
} from "../components/composer/skillHelpers";
import type { SkillDef } from "../types";

const FLAGSHIP_SKILLS: SkillDef[] = [
  {
    id: "team",
    cmd: "/team",
    category: "orchestrate",
    categoryLabel: "派活与协作",
    label: "组建协作小队",
    desc: "跨 CLI / 跨仓库异构小队协作",
    placeholder: "选择 @项目 并描述目标...",
    icon: "users",
    executionMode: "playbook",
    source: "builtin",
    requiresTarget: true,
    autoSend: false,
    directAction: null,
    promptSeed: "组建跨引擎协作小队",
    aliases: ["team", "小队", "协作"],
  },
  {
    id: "swarm",
    cmd: "/swarm",
    category: "orchestrate",
    categoryLabel: "派活与协作",
    label: "单引擎原生 Swarm",
    desc: "透传引擎原生多 Agent 并发编排",
    placeholder: "选择 @项目 并描述任务...",
    icon: "network",
    executionMode: "playbook",
    source: "builtin",
    requiresTarget: true,
    autoSend: false,
    directAction: null,
    promptSeed: "发起原生多 Agent Swarm",
    aliases: ["swarm", "蜂群", "并发"],
  },
  {
    id: "audit",
    cmd: "/audit",
    category: "inspect",
    categoryLabel: "代码与版本",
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
    id: "status",
    cmd: "/status",
    category: "workspace",
    categoryLabel: "工作台",
    label: "全局态势巡检",
    desc: "汇总活跃任务、小队与待审批状态",
    placeholder: "",
    icon: "radar",
    executionMode: "playbook",
    source: "builtin",
    requiresTarget: false,
    autoSend: true,
    directAction: null,
    promptSeed: "巡检全部活跃任务与小队",
    aliases: ["status", "状态", "巡检"],
  },
  {
    id: "clean",
    cmd: "/clean",
    category: "ship",
    categoryLabel: "验收与收尾",
    label: "归档与 Worktree 清理",
    desc: "归档已完成任务并回收孤儿 Worktree",
    placeholder: "",
    icon: "trash-2",
    executionMode: "playbook",
    source: "builtin",
    requiresTarget: false,
    autoSend: false,
    directAction: null,
    promptSeed: "归档已完成任务并清理冗余 Worktree",
    aliases: ["clean", "清理", "worktree"],
  },
];

describe("skillHelpers", () => {
  it("filters flagship skills by cmd slug, localized text, and Chinese/English aliases", () => {
    expect(filterSkills(FLAGSHIP_SKILLS, "").length).toBe(5);
    expect(filterSkills(FLAGSHIP_SKILLS, "体检").map((s) => s.id)).toEqual([
      "audit",
    ]);
    expect(filterSkills(FLAGSHIP_SKILLS, "TEAM")[0]?.id).toBe("team");
    expect(filterSkills(FLAGSHIP_SKILLS, "蜂群").map((s) => s.id)).toEqual([
      "swarm",
    ]);
    expect(filterSkills(FLAGSHIP_SKILLS, "巡检").map((s) => s.id)).toEqual([
      "status",
    ]);
    expect(filterSkills(FLAGSHIP_SKILLS, "worktree").map((s) => s.id)).toEqual([
      "clean",
    ]);
    expect(filterSkills(FLAGSHIP_SKILLS, "nonexistent")).toEqual([]);
  });

  it("groups skills into canonical workflow category order for future >6 skill expansion", () => {
    const groups = groupSkills(FLAGSHIP_SKILLS);
    expect(groups.map((g) => g.category)).toEqual([
      "orchestrate",
      "inspect",
      "ship",
      "workspace",
    ]);
    expect(groups[0].items.map((s) => s.id)).toEqual(["team", "swarm"]);
    expect(groups[1].items.map((s) => s.id)).toEqual(["audit"]);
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
