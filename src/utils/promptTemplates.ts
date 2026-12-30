import type { Locale } from "../i18n";
import type { Project, SkillDef } from "../types";
import {
  addMentionUnique,
  projectToMention,
  type ComposerMention,
  type ComposerPrefill,
} from "../components/composer/mentionTypes";

export type PromptTemplateCategory = "build" | "inspect" | "ops" | "custom";
export type PromptTemplateFilter = "all" | "pinned" | PromptTemplateCategory;

export interface PromptTemplate {
  id: string;
  title: string;
  description: string;
  prompt: string;
  category: PromptTemplateCategory;
  icon: string;
  /** Optional built-in skill ID (e.g. `"team"`, `"audit"`, `"ship"`, `"status"`, `"clean"`, `"swarm"`). */
  skillId?: string | null;
  /** True when the template normally operates on a target `@project`. */
  needsProject?: boolean;
  /** When true, clicking sends immediately (Shift+Click always fills for editing). */
  autoSend?: boolean;
  /** Search keywords / aliases (bilingual). */
  keywords?: string[];
  source: "builtin" | "custom";
  createdAt?: number;
  updatedAt?: number;
}

export interface CustomPromptTemplateInput {
  id?: string;
  title: string;
  description?: string;
  prompt: string;
  category?: PromptTemplateCategory;
  skillId?: string | null;
  needsProject?: boolean;
  autoSend?: boolean;
}

export interface ResolvedPromptTemplate extends PromptTemplate {
  pinned: boolean;
  recentIndex: number;
}

export const CUSTOM_TEMPLATES_STORAGE_KEY = "baton.promptTemplates.v1";
export const PINNED_TEMPLATES_STORAGE_KEY = "baton.promptTemplates.pinned.v1";
export const RECENT_TEMPLATES_STORAGE_KEY = "baton.promptTemplates.recent.v1";
export const MAX_CUSTOM_TEMPLATES = 40;
export const MAX_RECENT_TEMPLATES = 6;

function getStorage(): Storage | null {
  try {
    if (typeof window === "undefined" || !window.localStorage) return null;
    return window.localStorage;
  } catch {
    return null;
  }
}

interface BuiltinTemplateSpec {
  id: string;
  category: Exclude<PromptTemplateCategory, "custom">;
  icon: string;
  skillId?: string;
  needsProject: boolean;
  autoSend: boolean;
  keywords: string[];
  titleZh: string;
  titleEn: string;
  descZh: string;
  descEn: string;
  promptZh: string;
  promptEn: string;
}

