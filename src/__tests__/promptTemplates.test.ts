import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  buildPromptTemplateApplication,
  clearPromptTemplateStorage,
  CUSTOM_TEMPLATES_STORAGE_KEY,
  deleteCustomPromptTemplate,
  getBuiltinPromptTemplateById,
  getBuiltinPromptTemplates,
  loadCustomPromptTemplates,
  loadPinnedTemplateIds,
  loadRecentTemplateIds,
  recordRecentTemplateUse,
  resolvePromptTemplates,
  togglePinnedTemplateId,
  upsertCustomPromptTemplate,
} from "../utils/promptTemplates";
import {
  projectToMention,
  resolveComposerPrefill,
} from "../components/composer/mentionHelpers";
import { ComposerTemplateMenu } from "../components/composer/ComposerTemplateMenu";
import type { Project, SkillDef } from "../types";

function createMockStorage(): Storage {
  const map = new Map<string, string>();
  return {
    get length() {
      return map.size;
    },
    clear() {
      map.clear();
    },
    getItem(key: string) {
      return map.has(key) ? map.get(key)! : null;
    },
    key(index: number) {
      return [...map.keys()][index] ?? null;
    },
    removeItem(key: string) {
      map.delete(key);
    },
    setItem(key: string, value: string) {
      map.set(key, String(value));
    },
  };
}

const SAMPLE_PROJECT: Project = {
  id: "proj-1",
  name: "agent-teams",
  path: "/repo/agent-teams",
  description: "Baton orchestrator",
  defaultMode: "auto",
  initScript: null,
  defaultInstructions: "",
  createdAt: 1000,
};

const SAMPLE_PROJECT_B: Project = {
  id: "proj-2",
  name: "baton-web",
  path: "/repo/baton-web",
  description: "Web console",
  defaultMode: "auto",
  initScript: null,
  defaultInstructions: "",
  createdAt: 2000,
};

const SAMPLE_SKILLS: SkillDef[] = [
  {
    id: "team",
    cmd: "/team",
    category: "orchestrate",
    categoryLabel: "派活与协作",
    label: "跨引擎协作小队",
    desc: "写审闭环",
    placeholder: "",
    icon: "users",
    executionMode: "playbook",
    source: "builtin",
    target: "master",
    projectName: null,
    requiresTarget: true,
    autoSend: false,
    directAction: null,
    promptSeed: null,
    aliases: ["team"],
  },
  {
    id: "status",
    cmd: "/status",
    category: "workspace",
    categoryLabel: "工作台",
    label: "全局巡检",
    desc: "查看状态",
    placeholder: "",
    icon: "list-checks",
    executionMode: "playbook",
    source: "builtin",
    target: "master",
    projectName: null,
    requiresTarget: false,
    autoSend: true,
    directAction: null,
    promptSeed: null,
    aliases: ["status"],
  },
];

