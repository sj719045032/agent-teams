import type { AppTranslateFn } from "../../i18n";
import type { MasterMessage } from "../../types";

/**
 * Pure post-compaction slicing, multi-signal context/latency evaluation, and
 * tooltip formatting helpers for Master Session Compaction UX.
 *
 * Kept framework-agnostic so `CompactSessionToolbarButton`,
 * `masterMessageTemplates`, and Vitest suites share one exact state machine
 * (see `AGENTS.md` §1.2, §1.6 & §1.8).
 */

/** Minimum active (uncompacted) messages required before enabling the toolbar Compact button. */
export const COMPACT_BUTTON_MIN_MESSAGES = 8;

/** Active uncompacted message count (~30 turns) that triggers a compaction recommendation. */
export const COMPACT_MESSAGE_COUNT_THRESHOLD = 60;

/**
 * Estimated visible context token budget (~24k CJK chars or ~64k Latin/code chars)
 * that triggers a compaction recommendation. Because the underlying CLI session also
 * retains hidden system state, playbooks, and MCP tool I/O, visible text reaching
 * 16k tokens already represents a heavy underlying context window.
 */
export const COMPACT_CONTEXT_TOKENS_THRESHOLD = 16_000;

/** Per-message structural framing overhead (role/metadata) in token estimation. */
export const COMPACT_TOKENS_PER_MESSAGE_OVERHEAD = 12;

/** Approximate vision token budget per attached image in active messages. */
export const COMPACT_TOKENS_PER_ATTACHMENT = 512;

/** Number of most recent completed user->assistant turns evaluated for latency. */
export const COMPACT_RECENT_LATENCY_WINDOW = 3;

/** Individual turn duration (ms) considered slow. */
export const COMPACT_SLOW_TURN_THRESHOLD_MS = 15_000;

/** Minimum slow turns within the recent window required to avoid single-outlier noise. */
export const COMPACT_SLOW_RECENT_MIN_SLOW_TURNS = 2;

/** Average duration (ms) across the recent window required to trigger slow-response hint. */
export const COMPACT_SLOW_AVG_THRESHOLD_MS = 20_000;

/** Upper bound for a plausible turn duration (10 min); gaps beyond this are treated as idle/restart outliers. */
export const COMPACT_MAX_PLAUSIBLE_TURN_DURATION_MS = 10 * 60 * 1000;

/** Prefix emitted on backend compaction divider `system_event` messages. */
export const COMPACTION_DIVIDER_PREFIX = "📦 ";

const CANCELLED_TURN_RE =
  /^(?:已手动取消本轮请求[。.]?|Cancelled this Master turn\.?)$/i;

export type CompactionReasonKind =
  | "message_count"
  | "context_size"
  | "slow_responses";

export interface CompactionEvaluation {
  /** Whether the toolbar Compact Session button should be enabled. */
  canCompact: boolean;
  /** Whether proactive compaction is recommended (activates amber highlight + badge). */
  recommended: boolean;
  /** Ordered triggered recommendation reasons (empty when `!recommended`). */
  reasons: CompactionReasonKind[];
  /** Active uncompacted messages since the latest compaction divider. */
  activeMessageCount: number;
  /** Total visible character count across active uncompacted messages. */
  estimatedChars: number;
  /** Heuristic CJK-aware token estimate across active uncompacted messages. */
  estimatedTokens: number;
  /** Recent completed user->assistant turn durations (ms), oldest to newest. */
  recentTurnDurationsMs: number[];
  /** Number of turns in `recentTurnDurationsMs` meeting `COMPACT_SLOW_TURN_THRESHOLD_MS`. */
  recentSlowTurnCount: number;
  /** Mean duration (ms) of `recentTurnDurationsMs`, or null if no completed turns exist. */
  recentAvgResponseMs: number | null;
}

type CompactionMessageSample = Pick<MasterMessage, "role" | "content"> & {
  createdAt?: number;
  attachments?: ReadonlyArray<unknown>;
};

function isCjkCodePoint(code: number): boolean {
  return (
    (code >= 0x3000 && code <= 0x303f) ||
    (code >= 0x3040 && code <= 0x30ff) ||
    (code >= 0x3400 && code <= 0x4dbf) ||
    (code >= 0x4e00 && code <= 0x9fff) ||
    (code >= 0xac00 && code <= 0xd7af) ||
    (code >= 0xff00 && code <= 0xffef)
  );
}