const BUILTIN_TEMPLATE_SPECS: readonly BuiltinTemplateSpec[] = [
  {
    id: "builtin-build-review-team",
    category: "build",
    icon: "users",
    skillId: "team",
    needsProject: true,
    autoSend: false,
    keywords: ["team", "写审", "小队", "开发", "审查", "build", "review"],
    titleZh: "写-审闭环开发",
    titleEn: "Build + Review Team",
    descZh: "组建开发 + 异构只读审查小队，补单测并跑通全量验证门禁",
    descEn: "Spin up a coder + read-only reviewer team with full test verification",
    promptZh:
      "组建开发与异构只读审查小队实现以下需求，补全单元测试并跑通全量验证门禁：",
    promptEn:
      "Form a coder + read-only reviewer team to implement the following, add unit tests, and pass all verification checks: ",
  },
  {
    id: "builtin-plan-then-build",
    category: "build",
    icon: "compass",
    skillId: "team",
    needsProject: true,
    autoSend: false,
    keywords: ["plan", "方案", "设计", "先方案", "拍板", "architecture"],
    titleZh: "先出方案再开工",
    titleEn: "Plan First, Then Build",
    descZh: "先派只读视角产出 1 页精炼方案，等你拍板后再组建写审小队开工",
    descEn: "Draft a 1-page read-only plan for sign-off before spawning a build team",
    promptZh:
      "先出方案再开工：先只读调研并输出 1 页精炼方案（目标边界、影响文件、验证点），等我拍板后再组建写审小队实现：",
    promptEn:
      "Plan first: run a read-only investigation and present a concise 1-page plan (scope, affected files, test plan) for my approval before building: ",
  },
  {
    id: "builtin-ship-pipeline",
    category: "build",
    icon: "rocket",
    skillId: "ship",
    needsProject: true,
    autoSend: false,
    keywords: ["ship", "交付", "流水线", "端到端", "发布", "pr", "merge"],
    titleZh: "端到端交付流水线",
    titleEn: "End-to-End Ship Pipeline",
    descZh: "一站式推进实现 → 异构审查 → 确定性验证门禁 → 按策略合入或提 PR",
    descEn: "Drive build -> cross-CLI review -> verification gate -> merge or PR",
    promptZh:
      "按端到端交付流水线推进以下需求（实现、异构审查、验证门禁并按项目策略收尾）：",
    promptEn:
      "Run the end-to-end delivery pipeline (build, cross-CLI review, verification gate, and safe delivery) for: ",
  },
  {
    id: "builtin-native-swarm",
    category: "build",
    icon: "zap",
    skillId: "swarm",
    needsProject: true,
    autoSend: false,
    keywords: ["swarm", "并行", "多agent", "攻坚", "拆解", "multi-agent"],
    titleZh: "原生多 Agent 攻坚",
    titleEn: "Native Multi-Agent Swarm",
    descZh: "启用当前引擎原生多 Agent 深度并行拆解复杂重构或排查任务",
    descEn: "Launch engine-native multi-agent swarm for parallel deep decomposition",
    promptZh: "启用原生多 Agent 并行拆解并攻克以下复杂任务：",
    promptEn:
      "Use engine-native multi-agent swarm to decompose and tackle this complex task: ",
  },
  {
    id: "builtin-readonly-audit",
    category: "inspect",
    icon: "shield-check",
    skillId: "audit",
    needsProject: true,
    autoSend: false,
    keywords: ["audit", "体检", "安全", "并发", "架构", "只读", "review"],
    titleZh: "只读深度体检",
    titleEn: "Read-Only Deep Audit",
    descZh: "并行排查架构、安全与并发隐患，按 P0/P1/P2 输出只读改进清单",
    descEn: "Parallel read-only audit for architecture, security & concurrency (P0/P1/P2)",
    promptZh:
      "只读并行排查架构、安全与并发风险，按 P0/P1/P2 输出带文件路径与行号的改进清单（绝不修改代码）。",
    promptEn:
      "Run a parallel read-only audit for architecture, security, and concurrency risks, reporting P0/P1/P2 findings with file paths and line numbers without editing code.",
  },
  {
    id: "builtin-bug-triage",
    category: "inspect",
    icon: "search-code",
    skillId: "audit",
    needsProject: true,
    autoSend: false,
    keywords: ["bug", "排查", "根因", "定位", "故障", "debug", "triage"],
    titleZh: "Bug 根因定位",
    titleEn: "Bug Root-Cause Triage",
    descZh: "先只读定位根因、复现路径与影响范围，再决定是否直接修复",
    descEn: "Trace root cause, repro path, and blast radius read-only before fixing",
    promptZh:
      "只读定位以下问题的根因、复现路径与影响范围，先给出最小修复方案再确认改动：",
    promptEn:
      "Investigate read-only to find the root cause, repro steps, and blast radius, then propose a minimal fix before editing: ",
  },
  {
    id: "builtin-code-review",
    category: "inspect",
    icon: "file-diff",
    skillId: "audit",
    needsProject: true,
    autoSend: false,
    keywords: ["cr", "review", "diff", "代码审查", "边界", "pr"],
    titleZh: "变更代码 Review",
    titleEn: "Change & Diff Review",
    descZh: "聚焦最新改动做只读 Code Review，重点核验边界条件与测试覆盖",
    descEn: "Read-only review of recent changes focusing on edge cases and test coverage",
    promptZh:
      "对最新代码改动做只读 Code Review，按 P0/P1/P2 检查逻辑正确性、边界条件、并发安全与测试覆盖。",
    promptEn:
      "Perform a read-only code review of the latest changes, checking correctness, edge cases, concurrency safety, and test coverage (P0/P1/P2).",
  },
  {
    id: "builtin-global-status",
    category: "ops",
    icon: "list-checks",
    skillId: "status",
    needsProject: false,
    autoSend: true,
    keywords: ["status", "巡检", "进度", "状态", "活跃", "overview"],
    titleZh: "全局进度巡检",
    titleEn: "Global Status Check",
    descZh: "一键汇总全部活跃任务、协作小队进度与待我处理的审批/验收",
    descEn: "One-click summary of active tasks, teams, and pending approvals",
    promptZh: "巡检当前全部活跃任务、协作小队进度与待审批/验收事项。",
    promptEn:
      "Summarize all active tasks, collaboration teams, and items waiting for my approval or review.",
  },
  {
    id: "builtin-clean-workspaces",
    category: "ops",
    icon: "trash",
    skillId: "clean",
    needsProject: false,
    autoSend: true,
    keywords: ["clean", "清理", "归档", "worktree", "解散", "gc", "archive"],
    titleZh: "归档与工作区清理",
    titleEn: "Archive & Clean Workspaces",
    descZh: "一键安全归档已完成任务，排查可安全回收的无改动 Worktree",
    descEn: "Safely archive finished tasks and inspect cleanable worktrees",
    promptZh: "归档已完成任务，并检查可安全清理的无未合并改动 Worktree 与已结束小队。",
    promptEn:
      "Safely archive completed tasks and check cleanable worktrees and finished teams.",
  },
  {
    id: "builtin-cross-repo-sync",
    category: "ops",
    icon: "git-merge",
    skillId: "team",
    needsProject: true,
    autoSend: false,
    keywords: ["跨仓", "联动", "契约", "cross-repo", "sync", "api"],
    titleZh: "跨仓契约联动",
    titleEn: "Cross-Repo Contract Sync",
    descZh: "多仓库协作小队同步接口契约变更并各自跑通本仓测试门禁",
    descEn: "Coordinate a multi-repo team to sync API contracts and pass each repo's tests",
    promptZh: "组建跨仓联动小队同步以下接口契约变更，并各自跑通本仓验证门禁：",
    promptEn:
      "Coordinate a cross-repo team to sync the following contract changes and pass each repo's test suite: ",
  },
];

