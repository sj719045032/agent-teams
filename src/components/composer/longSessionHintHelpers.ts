/**
 * Pure threshold and dismissal state helpers for the Master long-session
 * speedup hint banner.
 *
 * Kept framework-agnostic so both `LongSessionHint` and Vitest suites share
 * one exact state machine (see `AGENTS.md` §1.2 & §1.8).
 */

/** Number of persisted Master messages (~30 turns) before suggesting a fresh session. */
export const LONG_SESSION_HINT_THRESHOLD = 60;

/**
 * After the user dismisses the hint, keep it hidden until the session either
 * resets below the threshold or grows by at least this many additional messages (~20 turns).
 */
export const LONG_SESSION_HINT_REMIND_DELTA = 40;

/**
 * Determines whether the long-session speedup hint should currently be visible.
 */
export function shouldShowLongSessionHint(
  messageCount: number,
  dismissedAtCount: number | null
): boolean {
  if (messageCount < LONG_SESSION_HINT_THRESHOLD) {
    return false;
  }
  if (dismissedAtCount === null) {
    return true;
  }
  if (messageCount < dismissedAtCount) {
    return true;
  }
  return messageCount >= dismissedAtCount + LONG_SESSION_HINT_REMIND_DELTA;
}

/**
 * Reconciles the stored dismissal watermark whenever `messageCount` changes.
 * Clears stale dismissal state when the Master session resets or shrinks.
 */
export function reconcileLongSessionDismiss(
  dismissedAtCount: number | null,
  messageCount: number
): number | null {
  if (dismissedAtCount === null) {
    return null;
  }
  if (
    messageCount < LONG_SESSION_HINT_THRESHOLD ||
    messageCount < dismissedAtCount
  ) {
    return null;
  }
  return dismissedAtCount;
}
