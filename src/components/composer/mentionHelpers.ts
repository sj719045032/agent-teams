import type { Locale } from "../../i18n";
import { selectActiveTeams, selectStandaloneTasks } from "../../store/appStore";
import type { Project, Task, TeamDetail } from "../../types";
import { parseLeadingSkillTag } from "./skillHelpers";

export type MentionEntityKind = "project" | "team" | "task";

export interface ComposerMention {
  kind: MentionEntityKind;
  /** Entity ID (project.id / team.id / task.id) or deterministic synthetic ID for historical refs. */
  id: string;
  /** Primary display name: project.name, team.title, or task.title. */
  label: string;
  /** Optional muted secondary label (e.g. task's projectName). */
  subtitle?: string;
}

/** Structured prefill payload passed from UI triggers (e.g. "Quote task/project to Master") without string round-tripping. */
export interface ComposerPrefill {
  text?: string;
  mentions?: ComposerMention[];
}

export interface ResolvedComposerPrefill {
  mentions: ComposerMention[];
  nextInput: string | null;
  matchedSkillId: string | null;
}

/**
 * Single source of truth resolving both structured `ComposerPrefill` payloads (task/project/team quotes)
 * and plain-text prefill templates into composer chip state + textarea text.
 */
export function resolveComposerPrefill(
  prefill: string | ComposerPrefill,
  currentMentions: ComposerMention[],
  context: MentionLookupContext,
  skills: Array<{ id: string; cmd: string }>
): ResolvedComposerPrefill {
  if (typeof prefill !== "string") {
    const incomingMentions = prefill.mentions ?? [];
    const nextMentions = incomingMentions.reduce(
      (acc, item) => addMentionUnique(acc, item),
      currentMentions
    );
    const trimmedText = prefill.text?.trim() ?? "";
    return {
      mentions: nextMentions,
      nextInput: trimmedText ? trimmedText : null,
      matchedSkillId: null,
    };
  }

  const parsed = parseUserMessageContent(prefill, context);
  const matchedSkill = parsed.skillCmd
    ? skills.find(
        (s) => s.cmd.toLowerCase() === parsed.skillCmd!.toLowerCase()
      ) ?? null
    : null;

  if (parsed.mentions.length > 0 && (!parsed.skillCmd || matchedSkill)) {
    const nextMentions = parsed.mentions.reduce(
      (acc, item) => addMentionUnique(acc, item),
      currentMentions
    );
    return {
      mentions: nextMentions,
      nextInput: parsed.body ? parsed.body : null,
      matchedSkillId: matchedSkill?.id ?? null,
    };
  }

  if (matchedSkill) {
    return {
      mentions: currentMentions,
      nextInput: parsed.body,
      matchedSkillId: matchedSkill.id,
    };
  }

  return {
    mentions: currentMentions,
    nextInput: prefill,
    matchedSkillId: null,
  };
}

export type MentionPaletteEntry =
  | {
      kind: "project";
      key: string;
      mention: ComposerMention;
      project: Project;
    }
  | {
      kind: "team";
      key: string;
      mention: ComposerMention;
      teamDetail: TeamDetail;
    }
  | {
      kind: "task";
      key: string;
      mention: ComposerMention;
      task: Task;
    };

export interface MentionPaletteGroup {
  kind: MentionEntityKind;
  items: MentionPaletteEntry[];
  /** Total matching items in this group before any display cap. */
  totalCount: number;
}

export interface MentionLookupContext {
  projects: Project[];
  teams: TeamDetail[];
  tasks: Task[];
}

export interface ParsedUserMessage {
  skillCmd: string | null;
  mentions: ComposerMention[];
  body: string;
}

export type UserBodySegment =
  | { kind: "text"; text: string }
  | { kind: "mention"; mention: ComposerMention; raw: string };

export function mentionKey(
  m: Pick<ComposerMention, "kind" | "id">
): string {
  return `${m.kind}:${m.id}`;
}

export function projectToMention(project: Project): ComposerMention {
  return {
    kind: "project",
    id: project.id,
    label: project.name,
  };
}

export function teamToMention(detail: TeamDetail): ComposerMention {
  return {
    kind: "team",
    id: detail.team.id,
    label: detail.team.title,
  };
}

export function taskToMention(task: Task): ComposerMention {
  return {
    kind: "task",
    id: task.id,
    label: task.title,
    subtitle: task.projectName || undefined,
  };
}

