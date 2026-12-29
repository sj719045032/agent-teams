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

export function isRegisteredWidgetType(type: string): boolean {
  return REGISTERED_WIDGET_TYPES.has(type.trim());
}

/**
 * Declarative lifecycle policy per widget type:
 * - `"live-singleton"`: global live state view (`tasks`, `projects`).
 *   Only the most recent occurrence in the conversation mounts the live interactive
 *   widget; older occurrences collapse into a zero-subscription static stub so
 *   high-frequency task updates never cause O(N) duplicate re-renders.
 * - `"snapshot"`: point-in-time immutable payload (`repos`).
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
  return WIDGET_LIFECYCLE_BY_TYPE[type] ?? "snapshot";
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
  }>
): Record<string, string> {
  const owners: Record<string, string> = {};
  for (let i = messages.length - 1; i >= 0; i--) {
    const m = messages[i];
    if (m.role === "user") continue;
    const cards = m.uiCards;
    if (!cards || cards.length === 0) continue;
    const suppressesTasksCard =
      m.role === "system_event" || (m.relatedTaskIds?.length ?? 0) > 0;
    for (const card of cards) {
      if (!card || typeof card.type !== "string") continue;
      if (!isRegisteredWidgetType(card.type)) continue;
      if (card.type === "tasks" && suppressesTasksCard) continue;
      if (
        getWidgetLifecycle(card.type) === "live-singleton" &&
        !(card.type in owners)
      ) {
        owners[card.type] = m.id;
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
