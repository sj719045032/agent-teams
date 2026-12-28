import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  COMPACT_BUTTON_MIN_MESSAGES,
  COMPACT_CONTEXT_TOKENS_THRESHOLD,
  COMPACT_MAX_PLAUSIBLE_TURN_DURATION_MS,
  COMPACT_MESSAGE_COUNT_THRESHOLD,
  COMPACT_RECENT_LATENCY_WINDOW,
  buildCompactionTooltipContent,
  canCompactSession,
  countActiveUncompactedMessages,
  estimateTextTokens,
  evaluateCompactionAdvisability,
  extractTurnDurationsMs,
  formatCompactMetric,
  formatDurationSeconds,
  isCompactionDividerMessage,
  sliceActiveUncompactedMessages,
} from "../components/composer/compactSessionHelpers";
import { CompactSessionToolbarButton } from "../components/composer/CompactSessionButton";
import { EngineModelPairSection } from "../components/settings/EngineModelPairSection";
import { createTranslator, I18nProvider, type Locale } from "../i18n";
import { appStore } from "../store/appStore";
import type { MasterMessage } from "../types";

function renderWithLocale(locale: Locale, element: React.ReactNode): string {
  return renderToStaticMarkup(
    React.createElement(I18nProvider, { locale, children: element })
  );
}

function makeMessages(
  count: number,
  options?: {
    startIdx?: number;
    content?: string;
    stepMs?: number;
    baseTime?: number;
  }
): MasterMessage[] {
  const startIdx = options?.startIdx ?? 0;
  const stepMs = options?.stepMs ?? 1000;
  const baseTime = options?.baseTime ?? 1_700_000_000_000;
  return Array.from({ length: count }, (_, idx) => {
    const n = startIdx + idx;
    return {
      id: `msg-${n}`,
      role: n % 2 === 0 ? "user" : "assistant",
      content: options?.content ?? `Message ${n}`,
      relatedTaskIds: [],
      createdAt: baseTime + idx * stepMs,
    };
  });
}

function makeTimedTurns(
  durationsMs: number[],
  options?: { startIdx?: number; baseTime?: number; content?: string }
): MasterMessage[] {
  const startIdx = options?.startIdx ?? 0;
  let cursor = options?.baseTime ?? 1_700_000_000_000;
  const out: MasterMessage[] = [];
  durationsMs.forEach((duration, i) => {
    const idx = startIdx + i * 2;
    const userTs = cursor;
    const assistantTs = userTs + duration;
    out.push({
      id: `turn-u-${idx}`,
      role: "user",
      content: options?.content ?? `User prompt ${idx}`,
      relatedTaskIds: [],
      createdAt: userTs,
    });
    out.push({
      id: `turn-a-${idx + 1}`,
      role: "assistant",
      content: options?.content ?? `Assistant reply ${idx + 1}`,
      relatedTaskIds: [],
      createdAt: assistantTs,
    });
    cursor = assistantTs + 2_000;
  });
  return out;
}

function makeCompactionDivider(
  id: string,
  content = "📦 已压缩会话上下文（底层会话已重建，后续对话更轻快）\n- 保留了关键结论"
): MasterMessage {
  return {
    id,
    role: "system_event",
    content,
    relatedTaskIds: [],
    createdAt: 1_700_000_500_000,
  };
}

