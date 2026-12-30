import type { NextActionChip, Task, TeamDetail, UiCardSpec } from "../../types";

export type { NextActionChip, UiCardSpec };

export const REGISTERED_WIDGET_TYPES = new Set([
  "tasks",
  "projects",
  "repos",
  "sessions",
  "workflows",
  "workflow",
  "backlog",
]);

export function canonicalWidgetType(type: string): string {
  const normalized = type.trim().toLowerCase();
  return normalized === "workflow" ? "workflows" : normalized;
}

export function isRegisteredWidgetType(type: string): boolean {
  return REGISTERED_WIDGET_TYPES.has(canonicalWidgetType(type));
}

function parseScopedIdList(raw: unknown): string[] {
  if (Array.isArray(raw)) {
    return Array.from(
      new Set(
        raw
          .filter((x): x is string => typeof x === "string")
          .map((s) => s.trim())
          .filter(Boolean)
      )
    );
  }
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (!trimmed) return [];
    if (trimmed.startsWith("[")) {
      try {
        const parsed: unknown = JSON.parse(trimmed);
        if (Array.isArray(parsed)) {
          return parseScopedIdList(parsed);
        }
      } catch {
        // Fall through to delimiter split
      }
    }
    return Array.from(
      new Set(
        trimmed
          .split(/[,\s]+/)
          .map((s) => s.trim())
          .filter(Boolean)
      )
    );
  }
  return [];
}

/**
 * Extracts explicit entity IDs from a scoped `tasks` card (`taskIds`, `ids`, `task_ids`, etc.).
 * Returns an empty array for non-`tasks` cards or unscoped global `tasks` board cards.
 */
export function getScopedTasksCardIds(card: UiCardSpec): string[] {
  if (!card || typeof card.type !== "string") return [];
  if (canonicalWidgetType(card.type) !== "tasks") return [];
  const merged = [
    ...parseScopedIdList(card.taskIds),
    ...parseScopedIdList(card.ids),
    ...parseScopedIdList(card.task_ids),
    ...parseScopedIdList(card.taskId),
    ...parseScopedIdList(card.task_id),
    ...parseScopedIdList(card.id),
  ];
  return Array.from(new Set(merged));
}

export function isScopedTasksCard(card: UiCardSpec): boolean {
  return getScopedTasksCardIds(card).length > 0;
}

/**
 * Declarative lifecycle policy per widget type:
 * - `"live-singleton"`: global live state view (`tasks`, `projects`, `workflows`, `backlog`).
 *   Only the most recent occurrence in the conversation mounts the live interactive
 *   widget; older occurrences collapse into a zero-subscription static stub so
 *   high-frequency task updates never cause O(N) duplicate re-renders.
 * - `"snapshot"`: point-in-time or entity-scoped payload (`repos`, `sessions`, scoped `tasks`).
 */
export type WidgetLifecycle = "live-singleton" | "snapshot";

export const WIDGET_LIFECYCLE_BY_TYPE: Record<string, WidgetLifecycle> = {
  tasks: "live-singleton",
  projects: "live-singleton",
  repos: "snapshot",
  sessions: "snapshot",
  workflows: "live-singleton",
  workflow: "live-singleton",
  backlog: "live-singleton",
};

export function getWidgetLifecycle(type: string): WidgetLifecycle {
  return WIDGET_LIFECYCLE_BY_TYPE[canonicalWidgetType(type)] ?? "snapshot";
}

/**
 * Resolves lifecycle for a concrete card instance.
 * Explicitly scoped `tasks` cards (with `taskIds` / `ids`) target specific entities rather
 * than the global task board, so they do not compete with or collapse global `"tasks"` singletons.
 */
export function getWidgetCardLifecycle(card: UiCardSpec): WidgetLifecycle {
  if (isScopedTasksCard(card)) return "snapshot";
  return getWidgetLifecycle(card.type);
}

/**
 * Single source of truth deciding whether a structured UI card should be suppressed
 * on a message. Unscoped global `tasks` board cards are suppressed on `system_event`
 * or when the message already renders specific related entities; explicitly scoped
 * `tasks` cards (`taskIds` / `ids`) and all other widget types are always preserved.
 */