/**
 * Returns true if the message is a Master session compaction divider appended
 * by `compact_master_context`.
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
 * compaction divider so full chat history stays visible while the active
 * underlying CLI context metrics reset cleanly right after compaction.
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

/**
 * Whether the composer toolbar Compact Session button should be enabled.
 */
export function canCompactSession(activeMessageCount: number): boolean {
  return activeMessageCount >= COMPACT_BUTTON_MIN_MESSAGES;
}

/**
 * Fast zero-allocation CJK-aware heuristic token estimator:
 * - CJK code points: ~1.5 chars per token
 * - Latin / code / ASCII: ~4 chars per token
 */
export function estimateTextTokens(text: string): number {
  if (!text) return 0;
  let cjkCount = 0;
  for (let i = 0; i < text.length; i++) {
    if (isCjkCodePoint(text.charCodeAt(i))) {
      cjkCount++;
    }
  }
  const nonCjkCount = text.length - cjkCount;
  return Math.ceil(cjkCount / 1.5 + nonCjkCount / 4);
}

/**
 * Extracts plausible user->assistant turn durations (ms) from active messages.
 * Skips intermediate `system_event` reports, cancelled replies, orphaned user
 * messages, and implausible sleep/restart gaps.
 */
export function extractTurnDurationsMs(
  activeMessages: ReadonlyArray<CompactionMessageSample>
): number[] {
  const durations: number[] = [];
  let pendingUserCreatedAt: number | null = null;

  for (const msg of activeMessages) {
    if (msg.role === "user") {
      const ts = msg.createdAt;
      pendingUserCreatedAt =
        typeof ts === "number" && Number.isFinite(ts) && ts > 0 ? ts : null;
      continue;
    }
    if (msg.role !== "assistant") {
      continue;
    }
    const startTs = pendingUserCreatedAt;
    pendingUserCreatedAt = null;
    if (startTs === null) continue;
    if (CANCELLED_TURN_RE.test(msg.content.trim())) continue;

    const endTs = msg.createdAt;
    if (typeof endTs !== "number" || !Number.isFinite(endTs)) continue;
    const durationMs = endTs - startTs;
    if (
      durationMs > 0 &&
      durationMs <= COMPACT_MAX_PLAUSIBLE_TURN_DURATION_MS
    ) {
      durations.push(durationMs);
    }
  }

  return durations;
}

/**
 * Evaluates whether the current Master session should be recommended for
 * compaction using three complementary signals after the latest divider:
 * 1. Active message count (`>= COMPACT_MESSAGE_COUNT_THRESHOLD`)
 * 2. Estimated context size in tokens (`>= COMPACT_CONTEXT_TOKENS_THRESHOLD`)
 * 3. Sustained recent response latency (`>= 2` slow turns & mean `>= 20s` in last 3 turns)
 */
export function evaluateCompactionAdvisability(
  messages: ReadonlyArray<CompactionMessageSample>
): CompactionEvaluation {
  const activeMessages = sliceActiveUncompactedMessages(messages);
  const activeMessageCount = activeMessages.length;
  const canCompact = canCompactSession(activeMessageCount);

  let estimatedChars = 0;
  let estimatedTokens = 0;
  for (const msg of activeMessages) {
    const content = msg.content || "";
    estimatedChars += content.length;
    estimatedTokens +=
      COMPACT_TOKENS_PER_MESSAGE_OVERHEAD +
      estimateTextTokens(content) +
      (msg.attachments?.length ?? 0) * COMPACT_TOKENS_PER_ATTACHMENT;
  }

  const allDurations = extractTurnDurationsMs(activeMessages);
  const recentTurnDurationsMs = allDurations.slice(-COMPACT_RECENT_LATENCY_WINDOW);
  let recentSlowTurnCount = 0;
  let recentSumMs = 0;
  for (const d of recentTurnDurationsMs) {
    recentSumMs += d;
    if (d >= COMPACT_SLOW_TURN_THRESHOLD_MS) {
      recentSlowTurnCount++;
    }
  }
  const recentAvgResponseMs =
    recentTurnDurationsMs.length > 0
      ? Math.round(recentSumMs / recentTurnDurationsMs.length)
      : null;

  const reasons: CompactionReasonKind[] = [];
  if (canCompact) {
    if (activeMessageCount >= COMPACT_MESSAGE_COUNT_THRESHOLD) {
      reasons.push("message_count");
    }
    if (estimatedTokens >= COMPACT_CONTEXT_TOKENS_THRESHOLD) {
      reasons.push("context_size");
    }
    if (
      recentTurnDurationsMs.length >= COMPACT_RECENT_LATENCY_WINDOW &&
      recentSlowTurnCount >= COMPACT_SLOW_RECENT_MIN_SLOW_TURNS &&
      recentAvgResponseMs !== null &&
      recentAvgResponseMs >= COMPACT_SLOW_AVG_THRESHOLD_MS
    ) {
      reasons.push("slow_responses");
    }
  }

  return {
    canCompact,
    recommended: reasons.length > 0,
    reasons,
    activeMessageCount,
    estimatedChars,
    estimatedTokens,
    recentTurnDurationsMs,
    recentSlowTurnCount,
    recentAvgResponseMs,
  };
}

