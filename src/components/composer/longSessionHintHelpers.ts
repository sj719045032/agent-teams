import type { MasterMessage } from "../../types";

/**
 * Pure threshold, post-compaction counting, and dismissal state helpers for
 * Master Session Compaction UX.
 *
 * Kept framework-agnostic so `LongSessionHint`, `CompactSessionToolbarButton`,
 * and Vitest suites share one exact state machine (see `AGENTS.md` §1.2 & §1.8).
 */

/** Number of active (uncompacted) Master messages (~30 turns) before suggesting compaction. */
export const LONG_SESSION_HINT_THRESHOLD = 60;

/**
 * After the user dismisses the hint, keep it hidden until the session either
 * compacts/resets below the threshold or grows by at least this many additional messages (~20 turns).
 */
export const LONG_SESSION_HINT_REMIND_DELTA = 40;

/** Minimum active (uncompacted) messages required before enabling the toolbar Compact button. */
export const COMPACT_BUTTON_MIN_MESSAGES = 8;

/** Prefix emitted on backend compaction divider `system_event` messages. */
export const COMPACTION_DIVIDER_PREFIX = "📦 ";

type MessageCountSample = Pick<MasterMessage, "role" | "content">;

/**
 * Returns true if the message is a Master session compaction divider appended
 * by `compact_master_context`.
 */
export function isCompactionDividerMessage(msg: MessageCountSample): boolean {
  return (
    msg.role === "system_event" &&
    msg.content.trimStart().startsWith(COMPACTION_DIVIDER_PREFIX)
  );
}

/**
 * Counts active messages accumulated since the latest compaction divider.
 * Scans backwards from the tail so full chat history stays visible while the
 * active underlying CLI context counter resets to 0 right after compaction.
 */
export function countActiveUncompactedMessages(
  messages: ReadonlyArray<MessageCountSample>
): number {
  for (let i = messages.length - 1; i >= 0; i--) {
    if (isCompactionDividerMessage(messages[i])) {
      return messages.length - 1 - i;
    }
  }
  return messages.length;
}

/**
 * Whether the composer toolbar Compact Session button should be enabled.
 */
export function canCompactSession(activeMessageCount: number): boolean {
  return activeMessageCount >= COMPACT_BUTTON_MIN_MESSAGES;
}

/**
 * Determines whether the long-session speedup hint should currently be visible
 * based on active (post-compaction) message count and any dismissal watermark.
 */
export function shouldShowLongSessionHint(
  activeMessageCount: number,
  dismissedAtCount: number | null
): boolean {
  if (activeMessageCount < LONG_SESSION_HINT_THRESHOLD) {
    return false;
  }
  if (dismissedAtCount === null) {
    return true;
  }
  if (activeMessageCount < dismissedAtCount) {
    return true;
  }
  return activeMessageCount >= dismissedAtCount + LONG_SESSION_HINT_REMIND_DELTA;
}

/**
 * Reconciles the stored dismissal watermark whenever `activeMessageCount` changes.
 * Clears stale dismissal state when the Master session compacts, resets, or shrinks.
 */
export function reconcileLongSessionDismiss(
  dismissedAtCount: number | null,
  activeMessageCount: number
): number | null {
  if (dismissedAtCount === null) {
    return null;
  }
  if (
    activeMessageCount < LONG_SESSION_HINT_THRESHOLD ||
    activeMessageCount < dismissedAtCount
  ) {
    return null;
  }
  return dismissedAtCount;
}