describe("promptTemplates utility and ComposerTemplateMenu", () => {
  const originalWindow = globalThis.window;

  beforeEach(() => {
    const storage = createMockStorage();
    Object.defineProperty(globalThis, "window", {
      value: { localStorage: storage },
      configurable: true,
      writable: true,
    });
    clearPromptTemplateStorage();
  });

  afterEach(() => {
    clearPromptTemplateStorage();
    Object.defineProperty(globalThis, "window", {
      value: originalWindow,
      configurable: true,
      writable: true,
    });
  });

  it("provides bilingual built-in templates free of internal MCP tool or JSON field leaks", () => {
    const zh = getBuiltinPromptTemplates("zh-CN");
    const en = getBuiltinPromptTemplates("en-US");
    expect(zh.length).toBeGreaterThanOrEqual(8);
    expect(en.length).toBe(zh.length);

    const forbidden = [
      "create_team",
      "dispatch_task",
      "native_team",
      "deliver_task",
      "run_task_verification",
    ];
    for (const tpl of [...zh, ...en]) {
      expect(tpl.title.trim().length).toBeGreaterThan(0);
      expect(tpl.prompt.trim().length).toBeGreaterThan(0);
      const combined = `${tpl.title} ${tpl.description} ${tpl.prompt}`;
      for (const leak of forbidden) {
        expect(combined).not.toContain(leak);
      }
    }
  });

  it("persists custom templates, handles malformed storage, and cleans up pinned/recent on delete", () => {
    window.localStorage.setItem(CUSTOM_TEMPLATES_STORAGE_KEY, "{not-valid-json");
    expect(loadCustomPromptTemplates()).toEqual([]);

    const created = upsertCustomPromptTemplate({
      title: "发布前冒烟检查",
      description: "检查构建与关键路径",
      prompt: "请检查构建产物与关键路径是否正常。",
      category: "ops",
      needsProject: true,
      autoSend: true,
    });
    expect(created).toHaveLength(1);
    const id = created[0].id;
    const initialCreatedAt = created[0].createdAt;

    const updated = upsertCustomPromptTemplate({
      id,
      title: "发布前全量冒烟",
      prompt: "请执行全量冒烟与验证检查。",
      category: "ops",
      needsProject: true,
      autoSend: false,
    });
    expect(updated).toHaveLength(1);
    expect(updated[0].title).toBe("发布前全量冒烟");
    expect(updated[0].createdAt).toBe(initialCreatedAt);

    togglePinnedTemplateId(id);
    recordRecentTemplateUse(id);
    expect(loadPinnedTemplateIds()).toContain(id);
    expect(loadRecentTemplateIds()).toContain(id);

    const afterDelete = deleteCustomPromptTemplate(id);
    expect(afterDelete).toHaveLength(0);
    expect(loadPinnedTemplateIds()).not.toContain(id);
    expect(loadRecentTemplateIds()).not.toContain(id);
  });

  it("ranks pinned first, then recent, then custom, and supports category + multi-token filtering", () => {
    const custom = upsertCustomPromptTemplate({
      title: "我的并发检查",
      prompt: "检查并发锁顺序与死锁风险",
      category: "inspect",
    })[0];

    recordRecentTemplateUse("builtin-clean-workspaces");
    togglePinnedTemplateId("builtin-bug-triage");

    const all = resolvePromptTemplates("zh-CN");
    expect(all[0].id).toBe("builtin-bug-triage");
    expect(all[0].pinned).toBe(true);
    expect(all[1].id).toBe("builtin-clean-workspaces");

    const pinnedOnly = resolvePromptTemplates("zh-CN", { category: "pinned" });
    expect(pinnedOnly.map((t) => t.id)).toEqual(["builtin-bug-triage"]);

    const customOnly = resolvePromptTemplates("zh-CN", { category: "custom" });
    expect(customOnly.map((t) => t.id)).toEqual([custom.id]);

    const queried = resolvePromptTemplates("zh-CN", { query: "并发 死锁" });
    expect(queried.map((t) => t.id)).toEqual([custom.id]);
  });

  it("builds structured template applications respecting autoSend, forceEdit, needsProject, and skills", () => {
    const statusTpl = getBuiltinPromptTemplates("zh-CN").find(
      (t) => t.id === "builtin-global-status"
    )!;
    const teamTpl = getBuiltinPromptTemplates("zh-CN").find(
      (t) => t.id === "builtin-build-review-team"
    )!;

    // Auto-send non-project template sends directly
    const directSend = buildPromptTemplateApplication(statusTpl, {
      availableSkills: SAMPLE_SKILLS,
    });
    expect(directSend.mode).toBe("send");
    expect(directSend.skillId).toBe("status");

    // Shift+Click (forceEdit) switches autoSend template into fill mode
    const shiftEdit = buildPromptTemplateApplication(statusTpl, {
      availableSkills: SAMPLE_SKILLS,
      forceEdit: true,
    });
    expect(shiftEdit.mode).toBe("fill");
    expect(shiftEdit.prefill.replaceInput).toBe(true);

    // Project template attaches targetProject mention cleanly and matches skill
    const teamFill = buildPromptTemplateApplication(teamTpl, {
      targetProject: SAMPLE_PROJECT,
      availableSkills: SAMPLE_SKILLS,
    });
    expect(teamFill.mode).toBe("fill");
    expect(teamFill.skillId).toBe("team");
    expect(teamFill.mentions).toEqual([projectToMention(SAMPLE_PROJECT)]);

    // Custom autoSend template needing project falls back to fill when no project is attached
    const customAutoProject = {
      id: "custom-auto",
      title: "Auto Check",
      description: "",
      prompt: "Run smoke checks",
      category: "ops" as const,
      icon: "sparkles",
      skillId: "nonexistent",
      needsProject: true,
      autoSend: true,
      source: "custom" as const,
    };
    const withoutProj = buildPromptTemplateApplication(customAutoProject, {
      availableSkills: SAMPLE_SKILLS,
    });
    expect(withoutProj.mode).toBe("fill");
    expect(withoutProj.skillId).toBeNull();

    const withProj = buildPromptTemplateApplication(customAutoProject, {
      targetProject: SAMPLE_PROJECT,
      availableSkills: SAMPLE_SKILLS,
    });
    expect(withProj.mode).toBe("send");
    expect(withProj.mentions).toHaveLength(1);
  });

  it("resolves structured ComposerPrefill with skillId and replaceInput without string round-tripping", () => {
    const resolved = resolveComposerPrefill(
      {
        skillId: "team",
        mentions: [projectToMention(SAMPLE_PROJECT)],
        text: "组建开发与只读审查小队",
        replaceInput: true,
      },
      [],
      { projects: [SAMPLE_PROJECT], teams: [], tasks: [] },
      SAMPLE_SKILLS
    );
    expect(resolved.matchedSkillId).toBe("team");
    expect(resolved.mentions).toEqual([projectToMention(SAMPLE_PROJECT)]);
    expect(resolved.nextInput).toBe("组建开发与只读审查小队");

    // Explicit replaceInput with empty text clears textarea cleanly
    const cleared = resolveComposerPrefill(
      { text: "", skillId: null, replaceInput: true },
      [],
      { projects: [SAMPLE_PROJECT], teams: [], tasks: [] },
      SAMPLE_SKILLS
    );
    expect(cleared.nextInput).toBe("");
    expect(cleared.matchedSkillId).toBeNull();
  });

  it("replaces stale project mentions cleanly when switching target project, clearing to None, or quick-dispatching across projects", () => {
    const teamTpl = getBuiltinPromptTemplates("zh-CN").find(
      (t) => t.id === "builtin-build-review-team"
    )!;
    const taskMention = {
      kind: "task" as const,
      id: "task-99",
      label: "Fix auth",
      subtitle: "agent-teams",
    };
    const existingMentions = [projectToMention(SAMPLE_PROJECT), taskMention];

    // Switch target project from proj-1 -> proj-2: replaces proj-1, keeps task mention
    const switched = buildPromptTemplateApplication(teamTpl, {
      currentMentions: existingMentions,
      targetProject: SAMPLE_PROJECT_B,
      availableSkills: SAMPLE_SKILLS,
      replaceProjectMentions: true,
    });
    expect(switched.mentions).toEqual([
      taskMention,
      projectToMention(SAMPLE_PROJECT_B),
    ]);
    expect(switched.prefill.replaceProjectMentions).toBe(true);

    // Switch target project to "None" (null): removes proj-1, keeps task mention
    const clearedProject = buildPromptTemplateApplication(teamTpl, {
      currentMentions: existingMentions,
      targetProject: null,
      availableSkills: SAMPLE_SKILLS,
      replaceProjectMentions: true,
    });
    expect(clearedProject.mentions).toEqual([taskMention]);

    // Sequential resolveComposerPrefill with replaceProjectMentions replaces old project cleanly
    const afterFirst = resolveComposerPrefill(
      {
        skillId: "team",
        mentions: [projectToMention(SAMPLE_PROJECT)],
        text: "first",
        replaceInput: true,
        replaceProjectMentions: true,
      },
      [taskMention],
      { projects: [SAMPLE_PROJECT, SAMPLE_PROJECT_B], teams: [], tasks: [] },
      SAMPLE_SKILLS
    );
    expect(afterFirst.mentions).toEqual([
      taskMention,
      projectToMention(SAMPLE_PROJECT),
    ]);

    const afterSecond = resolveComposerPrefill(
      {
        skillId: "audit",
        mentions: [projectToMention(SAMPLE_PROJECT_B)],
        text: "second",
        replaceInput: true,
        replaceProjectMentions: true,
      },
      afterFirst.mentions,
      { projects: [SAMPLE_PROJECT, SAMPLE_PROJECT_B], teams: [], tasks: [] },
      SAMPLE_SKILLS
    );
    expect(afterSecond.mentions).toEqual([
      taskMention,
      projectToMention(SAMPLE_PROJECT_B),
    ]);

    // Built-in lookup helper stays single source of truth for workspace quick actions
    expect(
      getBuiltinPromptTemplateById("builtin-global-status", "zh-CN")?.skillId
    ).toBe("status");
    expect(
      getBuiltinPromptTemplateById("builtin-clean-workspaces", "en-US")?.skillId
    ).toBe("clean");
    expect(getBuiltinPromptTemplateById("nonexistent", "zh-CN")).toBeNull();
  });

  it("renders ComposerTemplateMenu trigger cleanly in both zh-CN and en-US", () => {
    const zhHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(ComposerTemplateMenu, {
          projects: [SAMPLE_PROJECT],
          skills: SAMPLE_SKILLS,
          currentMentions: [],
          currentDraftText: "",
          currentSkillId: null,
          onApplyTemplate: () => {},
        }),
      })
    );
    expect(zhHtml).toContain("composer-templates-trigger");
    expect(zhHtml).toContain("模板");

    const enHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(ComposerTemplateMenu, {
          projects: [SAMPLE_PROJECT],
          skills: SAMPLE_SKILLS,
          currentMentions: [],
          currentDraftText: "",
          currentSkillId: null,
          onApplyTemplate: () => {},
        }),
      })
    );
    expect(enHtml).toContain("Templates");
  });
});