/**
 * Adds a structured reference chip while deduplicating by `(kind, id)` or exact `(kind, label, subtitle)`.
 */
export function addMentionUnique(
  list: ComposerMention[],
  item: ComposerMention
): ComposerMention[] {
  const key = mentionKey(item);
  const normLabel = item.label.trim().toLowerCase();
  const normSub = (item.subtitle ?? "").trim().toLowerCase();
  const exists = list.some(
    (m) =>
      mentionKey(m) === key ||
      (m.kind === item.kind &&
        m.label.trim().toLowerCase() === normLabel &&
        (m.subtitle ?? "").trim().toLowerCase() === normSub)
  );
  return exists ? list : [...list, item];
}

export function removeMentionByKey(
  list: ComposerMention[],
  key: string
): ComposerMention[] {
  const next = list.filter((m) => mentionKey(m) !== key);
  return next.length === list.length ? list : next;
}

export function popLastMention(list: ComposerMention[]): ComposerMention[] {
  return list.length === 0 ? list : list.slice(0, -1);
}

/**
 * Strips the active `@query` trigger token from composer text after mounting a chip.
 */
export function stripMentionTrigger(
  input: string,
  triggerStart: number
): string {
  const prefix = input.slice(0, Math.max(0, triggerStart));
  if (!prefix.trim()) return "";
  return prefix.replace(/[ \t]+$/, " ");
}

function teamSortRank(detail: TeamDetail): number {
  if (detail.team.status === "paused") return 0;
  if (
    detail.members.some((m) => m.status === "running" || m.status === "queued")
  ) {
    return 1;
  }
  if (detail.team.status === "active") return 2;
  if (detail.team.status === "completed") return 3;
  return 4;
}

function taskSortRank(task: Task): number {
  switch (task.status) {
    case "waiting_input":
      return 0;
    case "error":
      return 1;
    case "running":
    case "queued":
      return 2;
    case "stopped":
      return 3;
    case "done":
      return 4;
    default:
      return 5;
  }
}

export type MentionCategoryFilter = "all" | MentionEntityKind;

export interface BuildMentionPaletteOptions {
  projects: Project[];
  teams: TeamDetail[];
  tasks: Task[];
  query: string;
  selectedMentions?: ComposerMention[];
  categoryFilter?: MentionCategoryFilter;
  limits?: {
    projects?: number;
    teams?: number;
    tasks?: number;
  };
}

/**
 * Builds grouped `@` candidate sections in active-first order:
 * Active Teams -> Active Standalone Tasks -> Projects (sorted by recent task activity).
 *
 * When unfiltered (`query === ""` and `categoryFilter === "all"`), caps each section
 * cleanly so 50+ projects never bury active tasks; typing any query or picking a
 * category tab lifts the cap to show all matching items.
 * Excludes disbanded teams, team-member sub-tasks, archived tasks, and already-selected chips.
 */