export function shouldSuppressUiCard(
  card: UiCardSpec,
  context: { role: string; hasRelatedEntities: boolean }
): boolean {
  if (!card || typeof card.type !== "string") return true;
  const canonical = canonicalWidgetType(card.type);
  if (!REGISTERED_WIDGET_TYPES.has(canonical)) return true;
  if (canonical === "tasks" && !isScopedTasksCard(card)) {
    return context.role === "system_event" || context.hasRelatedEntities;
  }
  return false;
}

function hasResolvedRelatedEntity(
  relatedTaskIds: ReadonlyArray<string> | undefined,
  taskMap?: ReadonlyMap<string, Pick<Task, "id" | "teamId">>,
  teamMap?: ReadonlyMap<string, Pick<TeamDetail, "team">>
): boolean {
  if (!relatedTaskIds || relatedTaskIds.length === 0) return false;
  if (!taskMap || !teamMap) return true;
  for (const rawId of relatedTaskIds) {
    if (!rawId) continue;
    if (rawId.startsWith("team:")) {
      if (teamMap.has(rawId.slice(5))) return true;
      continue;
    }
    const task = taskMap.get(rawId);
    if (!task) continue;
    if (task.teamId && teamMap.has(task.teamId)) return true;
    return true;
  }
  return false;
}

/**
 * Computes, for every `"live-singleton"` widget type present in `messages`,
 * the ID of the latest message that actually renders the live mounted view.
 *
 * Reads first-class structured `m.uiCards` directly (parsed once in Rust at the
 * persistence boundary; zero frontend string/XML parsing).
 */
export function computeLatestSingletonOwners(
  messages: ReadonlyArray<{
    id: string;
    role: string;
    uiCards?: ReadonlyArray<UiCardSpec>;
    relatedTaskIds?: ReadonlyArray<string>;
  }>,
  taskMap?: ReadonlyMap<string, Pick<Task, "id" | "teamId">>,
  teamMap?: ReadonlyMap<string, Pick<TeamDetail, "team">>
): Record<string, string> {
  const owners: Record<string, string> = {};
  for (let i = messages.length - 1; i >= 0; i--) {
    const m = messages[i];
    if (m.role === "user") continue;
    const cards = m.uiCards;
    if (!cards || cards.length === 0) continue;
    const hasRelatedEntities = hasResolvedRelatedEntity(
      m.relatedTaskIds,
      taskMap,
      teamMap
    );
    for (const card of cards) {
      if (
        shouldSuppressUiCard(card, {
          role: m.role,
          hasRelatedEntities,
        })
      ) {
        continue;
      }
      const canonicalType = canonicalWidgetType(card.type);
      if (
        getWidgetCardLifecycle(card) === "live-singleton" &&
        !(canonicalType in owners)
      ) {
        owners[canonicalType] = m.id;
      }
    }
  }
  return owners;
}

/**
 * Computes, for every task (`task:<id>`) and team (`team:<id>`) referenced in
 * `messages[*].relatedTaskIds`, the ID of the newest message that should mount
 * the live interactive `InlineTaskCard` / `TeamSummaryRow`.
 *
 * Older messages referencing the same entity downgrade to a zero-churn 1-line
 * static reference chip, eliminating duplicate pulsing cards across multi-turn
 * discussions around the same task or team.
 */
export function computeLatestEntityOwners(
  messages: ReadonlyArray<{
    id: string;
    role: string;
    relatedTaskIds?: ReadonlyArray<string>;
  }>,
  taskMap: ReadonlyMap<string, Pick<Task, "id" | "teamId">>,
  teamMap: ReadonlyMap<string, Pick<TeamDetail, "team">>
): Record<string, string> {
  const owners: Record<string, string> = {};
  for (let i = messages.length - 1; i >= 0; i--) {
    const m = messages[i];
    if (m.role === "user") continue;
    const ids = m.relatedTaskIds;
    if (!ids || ids.length === 0) continue;
    for (const rawId of ids) {
      if (!rawId) continue;
      if (rawId.startsWith("team:")) {
        const teamId = rawId.slice(5);
        if (teamMap.has(teamId)) {
          const key = `team:${teamId}`;
          if (!(key in owners)) owners[key] = m.id;
        }
        continue;
      }
      const task = taskMap.get(rawId);
      if (!task) continue;
      if (task.teamId && teamMap.has(task.teamId)) {
        const key = `team:${task.teamId}`;
        if (!(key in owners)) owners[key] = m.id;
      } else {
        const key = `task:${task.id}`;
        if (!(key in owners)) owners[key] = m.id;
      }
    }
  }
  return owners;
}
