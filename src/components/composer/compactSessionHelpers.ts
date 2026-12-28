import type { MasterMessage } from "../../types";

/**
 * Pure compaction-divider helpers for Master chat message rendering.
 *
 * Compaction is fully automated in Rust (`master.rs` / `orchestrator.rs`) based on
 * real underlying CLI context occupancy ratio & absolute token cap (zero UI buttons
 * or latency heuristics).
 */

/** Prefix emitted on backend compaction divider `system_event` messages. */
export const COMPACTION_DIVIDER_PREFIX = "📦 ";

/**
 * Returns true if the message is a Master session compaction divider appended
 * by backend session compaction (automatic or manual).
 */
export function isCompactionDividerMessage(
  msg: Pick<MasterMessage, "role" | "content">
): boolean {
  return (
    msg.role === "system_event" &&
    msg.content.trimStart().startsWith(COMPACTION_DIVIDER_PREFIX)
  );
}

/**
 * Returns the slice of active messages accumulated strictly after the latest
 * compaction divider so full chat history stays visible while active context
 * counters reset cleanly right after compaction.
 */
export function sliceActiveUncompactedMessages<
  T extends Pick<MasterMessage, "role" | "content">,
>(messages: ReadonlyArray<T>): T[] {
  for (let i = messages.length - 1; i >= 0; i--) {
    if (isCompactionDividerMessage(messages[i])) {
      return messages.slice(i + 1);
    }
  }
  return messages.slice();
}

/**
 * Counts active messages accumulated since the latest compaction divider.
 */
export function countActiveUncompactedMessages(
  messages: ReadonlyArray<Pick<MasterMessage, "role" | "content">>
): number {
  for (let i = messages.length - 1; i >= 0; i--) {
    if (isCompactionDividerMessage(messages[i])) {
      return messages.length - 1 - i;
    }
  }
  return messages.length;
}
