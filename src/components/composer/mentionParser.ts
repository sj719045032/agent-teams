import type { Locale } from "../../i18n";
import type { Project, Task, TeamDetail } from "../../types";
import { parseLeadingSkillTag } from "./skillHelpers";
import {
  addMentionUnique,
  projectToMention,
  taskToMention,
  teamToMention,
  type ComposerMention,
  type ComposerPrefill,
  type MentionLookupContext,
  type ParsedUserMessage,
  type ResolvedComposerPrefill,
  type UserBodySegment,
} from "./mentionTypes";

function sanitizeBracketText(raw: string): string {
  return raw.replace(/[「」]/g, (ch) => (ch === "「" ? "『" : "』")).trim();
}

function sanitizeQuoteText(raw: string): string {
  return raw.replace(/"/g, "'").trim();
}

export function formatSingleMention(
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
    const baseMentions = prefill.replaceProjectMentions
      ? currentMentions.filter((m) => m.kind !== "project")
      : currentMentions;
    const nextMentions = incomingMentions.reduce(
      (acc, item) => addMentionUnique(acc, item),
      baseMentions
    );
    const trimmedText = prefill.text?.trim() ?? "";
    const matchedSkill = prefill.skillId
      ? skills.find(
          (s) => s.id.toLowerCase() === prefill.skillId!.toLowerCase()
        ) ?? null
      : null;
    return {
      mentions: nextMentions,
      nextInput: prefill.replaceInput
        ? prefill.text ?? ""
        : trimmedText
        ? trimmedText
        : null,
      matchedSkillId: matchedSkill?.id ?? null,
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
 * so both historical messages and natural-language new messages render interactive chips
 * without breaking prose grammar.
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
