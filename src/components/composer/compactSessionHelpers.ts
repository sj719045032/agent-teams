import type { AppTranslateFn } from "../../i18n";
import type { MasterContextUsage, MasterMessage } from "../../types";

/**
 * Pure post-compaction slicing & formatting helpers for Master Session Compaction UX.
 *
 * All compaction trigger decisions live exclusively in Rust (`master.rs` —
 * real CLI context occupancy ratio & absolute token cap, zero latency heuristics).
 * This module only formats backend `MasterContextUsage` snapshots for the subtle
 * toolbar indicator and tooltip.
 */

/** Minimum active (uncompacted) messages required before enabling manual compaction. */
export const COMPACT_BUTTON_MIN_MESSAGES = 4;

/** Prefix emitted on backend compaction divider `system_event` messages. */
export const COMPACTION_DIVIDER_PREFIX = "📦 ";

/**
 * Returns true if the message is a Master session compaction divider appended
 * by `compact_master_context` (manual or automatic).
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

/**
 * Whether manual session compaction is available.
 */
export function canCompactSession(activeMessageCount: number): boolean {
  return activeMessageCount >= COMPACT_BUTTON_MIN_MESSAGES;
}

/**
 * Formats a token count compactly for UI pills & tooltips (e.g. `850`, `18K`, `1.0M`).
 */
export function formatCompactMetric(value: number): string {
  const safe = Math.max(0, Math.round(value));
  if (safe >= 1_000_000) {
    return `${(safe / 1_000_000).toFixed(1)}M`;
  }
  if (safe >= 1_000) {
    const k = safe / 1_000;
    const formatted =
      k >= 100 ? Math.round(k).toString() : k.toFixed(1).replace(/\.0$/, "");
    return `${formatted}K`;
  }
  return String(safe);
}

export interface ContextIndicatorTooltip {
  headline: string;
  policyLine: string;
  actionHint: string | null;
  plainText: string;
}

export interface ContextIndicatorView {
  canCompact: boolean;
  activeMessageCount: number;
  /** Compact ratio (`18%`) or token label (`24K`) when real CLI usage is known; otherwise `null`. */
  usageBadge: string | null;
  /** Progress ratio in `[0, 1]` for subtle visual gauge, or `null` when unavailable. */
  progressRatio: number | null;
  /** Quietly warms up when approaching automatic compaction threshold; never alarms. */
  isWarm: boolean;
  tooltip: ContextIndicatorTooltip;
}

/**
 * Builds the minimalist context-usage indicator & tooltip solely from the backend's
 * authoritative `MasterContextUsage` telemetry snapshot.
 */
export function buildContextIndicatorView(
  usage: MasterContextUsage,
  messages: ReadonlyArray<Pick<MasterMessage, "role" | "content">>,
  t: AppTranslateFn
): ContextIndicatorView {
  const activeMessageCount = countActiveUncompactedMessages(messages);
  const canCompact = canCompactSession(activeMessageCount);
  const ratioPct = Math.round((usage.autoCompactRatioThreshold || 0.65) * 100);
  const capLabel = formatCompactMetric(usage.autoCompactTokenCap || 110_000);

  let usageBadge: string | null = null;
  let progressRatio: number | null = null;
  let isWarm = false;
  let headline: string;
  let policyLine: string;

  if (usage.isExact && usage.usedTokens !== null && usage.usedTokens > 0) {
    const usedLabel = formatCompactMetric(usage.usedTokens);
    if (
      usage.contextWindow !== null &&
      usage.contextWindow > 0 &&
      usage.usageRatio !== null
    ) {
      const pct = Math.max(1, Math.min(999, Math.round(usage.usageRatio * 100)));
      usageBadge = `${pct}%`;
      // Normalize progress against the effective auto-compact ceiling (min of ratio*window and token cap)
      const effectiveCeiling = Math.min(
        usage.contextWindow * (usage.autoCompactRatioThreshold || 0.65),
        usage.autoCompactTokenCap || 110_000
      );
      progressRatio =
        effectiveCeiling > 0
          ? Math.min(1, Math.max(0, usage.usedTokens / effectiveCeiling))
          : Math.min(1, Math.max(0, usage.usageRatio));
      isWarm = usage.shouldAutoCompact || progressRatio >= 0.75;
      headline = t("composer.compactUsageHeadline", {
        used: usedLabel,
        window: formatCompactMetric(usage.contextWindow),
        percent: pct,
      });
    } else {
      usageBadge = usedLabel;
      const cap = usage.autoCompactTokenCap || 110_000;
      progressRatio = Math.min(1, Math.max(0, usage.usedTokens / cap));
      isWarm = usage.shouldAutoCompact || progressRatio >= 0.75;
      headline = t("composer.compactUsageHeadlineNoWindow", {
        used: usedLabel,
      });
    }
    policyLine = t("composer.compactUsageAutoPolicy", {
      ratio: ratioPct,
      cap: capLabel,
    });
  } else {
    headline = canCompact
      ? t("composer.compactSessionTitle")
      : t("composer.compactSessionMinHint", {
          min: COMPACT_BUTTON_MIN_MESSAGES,
        });
    policyLine = t("composer.compactAutoEnabledHint", {
      ratio: ratioPct,
      cap: capLabel,
    });
  }

  const actionHint = canCompact ? t("composer.compactUsageClickHint") : null;
  const plainText = actionHint
    ? `${headline} · ${policyLine}`
    : `${headline} · ${policyLine}`;

  return {
    canCompact,
    activeMessageCount,
    usageBadge,
    progressRatio,
    isWarm,
    tooltip: {
      headline,
      policyLine,
      actionHint,
      plainText,
    },
  };
}