export function buildMentionPaletteGroups({
  projects,
  teams,
  tasks,
  query,
  selectedMentions = [],
  categoryFilter = "all",
  limits,
}: BuildMentionPaletteOptions): MentionPaletteGroup[] {
  const q = query.trim().toLowerCase();
  const selectedKeys = new Set(selectedMentions.map(mentionKey));
  const isUnfilteredAll = !q && categoryFilter === "all";
  const maxTeams = limits?.teams ?? (isUnfilteredAll ? 4 : Number.POSITIVE_INFINITY);
  const maxTasks = limits?.tasks ?? (isUnfilteredAll ? 5 : Number.POSITIVE_INFINITY);
  const maxProjects =
    limits?.projects ?? (isUnfilteredAll ? 5 : Number.POSITIVE_INFINITY);

  // Rank projects by most recent task activity so actively worked repos float to the top
  const latestActivityByProject = new Map<string, number>();
  for (const task of tasks) {
    if (!task.projectId) continue;
    const prev = latestActivityByProject.get(task.projectId) ?? 0;
    if (task.lastActivityAt > prev) {
      latestActivityByProject.set(task.projectId, task.lastActivityAt);
    }
  }
  const sortedProjects = [...projects].sort((a, b) => {
    const actA = latestActivityByProject.get(a.id) ?? 0;
    const actB = latestActivityByProject.get(b.id) ?? 0;
    if (actA !== actB) return actB - actA;
    return b.createdAt - a.createdAt;
  });

  const allMatchingProjects: MentionPaletteEntry[] = [];
  if (categoryFilter === "all" || categoryFilter === "project") {
    for (const project of sortedProjects) {
      const key = `project:${project.id}`;
      if (selectedKeys.has(key)) continue;
      if (
        !q ||
        project.name.toLowerCase().includes(q) ||
        project.description.toLowerCase().includes(q)
      ) {
        allMatchingProjects.push({
          kind: "project",
          key,
          mention: projectToMention(project),
          project,
        });
      }
    }
  }

  const activeTeams = [...selectActiveTeams(teams)].sort((a, b) => {
    const rankDiff = teamSortRank(a) - teamSortRank(b);
    return rankDiff !== 0 ? rankDiff : b.team.updatedAt - a.team.updatedAt;
  });
  const allMatchingTeams: MentionPaletteEntry[] = [];
  if (categoryFilter === "all" || categoryFilter === "team") {
    for (const teamDetail of activeTeams) {
      const key = `team:${teamDetail.team.id}`;
      if (selectedKeys.has(key)) continue;
      const matches =
        !q ||
        teamDetail.team.title.toLowerCase().includes(q) ||
        teamDetail.team.goal.toLowerCase().includes(q) ||
        teamDetail.members.some(
          (m) =>
            (m.memberName ?? "").toLowerCase().includes(q) ||
            m.projectName.toLowerCase().includes(q)
        );
      if (matches) {
        allMatchingTeams.push({
          kind: "team",
          key,
          mention: teamToMention(teamDetail),
          teamDetail,
        });
      }
    }
  }

  const standaloneActiveTasks = [
    ...selectStandaloneTasks(tasks).filter((t) => t.status !== "archived"),
  ].sort((a, b) => {
    const rankDiff = taskSortRank(a) - taskSortRank(b);
    return rankDiff !== 0 ? rankDiff : b.lastActivityAt - a.lastActivityAt;
  });
  const allMatchingTasks: MentionPaletteEntry[] = [];
  if (categoryFilter === "all" || categoryFilter === "task") {
    for (const task of standaloneActiveTasks) {
      const key = `task:${task.id}`;
      if (selectedKeys.has(key)) continue;
      if (
        !q ||
        task.title.toLowerCase().includes(q) ||
        task.projectName.toLowerCase().includes(q)
      ) {
        allMatchingTasks.push({
          kind: "task",
          key,
          mention: taskToMention(task),
          task,
        });
      }
    }
  }

  const groups: MentionPaletteGroup[] = [];
  if (allMatchingTeams.length > 0) {
    groups.push({
      kind: "team",
      items: allMatchingTeams.slice(0, maxTeams),
      totalCount: allMatchingTeams.length,
    });
  }
  if (allMatchingTasks.length > 0) {
    groups.push({
      kind: "task",
      items: allMatchingTasks.slice(0, maxTasks),
      totalCount: allMatchingTasks.length,
    });
  }
  if (allMatchingProjects.length > 0) {
    groups.push({
      kind: "project",
      items: allMatchingProjects.slice(0, maxProjects),
      totalCount: allMatchingProjects.length,
    });
  }
  return groups;
}

export function flattenMentionGroups(
  groups: MentionPaletteGroup[]
): MentionPaletteEntry[] {
  const flat: MentionPaletteEntry[] = [];
  for (const group of groups) {
    for (const item of group.items) {
      flat.push(item);
    }
  }
  return flat;
}

function sanitizeBracketText(raw: string): string {
  return raw.replace(/[「」]/g, (ch) => (ch === "「" ? "『" : "』")).trim();
}

