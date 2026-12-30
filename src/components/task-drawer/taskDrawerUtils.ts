import type { TaskEvent } from "../../types";

export type ArtifactTab = "timeline" | "swarm" | "diff";

export type TaskDrawerScrollMode = "sticky-bottom" | "none";

export function normalizeArtifactTab(raw: unknown): ArtifactTab | undefined {
  if (raw === "timeline" || raw === "swarm" || raw === "diff") {
    return raw;
  }
  return undefined;
}

/**
 * Resolves the scroll strategy for `TaskArtifactDrawer`'s active tab:
 * - `"timeline"` (执行轨迹): uses sticky auto-scroll to bottom (while running / until user scrolls up).
 * - `"diff"` / `"swarm"`: manage their own dedicated scroll containers.
 */
export function resolveTaskDrawerScrollMode(
  tab: ArtifactTab
): TaskDrawerScrollMode {
  if (tab === "timeline") return "sticky-bottom";
  return "none";
}

export function shouldEnableTaskDrawerStickyAutoScroll(
  tab: ArtifactTab
): boolean {
  return resolveTaskDrawerScrollMode(tab) === "sticky-bottom";
}

export function resolveLatestTaskOutput(
  liveStreamText: string,
  finalSummary: string | null | undefined,
  events: TaskEvent[]
): string {
  if (liveStreamText.trim()) return liveStreamText;
  for (let i = events.length - 1; i >= 0; i--) {
    const ev = events[i];
    if (
      (ev.eventType === "done" || ev.stepType === "agent_response") &&
      ev.content.trim()
    ) {
      return ev.content;
    }
  }
  return finalSummary?.trim() ? finalSummary : "";
}
