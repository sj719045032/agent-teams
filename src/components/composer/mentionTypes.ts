import type { Project, Task, TeamDetail } from "../../types";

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

/** Structured prefill payload passed from UI triggers (e.g. "Quote task/project to Master", prompt templates) without string round-tripping. */
export interface ComposerPrefill {
  text?: string;
  mentions?: ComposerMention[];
  /** Optional structured skill ID (e.g. `"team"`, `"audit"`) matched against loaded skills. */
  skillId?: string | null;
  /** When true, explicitly clears or replaces existing textarea input even if `text` is empty. */
  replaceInput?: boolean;
  /** When true, replaces any existing `kind === "project"` mentions instead of appending to them. */
  replaceProjectMentions?: boolean;
}

export interface ResolvedComposerPrefill {
  mentions: ComposerMention[];
  nextInput: string | null;
  matchedSkillId: string | null;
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