function sanitizeQuoteText(raw: string): string {
  return raw.replace(/"/g, "'").trim();
}

function formatSingleMention(
  mention: ComposerMention,
  locale: Locale
): string {
  const isEn = locale === "en-US";
  if (mention.kind === "project") {
    const clean = mention.label.trim();
    if (clean && !/[\s「」"()]/.test(clean)) {
      return `@${clean}`;
    }
    return isEn
      ? `Project "${sanitizeQuoteText(clean)}"`
      : `项目「${sanitizeBracketText(clean)}」`;
  }

  if (mention.kind === "team") {
    const title = mention.label.trim();
    return isEn
      ? `Team "${sanitizeQuoteText(title)}"`
      : `小队「${sanitizeBracketText(title)}」`;
  }

  const title = mention.label.trim();
  const projectName = mention.subtitle?.trim();
  if (isEn) {
    const base = `Task "${sanitizeQuoteText(title)}"`;
    return projectName ? `${base} (${projectName})` : base;
  }
  const base = `任务「${sanitizeBracketText(title)}」`;
  return projectName ? `${base}(${projectName})` : base;
}

/**
 * Serializes structured composer mentions + user text into a clean, natural-language
 * payload that the Master orchestrator understands directly and that round-trips cleanly
 * back into structured chips in user chat bubbles.
 */
export function serializeComposerMentions(
  mentions: ComposerMention[],
  body: string,
  locale: Locale
): string {
  const trimmedBody = body.trim();
  if (mentions.length === 0) return trimmedBody;
  const prefix = mentions.map((m) => formatSingleMention(m, locale)).join(" ");
  if (!trimmedBody) return prefix;
  return `${prefix} ${trimmedBody}`;
}

function isTokenBoundary(text: string, index: number): boolean {
  if (index >= text.length) return true;
  return /\s/.test(text[index]);
}

function findProjectByName(
  projects: Project[],
  name: string
): Project | undefined {
  const target = name.trim().toLowerCase();
  return projects.find((p) => p.name.trim().toLowerCase() === target);
}

function findTeamByTitle(
  teams: TeamDetail[],
  title: string
): TeamDetail | undefined {
  const target = title.trim().toLowerCase();
  return teams.find((d) => d.team.title.trim().toLowerCase() === target);
}

function findTaskByTitle(
  tasks: Task[],
  title: string,
  projectName?: string
): Task | undefined {
  const target = title.trim().toLowerCase();
  const proj = projectName?.trim().toLowerCase();
  if (proj) {
    const exact = tasks.find(
      (t) =>
        t.title.trim().toLowerCase() === target &&
        t.projectName.trim().toLowerCase() === proj
    );
    if (exact) return exact;
  }
  return tasks.find((t) => t.title.trim().toLowerCase() === target);
}

/**
 * Parses a persisted user message into:
 * - optional leading skill badge (`[/cmd]`)
 * - leading structured mentions (projects, teams, active tasks — including legacy plain text mentions)
 * - remaining clean prose body
 */
export function parseUserMessageContent(
  content: string,
  context: MentionLookupContext
): ParsedUserMessage {
  const skillParsed = parseLeadingSkillTag(content);
  const skillCmd = skillParsed?.cmd ?? null;
  let rest = (skillParsed ? skillParsed.body : content).trimStart();

  const sortedProjects = [...context.projects].sort(
    (a, b) => b.name.length - a.name.length
  );

  let mentions: ComposerMention[] = [];

  while (rest.length > 0) {
    let consumed = 0;
    let matched: ComposerMention | null = null;

    // 1. Explicit project token: 项目「...」 or Project "..."
    const explicitProject = rest.match(
      /^(?:项目「([^」]+)」|Project\s+"([^"]+)")(?=\s|$)/i
    );
    if (explicitProject) {
      const rawName = (explicitProject[1] ?? explicitProject[2] ?? "").trim();
      const found = findProjectByName(context.projects, rawName);
      matched = found
        ? projectToMention(found)
        : {
            kind: "project",
            id: `project:${rawName.toLowerCase()}`,
            label: rawName,
          };
      consumed = explicitProject[0].length;
    }

    // 2. Explicit team token: 小队「...」 or Team "..."
    if (!matched) {
      const explicitTeam = rest.match(
        /^(?:小队「([^」]+)」|Team\s+"([^"]+)")(?:\s*\(([^)]+)\))?(?=\s|$)/i
      );
      if (explicitTeam) {
        const rawTitle = (explicitTeam[1] ?? explicitTeam[2] ?? "").trim();
        const found = findTeamByTitle(context.teams, rawTitle);
        matched = found
          ? teamToMention(found)
          : {
              kind: "team",
              id: `team:${rawTitle.toLowerCase()}`,
              label: rawTitle,
            };
        consumed = explicitTeam[0].length;
      }
    }

    // 3. Explicit task token: 任务「...」(proj) or Task "..." (proj)
    if (!matched) {
      const explicitTask = rest.match(
        /^(?:任务「([^」]+)」|Task\s+"([^"]+)")(?:\s*\(([^)]+)\))?(?=\s|$)/i
      );
      if (explicitTask) {
        const rawTitle = (explicitTask[1] ?? explicitTask[2] ?? "").trim();
        const rawProj = explicitTask[3]?.trim() || undefined;
        const found = findTaskByTitle(context.tasks, rawTitle, rawProj);
        matched = found
          ? taskToMention(found)
          : {
              kind: "task",
              id: `task:${rawTitle.toLowerCase()}:${(rawProj ?? "").toLowerCase()}`,
              label: rawTitle,
              subtitle: rawProj,
            };
        consumed = explicitTask[0].length;
      }
    }

    // 4. Bare `@ProjectName` matching a known project (longest name first)
    if (!matched && rest.startsWith("@")) {
      const afterAt = rest.slice(1);
      const afterAtLower = afterAt.toLowerCase();
      for (const project of sortedProjects) {
        const pName = project.name.trim();
        if (!pName) continue;
        if (
          afterAtLower.startsWith(pName.toLowerCase()) &&
          isTokenBoundary(afterAt, pName.length)
        ) {
          matched = projectToMention(project);
          consumed = 1 + pName.length;
          break;
        }
      }
    }

    // 5. Legacy bare quoted mention: 「Title」(proj) / "Title" (proj) — only if matched against live entities
    if (!matched && (rest.startsWith("「") || rest.startsWith('"'))) {
      const legacyQuoted = rest.match(
        /^(?:「([^」]+)」|"([^"]+)")(?:\s*\(([^)]+)\))?(?=\s|$)/
      );
      if (legacyQuoted) {
        const rawTitle = (legacyQuoted[1] ?? legacyQuoted[2] ?? "").trim();
        const rawProj = legacyQuoted[3]?.trim() || undefined;
        const matchedTeam = findTeamByTitle(context.teams, rawTitle);
        if (matchedTeam) {
          matched = teamToMention(matchedTeam);
          consumed = legacyQuoted[0].length;
        } else {
          const matchedTask = findTaskByTitle(context.tasks, rawTitle, rawProj);
          if (matchedTask) {
            matched = taskToMention(matchedTask);
            consumed = legacyQuoted[0].length;
          } else if (rawProj && findProjectByName(context.projects, rawProj)) {
            matched = {
              kind: "task",
              id: `task:${rawTitle.toLowerCase()}:${rawProj.toLowerCase()}`,
              label: rawTitle,
              subtitle: rawProj,
            };
            consumed = legacyQuoted[0].length;
          }
        }
      }
    }

    if (!matched || consumed <= 0) break;

    mentions = addMentionUnique(mentions, matched);
    rest = rest.slice(consumed).trimStart();
  }

  return {
    skillCmd,
    mentions,
    body: rest,
  };
}