export function getBuiltinPromptTemplates(locale: Locale): PromptTemplate[] {
  const isEn = locale === "en-US";
  return BUILTIN_TEMPLATE_SPECS.map((spec) => ({
    id: spec.id,
    title: isEn ? spec.titleEn : spec.titleZh,
    description: isEn ? spec.descEn : spec.descZh,
    prompt: isEn ? spec.promptEn : spec.promptZh,
    category: spec.category,
    icon: spec.icon,
    skillId: spec.skillId ?? null,
    needsProject: spec.needsProject,
    autoSend: spec.autoSend,
    keywords: spec.keywords,
    source: "builtin",
  }));
}

export function getBuiltinPromptTemplateById(
  id: string,
  locale: Locale
): PromptTemplate | null {
  return getBuiltinPromptTemplates(locale).find((tpl) => tpl.id === id) ?? null;
}

function normalizeCustomTemplate(raw: unknown): PromptTemplate | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const id = typeof r.id === "string" ? r.id.trim() : "";
  const title = typeof r.title === "string" ? r.title.trim() : "";
  const prompt = typeof r.prompt === "string" ? r.prompt.trim() : "";
  if (!id || !title || !prompt) return null;
  const categoryRaw = typeof r.category === "string" ? r.category : "custom";
  const category: PromptTemplateCategory =
    categoryRaw === "build" ||
    categoryRaw === "inspect" ||
    categoryRaw === "ops" ||
    categoryRaw === "custom"
      ? categoryRaw
      : "custom";
  return {
    id,
    title,
    description: typeof r.description === "string" ? r.description.trim() : "",
    prompt,
    category,
    icon: typeof r.icon === "string" && r.icon.trim() ? r.icon.trim() : "sparkles",
    skillId:
      typeof r.skillId === "string" && r.skillId.trim() ? r.skillId.trim() : null,
    needsProject: Boolean(r.needsProject),
    autoSend: Boolean(r.autoSend),
    keywords: Array.isArray(r.keywords)
      ? r.keywords.filter((x): x is string => typeof x === "string")
      : [],
    source: "custom",
    createdAt: typeof r.createdAt === "number" ? r.createdAt : undefined,
    updatedAt: typeof r.updatedAt === "number" ? r.updatedAt : undefined,
  };
}

