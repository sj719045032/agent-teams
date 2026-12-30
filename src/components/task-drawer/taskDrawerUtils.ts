import type { TaskEvent } from "../../types";

export type ArtifactTab = "summary" | "timeline" | "swarm" | "diff";

export type TaskDrawerScrollMode = "top" | "sticky-bottom" | "none";

/**
 * Resolves the scroll strategy for `TaskArtifactDrawer`'s active tab:
 * - `"summary"` (产出结论): always defaults to top (`scrollTop = 0`) and never auto-scrolls to bottom.
 * - `"timeline"` (执行轨迹): uses sticky auto-scroll to bottom (while running / until user scrolls up).
 * - `"diff"` / `"swarm"`: manage their own dedicated scroll containers.
 */
export function resolveTaskDrawerScrollMode(
  tab: ArtifactTab
): TaskDrawerScrollMode {
  if (tab === "summary") return "top";
  if (tab === "timeline") return "sticky-bottom";
  return "none";
}

export function shouldEnableTaskDrawerStickyAutoScroll(
  tab: ArtifactTab
): boolean {
  return resolveTaskDrawerScrollMode(tab) === "sticky-bottom";
}

export function resetScrollContainerToTop(
  el: Pick<HTMLElement, "scrollTop"> | null | undefined
): void {
  if (!el) return;
  el.scrollTop = 0;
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