function isAtPrefixBoundary(text: string, atIndex: number): boolean {
  if (atIndex <= 0) return true;
  const prev = text[atIndex - 1];
  return !/[a-zA-Z0-9._-]/.test(prev);
}

function isInlineProjectBoundary(text: string, endIndex: number): boolean {
  if (endIndex >= text.length) return true;
  const ch = text[endIndex];
  return /[\s,，。！？；：、)）\]】}」》"']/.test(ch);
}

/**
 * Tokenizes user message body text into plain text spans and inline structured entity chips
 * so both historical messages (e.g. `联动 @projA 和 @projB`, `针对 demo 的任务「修复」`)
 * and natural-language new messages render interactive chips without breaking prose grammar.
 */
export function tokenizeUserMessageBody(
  body: string,
  context: MentionLookupContext
): UserBodySegment[] {
  if (!body) return [];

  const sortedProjects = [...context.projects]
    .filter((p) => p.name.trim().length > 0)
    .sort((a, b) => b.name.length - a.name.length);

  const segments: UserBodySegment[] = [];
  let textBuf = "";
  let i = 0;

  const flushText = () => {
    if (textBuf) {
      segments.push({ kind: "text", text: textBuf });
      textBuf = "";
    }
  };

  while (i < body.length) {
    const slice = body.slice(i);
    let matched: { mention: ComposerMention; len: number } | null = null;

    // 1. Explicit project token: 项目「...」 or Project "..."
    const explicitProject = slice.match(
      /^(?:项目「([^」]+)」|Project\s+"([^"]+)")/i
    );
    if (explicitProject) {
      const rawName = (explicitProject[1] ?? explicitProject[2] ?? "").trim();
      if (rawName) {
        const found = findProjectByName(context.projects, rawName);
        matched = {
          mention: found
            ? projectToMention(found)
            : {
                kind: "project",
                id: `project:${rawName.toLowerCase()}`,
                label: rawName,
              },
          len: explicitProject[0].length,
        };
      }
    }

    // 2. Explicit team token: 小队「...」 or Team "..."
    if (!matched) {
      const explicitTeam = slice.match(
        /^(?:小队「([^」]+)」|Team\s+"([^"]+)")/i
      );
      if (explicitTeam) {
        const rawTitle = (explicitTeam[1] ?? explicitTeam[2] ?? "").trim();
        if (rawTitle) {
          const found = findTeamByTitle(context.teams, rawTitle);
          matched = {
            mention: found
              ? teamToMention(found)
              : {
                  kind: "team",
                  id: `team:${rawTitle.toLowerCase()}`,
                  label: rawTitle,
                },
            len: explicitTeam[0].length,
          };
        }
      }
    }

    // 3. Explicit task token: 任务「...」(proj) or Task "..." (proj)
    if (!matched) {
      const explicitTask = slice.match(
        /^(?:任务「([^」]+)」|Task\s+"([^"]+)")(?:\s*\(([^)]+)\))?/i
      );
      if (explicitTask) {
        const rawTitle = (explicitTask[1] ?? explicitTask[2] ?? "").trim();
        const rawProj = explicitTask[3]?.trim() || undefined;
        if (rawTitle) {
          const found = findTaskByTitle(context.tasks, rawTitle, rawProj);
          matched = {
            mention: found
              ? taskToMention(found)
              : {
                  kind: "task",
                  id: `task:${rawTitle.toLowerCase()}:${(rawProj ?? "").toLowerCase()}`,
                  label: rawTitle,
                  subtitle: rawProj,
                },
            len: explicitTask[0].length,
          };
        }
      }
    }

    // 4. Inline `@KnownProject` (excluding email-like substrings)
    if (!matched && slice.startsWith("@") && isAtPrefixBoundary(body, i)) {
      const afterAt = slice.slice(1);
      const afterAtLower = afterAt.toLowerCase();
      for (const project of sortedProjects) {
        const pName = project.name.trim();
        if (
          afterAtLower.startsWith(pName.toLowerCase()) &&
          isInlineProjectBoundary(afterAt, pName.length)
        ) {
          matched = {
            mention: projectToMention(project),
            len: 1 + pName.length,
          };
          break;
        }
      }
    }

    // 5. Historical quoted title `《Title》` or `「Title」` matching a known live team or task
    if (!matched && (slice.startsWith("《") || slice.startsWith("「"))) {
      const quoted = slice.match(/^(?:《([^》]+)》|「([^」]+)」)/);
      if (quoted) {
        const rawTitle = (quoted[1] ?? quoted[2] ?? "").trim();
        if (rawTitle) {
          const matchedTeam = findTeamByTitle(context.teams, rawTitle);
          if (matchedTeam) {
            matched = {
              mention: teamToMention(matchedTeam),
              len: quoted[0].length,
            };
          } else {
            const matchedTask = findTaskByTitle(context.tasks, rawTitle);
            if (matchedTask) {
              matched = {
                mention: taskToMention(matchedTask),
                len: quoted[0].length,
              };
            }
          }
        }
      }
    }

    if (matched) {
      flushText();
      segments.push({
        kind: "mention",
        mention: matched.mention,
        raw: slice.slice(0, matched.len),
      });
      i += matched.len;
    } else {
      textBuf += body[i];
      i += 1;
    }
  }

  flushText();
  return segments;
}