export function loadCustomPromptTemplates(): PromptTemplate[] {
  const storage = getStorage();
  if (!storage) return [];
  try {
    const raw = storage.getItem(CUSTOM_TEMPLATES_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .map(normalizeCustomTemplate)
      .filter((t): t is PromptTemplate => t !== null)
      .slice(0, MAX_CUSTOM_TEMPLATES);
  } catch {
    return [];
  }
}

export function saveCustomPromptTemplates(items: PromptTemplate[]): void {
  const storage = getStorage();
  if (!storage) return;
  try {
    const trimmed = items.slice(0, MAX_CUSTOM_TEMPLATES);
    if (trimmed.length === 0) {
      storage.removeItem(CUSTOM_TEMPLATES_STORAGE_KEY);
    } else {
      storage.setItem(CUSTOM_TEMPLATES_STORAGE_KEY, JSON.stringify(trimmed));
    }
  } catch {
    // Ignore storage quota errors gracefully
  }
}

export function upsertCustomPromptTemplate(
  input: CustomPromptTemplateInput
): PromptTemplate[] {
  const title = input.title.trim();
  const prompt = input.prompt.trim();
  if (!title || !prompt) return loadCustomPromptTemplates();

  const existing = loadCustomPromptTemplates();
  const now = Date.now();
  const targetId =
    input.id?.trim() ||
    `custom-${now.toString(36)}-${Math.random().toString(36).slice(2, 6)}`;

  const nextItem: PromptTemplate = {
    id: targetId,
    title,
    description: (input.description ?? "").trim(),
    prompt,
    category: input.category ?? "custom",
    icon: "sparkles",
    skillId: input.skillId ?? null,
    needsProject: Boolean(input.needsProject),
    autoSend: Boolean(input.autoSend),
    keywords: [],
    source: "custom",
    createdAt: existing.find((x) => x.id === targetId)?.createdAt ?? now,
    updatedAt: now,
  };

  const without = existing.filter((x) => x.id !== targetId);
  const next = [nextItem, ...without].slice(0, MAX_CUSTOM_TEMPLATES);
  saveCustomPromptTemplates(next);
  return next;
}

export function deleteCustomPromptTemplate(id: string): PromptTemplate[] {
  const next = loadCustomPromptTemplates().filter((x) => x.id !== id);
  saveCustomPromptTemplates(next);
  // Also clean up pinned/recent references
  const pinned = loadPinnedTemplateIds().filter((x) => x !== id);
  saveIdList(PINNED_TEMPLATES_STORAGE_KEY, pinned);
  const recent = loadRecentTemplateIds().filter((x) => x !== id);
  saveIdList(RECENT_TEMPLATES_STORAGE_KEY, recent);
  return next;
}

function loadIdList(key: string): string[] {
  const storage = getStorage();
  if (!storage) return [];
  try {
    const raw = storage.getItem(key);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is string => typeof item === "string" && item.trim().length > 0
    );
  } catch {
    return [];
  }
}

function saveIdList(key: string, ids: string[]): void {
  const storage = getStorage();
  if (!storage) return;
  try {
    if (ids.length === 0) {
      storage.removeItem(key);
    } else {
      storage.setItem(key, JSON.stringify(ids));
    }
  } catch {
    // Ignore storage write errors
  }
}

export function loadPinnedTemplateIds(): string[] {
  return loadIdList(PINNED_TEMPLATES_STORAGE_KEY);
}

export function togglePinnedTemplateId(id: string): string[] {
  const cur = loadPinnedTemplateIds();
  const exists = cur.includes(id);
  const next = exists ? cur.filter((x) => x !== id) : [id, ...cur];
  saveIdList(PINNED_TEMPLATES_STORAGE_KEY, next);
  return next;
}

export function loadRecentTemplateIds(): string[] {
  return loadIdList(RECENT_TEMPLATES_STORAGE_KEY).slice(0, MAX_RECENT_TEMPLATES);
}

export function recordRecentTemplateUse(id: string): string[] {
  const cur = loadRecentTemplateIds().filter((x) => x !== id);
  const next = [id, ...cur].slice(0, MAX_RECENT_TEMPLATES);
  saveIdList(RECENT_TEMPLATES_STORAGE_KEY, next);
  return next;
}

export function clearPromptTemplateStorage(): void {
  const storage = getStorage();
  if (!storage) return;
  try {
    storage.removeItem(CUSTOM_TEMPLATES_STORAGE_KEY);
    storage.removeItem(PINNED_TEMPLATES_STORAGE_KEY);
    storage.removeItem(RECENT_TEMPLATES_STORAGE_KEY);
  } catch {
    // Ignore
  }
}