describe("Master session compaction multi-signal evaluation & toolbar button", () => {
  beforeEach(() => {
    appStore.resetStore();
  });

  it("counts and slices active uncompacted messages after the latest 📦 compaction divider", () => {
    expect(countActiveUncompactedMessages([])).toBe(0);
    expect(sliceActiveUncompactedMessages([])).toEqual([]);
    expect(countActiveUncompactedMessages(makeMessages(12))).toBe(12);

    // Non-divider system_event or user message with 📦 must NOT reset count
    const nonDivider: MasterMessage[] = [
      ...makeMessages(10),
      {
        id: "sys-report",
        role: "system_event",
        content: "后台任务已完成",
        relatedTaskIds: [],
        createdAt: 1_700_000_100_000,
      },
      {
        id: "user-box",
        role: "user",
        content: "📦 请帮我打包",
        relatedTaskIds: [],
        createdAt: 1_700_000_101_000,
      },
    ];
    expect(isCompactionDividerMessage(nonDivider[10])).toBe(false);
    expect(isCompactionDividerMessage(nonDivider[11])).toBe(false);
    expect(countActiveUncompactedMessages(nonDivider)).toBe(12);

    // Right after compaction divider, active count drops to 0 while full history stays intact
    const compactedZh = [
      ...makeMessages(65),
      makeCompactionDivider("compact-1"),
    ];
    expect(isCompactionDividerMessage(compactedZh[65])).toBe(true);
    expect(countActiveUncompactedMessages(compactedZh)).toBe(0);
    expect(sliceActiveUncompactedMessages(compactedZh)).toEqual([]);

    // New messages after the latest divider are counted cleanly (works for English divider too)
    const compactedEn = [
      ...compactedZh,
      ...makeMessages(14, { startIdx: 100 }),
      makeCompactionDivider(
        "compact-2",
        "📦 Session context compacted (fresh lightweight session started)\n- Key decisions preserved"
      ),
      ...makeMessages(5, { startIdx: 200 }),
    ];
    expect(countActiveUncompactedMessages(compactedEn)).toBe(5);
    expect(sliceActiveUncompactedMessages(compactedEn)).toHaveLength(5);
  });

  it("estimates tokens accurately across CJK, Latin/code, and mixed text", () => {
    expect(estimateTextTokens("")).toBe(0);
    // 400 ASCII chars -> ~100 tokens
    expect(estimateTextTokens("a".repeat(400))).toBe(100);
    // 300 CJK chars -> ~200 tokens
    expect(estimateTextTokens("中".repeat(300))).toBe(200);
    // Mixed: 150 CJK (100) + 400 ASCII (100) = 200 tokens
    expect(estimateTextTokens("中".repeat(150) + "x".repeat(400))).toBe(200);

    expect(formatCompactMetric(850)).toBe("850");
    expect(formatCompactMetric(4_000)).toBe("4k");
    expect(formatCompactMetric(18_460)).toBe("18.5k");
    expect(formatDurationSeconds(24_000)).toBe("24");
    expect(formatDurationSeconds(24_340)).toBe("24.3");
  });

  it("triggers message_count recommendation at >= 60 active messages and resets after compaction", () => {
    expect(COMPACT_MESSAGE_COUNT_THRESHOLD).toBe(60);

    const underThreshold = evaluateCompactionAdvisability(makeMessages(59));
    expect(underThreshold.canCompact).toBe(true);
    expect(underThreshold.recommended).toBe(false);
    expect(underThreshold.reasons).toEqual([]);

    const atThreshold = evaluateCompactionAdvisability(makeMessages(60));
    expect(atThreshold.canCompact).toBe(true);
    expect(atThreshold.recommended).toBe(true);
    expect(atThreshold.reasons).toEqual(["message_count"]);

    // After compaction divider + 10 short messages, recommendation resets
    const postCompact = evaluateCompactionAdvisability([
      ...makeMessages(60),
      makeCompactionDivider("compact-1"),
      ...makeMessages(10, { startIdx: 100 }),
    ]);
    expect(postCompact.activeMessageCount).toBe(10);
    expect(postCompact.canCompact).toBe(true);
    expect(postCompact.recommended).toBe(false);
    expect(postCompact.reasons).toEqual([]);
  });

  it("triggers context_size recommendation for long/heavy context even with fewer than 60 messages", () => {
    // 10 active messages with 3,000 CJK chars each -> 30,000 chars (~20k tokens >= 16k threshold)
    const heavyMsgs = makeMessages(10, { content: "测".repeat(3_000) });
    const evalHeavy = evaluateCompactionAdvisability(heavyMsgs);
    expect(evalHeavy.activeMessageCount).toBe(10);
    expect(evalHeavy.estimatedChars).toBe(30_000);
    expect(evalHeavy.estimatedTokens).toBeGreaterThanOrEqual(
      COMPACT_CONTEXT_TOKENS_THRESHOLD
    );
    expect(evalHeavy.canCompact).toBe(true);
    expect(evalHeavy.recommended).toBe(true);
    expect(evalHeavy.reasons).toEqual(["context_size"]);

    // Below minimum message count (< 8), button stays disabled and does not recommend prematurely
    const tooFewHeavy = makeMessages(4, { content: "测".repeat(8_000) });
    const evalTooFew = evaluateCompactionAdvisability(tooFewHeavy);
    expect(evalTooFew.canCompact).toBe(false);
    expect(evalTooFew.recommended).toBe(false);
    expect(evalTooFew.reasons).toEqual([]);
  });

  it("extracts plausible turn durations and triggers slow_responses on sustained latency without single-outlier noise", () => {
    expect(COMPACT_RECENT_LATENCY_WINDOW).toBe(3);

    // 4 turns: only 1 slow outlier (45s) + 3 fast turns -> should NOT trigger
    const singleOutlier = makeTimedTurns([3_000, 45_000, 4_000, 5_000]);
    const evalOutlier = evaluateCompactionAdvisability(singleOutlier);
    expect(evalOutlier.canCompact).toBe(true);
    expect(evalOutlier.recommended).toBe(false);
    expect(evalOutlier.reasons).toEqual([]);

    // 4 turns: first fast, recent 3 sustained slow (22s, 25s, 28s -> avg 25s) -> triggers slow_responses
    const slowSession = makeTimedTurns([4_000, 22_000, 25_000, 28_000]);
    const evalSlow = evaluateCompactionAdvisability(slowSession);
    expect(evalSlow.canCompact).toBe(true);
    expect(evalSlow.recommended).toBe(true);
    expect(evalSlow.reasons).toEqual(["slow_responses"]);
    expect(evalSlow.recentTurnDurationsMs).toEqual([22_000, 25_000, 28_000]);
    expect(evalSlow.recentSlowTurnCount).toBe(3);
    expect(evalSlow.recentAvgResponseMs).toBe(25_000);

    // 4 turns: 2 slow + 1 moderate (12s, 24s, 28s -> avg 21.3s, 2 slow turns) -> triggers slow_responses
    const degradingSession = makeTimedTurns([5_000, 12_000, 24_000, 28_000]);
    const evalDegrading = evaluateCompactionAdvisability(degradingSession);
    expect(evalDegrading.recommended).toBe(true);
    expect(evalDegrading.reasons).toEqual(["slow_responses"]);

    // Early slow turns followed by 3 fast recent turns -> does NOT trigger
    const recoveredSession = makeTimedTurns([26_000, 28_000, 3_000, 4_000, 5_000]);
    const evalRecovered = evaluateCompactionAdvisability(recoveredSession);
    expect(evalRecovered.recommended).toBe(false);
    expect(evalRecovered.reasons).toEqual([]);

    // Skips intermediate system_event, cancelled replies, orphaned user messages, and >10min gaps
    const base = 1_700_000_000_000;
    const trickyMessages: MasterMessage[] = [
      // Orphaned user message (never answered)
      { id: "u0", role: "user", content: "orphan", relatedTaskIds: [], createdAt: base },
      // Valid turn with intermediate system_event (24s)
      { id: "u1", role: "user", content: "q1", relatedTaskIds: [], createdAt: base + 10_000 },
      { id: "s1", role: "system_event", content: "后台任务已完成", relatedTaskIds: [], createdAt: base + 15_000 },
      { id: "a1", role: "assistant", content: "ans1", relatedTaskIds: [], createdAt: base + 34_000 },
      // Cancelled turn (should be skipped)
      { id: "u2", role: "user", content: "q2", relatedTaskIds: [], createdAt: base + 40_000 },
      { id: "a2", role: "assistant", content: "已手动取消本轮请求。", relatedTaskIds: [], createdAt: base + 90_000 },
      // Sleep/restart gap > 10 minutes (should be skipped)
      { id: "u3", role: "user", content: "q3", relatedTaskIds: [], createdAt: base + 100_000 },
      {
        id: "a3",
        role: "assistant",
        content: "ans3",
        relatedTaskIds: [],
        createdAt: base + 100_000 + COMPACT_MAX_PLAUSIBLE_TURN_DURATION_MS + 5_000,
      },
      // Valid fast turn (6s)
      { id: "u4", role: "user", content: "q4", relatedTaskIds: [], createdAt: base + 900_000 },
      { id: "a4", role: "assistant", content: "ans4", relatedTaskIds: [], createdAt: base + 906_000 },
    ];
    expect(extractTurnDurationsMs(trickyMessages)).toEqual([24_000, 6_000]);
  });

  it("combines multiple triggered reasons cleanly in localized tooltip content", () => {
    // 10 turns (20 messages) that are both large AND slow
    const heavyAndSlow = makeTimedTurns(
      [21_000, 22_000, 23_000, 24_000, 25_000],
      { content: "长".repeat(2_800) }
    );
    const evaluation = evaluateCompactionAdvisability(heavyAndSlow);
    expect(evaluation.recommended).toBe(true);
    expect(evaluation.reasons).toEqual(["context_size", "slow_responses"]);

    const zhTip = buildCompactionTooltipContent(
      evaluation,
      createTranslator("zh-CN")
    );
    expect(zhTip.headline).toContain("建议压缩会话");
    expect(zhTip.reasonLines).toHaveLength(2);
    expect(zhTip.reasonLines[0]).toContain("tokens");
    expect(zhTip.reasonLines[1]).toContain("24s");
    expect(zhTip.plainText).toContain("tokens");
    expect(zhTip.plainText).toContain("24s");

    const enTip = buildCompactionTooltipContent(
      evaluation,
      createTranslator("en-US")
    );
    expect(enTip.headline).toContain("Recommended to compact session");
    expect(enTip.reasonLines).toHaveLength(2);
    expect(enTip.reasonLines[0]).toContain("tokens");
    expect(enTip.reasonLines[1]).toContain("24s");
  });

  it("renders toolbar Compact Session button with amber badge & reason tooltip when recommended, and clean default state otherwise", () => {
    const onCompact = vi.fn(async () => {});
    expect(COMPACT_BUTTON_MIN_MESSAGES).toBe(8);
    expect(canCompactSession(7)).toBe(false);
    expect(canCompactSession(8)).toBe(true);

    // 7 active messages -> disabled, no badge
    appStore.setMasterMessages(makeMessages(7));
    const disabledUnderMin = renderWithLocale(
      "zh-CN",
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: false,
        onCompact,
      })
    );
    expect(disabledUnderMin).toContain('data-testid="compact-session-btn"');
    expect(disabledUnderMin).toContain('data-recommended="false"');
    expect(disabledUnderMin).toContain('disabled=""');
    expect(disabledUnderMin).not.toContain('data-testid="compact-session-badge"');
    expect(disabledUnderMin).toContain("压缩会话");

    // 8 short fast messages & idle -> enabled, no amber highlight
    appStore.setMasterMessages(makeMessages(8));
    const enabledNormal = renderWithLocale(
      "en-US",
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: false,
        onCompact,
      })
    );
    expect(enabledNormal).toContain("Compact Session");
    expect(enabledNormal).toContain('data-recommended="false"');
    expect(enabledNormal).not.toContain('disabled=""');
    expect(enabledNormal).not.toContain('data-testid="compact-session-badge"');

    // Heavy context (10 long messages) -> amber highlight + badge + context size reason in tooltip
    appStore.setMasterMessages(
      makeMessages(10, { content: "测".repeat(3_000) })
    );
    const recommendedBySizeZh = renderWithLocale(
      "zh-CN",
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: false,
        onCompact,
      })
    );
    expect(recommendedBySizeZh).toContain('data-recommended="true"');
    expect(recommendedBySizeZh).toContain('data-testid="compact-session-badge"');
    expect(recommendedBySizeZh).toContain("bg-amber-400");
    expect(recommendedBySizeZh).toContain("建议压缩会话");
    expect(recommendedBySizeZh).toContain("tokens");

    // Slow recent turns -> amber highlight + badge + latency reason in tooltip (en-US)
    appStore.setMasterMessages(makeTimedTurns([4_000, 21_000, 24_000, 27_000]));
    const recommendedByLatencyEn = renderWithLocale(
      "en-US",
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: false,
        onCompact,
      })
    );
    expect(recommendedByLatencyEn).toContain('data-recommended="true"');
    expect(recommendedByLatencyEn).toContain('data-testid="compact-session-badge"');
    expect(recommendedByLatencyEn).toContain("Last 3 replies averaged 24s");

    // Compacting state -> spinner, disabled, hides recommendation badge
    const compactingState = renderWithLocale(
      "en-US",
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: true,
        onCompact,
      })
    );
    expect(compactingState).toContain("Compacting...");
    expect(compactingState).toContain('disabled=""');
    expect(compactingState).toContain('data-recommended="false"');
    expect(compactingState).not.toContain('data-testid="compact-session-badge"');

    // Post-compaction divider + 3 new messages -> disabled, no badge!
    appStore.setMasterMessages([
      ...makeMessages(60),
      makeCompactionDivider("compact-1"),
      ...makeMessages(3, { startIdx: 100 }),
    ]);
    const postCompact = renderWithLocale(
      "en-US",
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: false,
        onCompact,
      })
    );
    expect(postCompact).toContain('disabled=""');
    expect(postCompact).toContain('data-recommended="false"');
    expect(postCompact).not.toContain('data-testid="compact-session-badge"');

    // Busy Master -> disabled
    appStore.setMasterMessages(makeMessages(12));
    const disabledWhenBusy = renderWithLocale(
      "zh-CN",
      React.createElement(CompactSessionToolbarButton, {
        isWorking: true,
        compacting: false,
        onCompact,
      })
    );
    expect(disabledWhenBusy).toContain('disabled=""');
  });
});