/**
 * Re-binds a list of composer mentions against live domain entities by ID so
 * in-flight composer chips stay up-to-date when a task/team/project is renamed
 * in a side-by-side drawer.
 */
export function refreshMentionsFromEntities(
  mentions: ComposerMention[],
  context: MentionLookupContext
): ComposerMention[] {
  if (mentions.length === 0) return mentions;
  let changed = false;
  const next = mentions.map((m) => {
    if (m.kind === "task") {
      const live = context.tasks.find((t) => t.id === m.id);
      if (live) {
        const refreshed = taskToMention(live);
        if (refreshed.label !== m.label || refreshed.subtitle !== m.subtitle) {
          changed = true;
          return refreshed;
        }
      }
    } else if (m.kind === "team") {
      const live = context.teams.find((d) => d.team.id === m.id);
      if (live) {
        const refreshed = teamToMention(live);
        if (refreshed.label !== m.label || refreshed.subtitle !== m.subtitle) {
          changed = true;
          return refreshed;
        }
      }
    } else if (m.kind === "project") {
      const live = context.projects.find((p) => p.id === m.id);
      if (live) {
        const refreshed = projectToMention(live);
        if (refreshed.label !== m.label || refreshed.subtitle !== m.subtitle) {
          changed = true;
          return refreshed;
        }
      }
    }
    return m;
  });
  return changed ? next : mentions;
}

