import type { TaskEvent } from "../../types";

export type ArtifactTab = "summary" | "timeline" | "swarm" | "diff";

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