/**
 * Merges custom + built-in templates with pinned & recent ordering and optional
 * category/keyword filtering.
 */
export function resolvePromptTemplates(
  locale: Locale,
  options?: {
    customTemplates?: PromptTemplate[];
    pinnedIds?: string[];
    recentIds?: string[];
    category?: PromptTemplateFilter;
    query?: string;
  }
): ResolvedPromptTemplate[] {
  const custom = options?.customTemplates ?? loadCustomPromptTemplates();
  const pinnedIds = options?.pinnedIds ?? loadPinnedTemplateIds();
  const recentIds = options?.recentIds ?? loadRecentTemplateIds();
  const pinnedSet = new Set(pinnedIds);
  const recentIndexById = new Map<string, number>();
  recentIds.forEach((id, idx) => recentIndexById.set(id, idx));

  const combined: ResolvedPromptTemplate[] = [
    ...custom,
    ...getBuiltinPromptTemplates(locale),
  ].map((tpl) => ({
    ...tpl,
    pinned: pinnedSet.has(tpl.id),
    recentIndex: recentIndexById.get(tpl.id) ?? -1,
  }));

  const category = options?.category ?? "all";
  const q = (options?.query ?? "").trim().toLowerCase();

  const filtered = combined.filter((tpl) => {
    if (category === "pinned" && !tpl.pinned) return false;
    if (
      category !== "all" &&
      category !== "pinned" &&
      tpl.category !== category &&
      !(category === "custom" && tpl.source === "custom")
    ) {
      return false;
    }
    if (!q) return true;
    const haystack = [
      tpl.title,
      tpl.description,
      tpl.prompt,
      tpl.skillId ?? "",
      ...(tpl.keywords ?? []),
    ]
      .join(" ")
      .toLowerCase();
    return q.split(/\s+/).every((token) => haystack.includes(token));
  });

  return filtered.sort((a, b) => {
    if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
    const aRecent = a.recentIndex >= 0;
    const bRecent = b.recentIndex >= 0;
    if (aRecent !== bRecent) return aRecent ? -1 : 1;
    if (aRecent && bRecent && a.recentIndex !== b.recentIndex) {
      return a.recentIndex - b.recentIndex;
    }
    if (a.source !== b.source) return a.source === "custom" ? -1 : 1;
    return 0;
  });
}

export interface AppliedTemplatePlan {
  mode: "send" | "fill";
  prefill: ComposerPrefill;
  skillId: string | null;
  text: string;
  mentions: ComposerMention[];
}

/**
 * Resolves applying a prompt template into either an immediate send or a structured
 * composer prefill (attaching target project mention & matched skill cleanly without
 * string-encoded round-tripping).
 */
export function buildPromptTemplateApplication(
  template: PromptTemplate,
  context: {
    currentMentions?: ComposerMention[];
    targetProject?: Project | null;
    availableSkills?: ReadonlyArray<Pick<SkillDef, "id">>;
    forceEdit?: boolean;
    /** When true, replaces existing project mentions with `targetProject` (or removes them if null). */
    replaceProjectMentions?: boolean;
  }
): AppliedTemplatePlan {
  const replaceProjectMentions = Boolean(context.replaceProjectMentions);
  let mentions = replaceProjectMentions
    ? (context.currentMentions ?? []).filter((m) => m.kind !== "project")
    : [...(context.currentMentions ?? [])];
  if (context.targetProject) {
    mentions = addMentionUnique(mentions, projectToMention(context.targetProject));
  }

  const matchedSkillId =
    template.skillId &&
    (!context.availableSkills ||
      context.availableSkills.some(
        (s) => s.id.toLowerCase() === template.skillId!.toLowerCase()
      ))
      ? template.skillId
      : null;

  const hasProjectMention = mentions.some((m) => m.kind === "project");
  const canAutoSend =
    Boolean(template.autoSend) &&
    !context.forceEdit &&
    (!template.needsProject || hasProjectMention);

  const prefill: ComposerPrefill = {
    text: template.prompt,
    mentions,
    skillId: matchedSkillId,
    replaceInput: true,
    replaceProjectMentions,
  };

  return {
    mode: canAutoSend ? "send" : "fill",
    prefill,
    skillId: matchedSkillId,
    text: template.prompt,
    mentions,
  };
}