/**
 * Extracts authoritative live task/team entity IDs referenced by a user message
 * (both structured composer chips and inline tokens such as NextActionChip prompts)
 * for persistence in `master_messages.related_task_ids`.
 */
export function extractRelatedEntityIds(
  mentions: ComposerMention[],
  bodyText: string,
  context: MentionLookupContext
): string[] {
  const ids: string[] = [];
  const pushMention = (m: ComposerMention) => {
    if (m.kind === "task" && !m.id.startsWith("task:")) {
      if (!ids.includes(m.id)) ids.push(m.id);
    } else if (m.kind === "team" && !m.id.startsWith("team:")) {
      const key = `team:${m.id}`;
      if (!ids.includes(key)) ids.push(key);
    }
  };

  for (const m of mentions) {
    pushMention(m);
  }
  if (bodyText.trim()) {
    const parsed = parseUserMessageContent(bodyText, context);
    for (const m of parsed.mentions) {
      pushMention(m);
    }
    if (parsed.body) {
      for (const seg of tokenizeUserMessageBody(parsed.body, context)) {
        if (seg.kind === "mention") {
          pushMention(seg.mention);
        }
      }
    }
  }
  return ids;
}

/**
 * Re-binds parsed user-message mentions against persisted `relatedTaskIds` so
 * renamed tasks/teams still render their live updated title and remain clickable.
 */
export function reconcileMentionsWithRelatedIds(
  mentions: ComposerMention[],
  relatedTaskIds: ReadonlyArray<string>,
  context: MentionLookupContext
): ComposerMention[] {
  if (mentions.length === 0 || relatedTaskIds.length === 0) return mentions;

  const liveTasksById = new Map<string, Task>();
  for (const t of context.tasks) liveTasksById.set(t.id, t);
  const liveTeamsById = new Map<string, TeamDetail>();
  for (const d of context.teams) liveTeamsById.set(d.team.id, d);

  const usedTaskIds = new Set(
    mentions
      .filter((m) => m.kind === "task" && liveTasksById.has(m.id))
      .map((m) => m.id)
  );
  const usedTeamIds = new Set(
    mentions
      .filter((m) => m.kind === "team" && liveTeamsById.has(m.id))
      .map((m) => m.id)
  );

  const candidateTasks: Task[] = [];
  const candidateTeams: TeamDetail[] = [];
  for (const rawId of relatedTaskIds) {
    if (rawId.startsWith("team:")) {
      const tid = rawId.slice(5);
      const team = liveTeamsById.get(tid);
      if (team && !usedTeamIds.has(tid)) candidateTeams.push(team);
    } else {
      const task = liveTasksById.get(rawId);
      if (task && !usedTaskIds.has(rawId)) candidateTasks.push(task);
    }
  }

  let taskCursor = 0;
  let teamCursor = 0;
  let changed = false;

  const next = mentions.map((m) => {
    if (m.kind === "task" && !liveTasksById.has(m.id)) {
      const fallback = candidateTasks[taskCursor++];
      if (fallback) {
        changed = true;
        return taskToMention(fallback);
      }
    }
    if (m.kind === "team" && !liveTeamsById.has(m.id)) {
      const fallback = candidateTeams[teamCursor++];
      if (fallback) {
        changed = true;
        return teamToMention(fallback);
      }
    }
    return m;
  });

  return changed ? next : mentions;
}
