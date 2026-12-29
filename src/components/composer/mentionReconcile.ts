import type { Task, TeamDetail } from "../../types";
import {
  projectToMention,
  taskToMention,
  teamToMention,
  type ComposerMention,
  type MentionLookupContext,
} from "./mentionTypes";
import {
  parseUserMessageContent,
  tokenizeUserMessageBody,
} from "./mentionParser";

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