describe("EngineModelPairSection default model label clarity", () => {
  const noop = () => {};

  it("displays fast-routing default label for agy Master and high-reasoning label for agy Worker", () => {
    const zhHtml = renderWithLocale(
      "zh-CN",
      React.createElement(EngineModelPairSection, {
        providers: [],
        masterProvider: "agy",
        masterModel: "",
        masterModels: [],
        workerProvider: "agy",
        workerModel: "",
        workerModels: [],
        onSelectMasterProvider: noop,
        onChangeMasterModel: noop,
        onSelectWorkerProvider: noop,
        onChangeWorkerModel: noop,
      })
    );
    expect(zhHtml).toContain("自动推荐（快思考 · 极速派单）");
    expect(zhHtml).toContain("自动推荐（深度推理 · CLI 默认）");

    const enHtml = renderWithLocale(
      "en-US",
      React.createElement(EngineModelPairSection, {
        providers: [],
        masterProvider: "agy",
        masterModel: "",
        masterModels: [],
        workerProvider: "agy",
        workerModel: "",
        workerModels: [],
        onSelectMasterProvider: noop,
        onChangeMasterModel: noop,
        onSelectWorkerProvider: noop,
        onChangeWorkerModel: noop,
      })
    );
    expect(enHtml).toContain("Auto (Fast Routing)");
    expect(enHtml).toContain("Auto (High Reasoning)");
  });

  it("uses clear CLI default labels for non-agy providers", () => {
    const enHtml = renderWithLocale(
      "en-US",
      React.createElement(EngineModelPairSection, {
        providers: [],
        masterProvider: "claude",
        masterModel: "",
        masterModels: [],
        workerProvider: "codex",
        workerModel: "",
        workerModels: [],
        onSelectMasterProvider: noop,
        onChangeMasterModel: noop,
        onSelectWorkerProvider: noop,
        onChangeWorkerModel: noop,
      })
    );
    expect(enHtml).toContain("Follow CLI Default");
    expect(enHtml).not.toContain("Auto (Fast Routing)");
  });
});