/**
 * Formats a count/token/char metric compactly for tooltips (e.g. `850`, `4.2k`, `16k`).
 */
export function formatCompactMetric(value: number): string {
  const safe = Math.max(0, Math.round(value));
  if (safe < 1000) return String(safe);
  const k = safe / 1000;
  const formatted = k >= 100 ? Math.round(k).toString() : k.toFixed(1).replace(/\.0$/, "");
  return `${formatted}k`;
}

/**
 * Formats a millisecond duration in seconds with up to 1 decimal place (e.g. `24`, `24.3`).
 */
export function formatDurationSeconds(ms: number): string {
  const sec = Math.max(0, ms) / 1000;
  return sec.toFixed(1).replace(/\.0$/, "");
}

export interface CompactionTooltipContent {
  /** Primary heading line in the hover tooltip. */
  headline: string;
  /** Specific triggered reason lines (non-empty when `evaluation.recommended`). */
  reasonLines: string[];
  /** Optional secondary guidance footer shown below reason bullets. */
  actionHint: string | null;
  /** Plain-text fallback string for native `title` and `aria-label`. */
  plainText: string;
}

/**
 * Builds localized tooltip content from a `CompactionEvaluation` snapshot so
 * the custom hover tooltip, native `title` fallback, and unit tests stay 100% aligned.
 */
export function buildCompactionTooltipContent(
  evaluation: CompactionEvaluation,
  t: AppTranslateFn
): CompactionTooltipContent {
  if (!evaluation.canCompact) {
    const headline = t("composer.compactSessionMinHint", {
      min: COMPACT_BUTTON_MIN_MESSAGES,
    });
    return {
      headline,
      reasonLines: [],
      actionHint: null,
      plainText: headline,
    };
  }

  if (!evaluation.recommended) {
    const headline = t("composer.compactSessionTitle");
    return {
      headline,
      reasonLines: [],
      actionHint: null,
      plainText: headline,
    };
  }

  const headline = t("composer.compactRecommendedTitle");
  const actionHint = t("composer.compactRecommendedAction");
  const reasonLines: string[] = [];

  for (const reason of evaluation.reasons) {
    if (reason === "message_count") {
      reasonLines.push(
        t("composer.compactReasonMessages", {
          count: evaluation.activeMessageCount,
        })
      );
    } else if (reason === "context_size") {
      reasonLines.push(
        t("composer.compactReasonContextSize", {
          tokens: formatCompactMetric(evaluation.estimatedTokens),
          chars: formatCompactMetric(evaluation.estimatedChars),
        })
      );
    } else if (
      reason === "slow_responses" &&
      evaluation.recentAvgResponseMs !== null
    ) {
      reasonLines.push(
        t("composer.compactReasonSlowResponses", {
          turns: evaluation.recentTurnDurationsMs.length,
          avgSec: formatDurationSeconds(evaluation.recentAvgResponseMs),
        })
      );
    }
  }

  const sep = t("composer.compactReasonSeparator");
  const plainText =
    reasonLines.length > 0
      ? `${headline} (${reasonLines.join(sep)})`
      : headline;

  return {
    headline,
    reasonLines,
    actionHint,
    plainText,
  };
}
