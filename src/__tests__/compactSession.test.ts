import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createTranslator } from "../i18n";
import {
  appStore,
  DEFAULT_MASTER_CONTEXT_USAGE,
} from "../store/appStore";
import type { MasterContextUsage, MasterMessage } from "../types";
import {
  COMPACT_BUTTON_MIN_MESSAGES,
  buildContextIndicatorView,
  canCompactSession,
  countActiveUncompactedMessages,
  formatCompactMetric,
  isCompactionDividerMessage,
  sliceActiveUncompactedMessages,
} from "../components/composer/compactSessionHelpers";
import { CompactSessionToolbarButton } from "../components/composer/CompactSessionButton";

function makeMsg(
  role: MasterMessage["role"],
  content: string,
  idx: number
): MasterMessage {
  return {
    id: `m-${idx}`,
    role,
    content,
    relatedTaskIds: [],
    createdAt: 1_700_000_000_000 + idx * 1000,
  };
}

function makeDivider(idx: number): MasterMessage {
  return makeMsg(
    "system_event",
    "📦 已自动压缩会话上下文（底层占用 112K / 1.0M，已轻量重建并保留近期对话）\n\n### 已敲定决策\n- 保留近期对话",
    idx
  );
}

function makeUsage(
  overrides: Partial<MasterContextUsage> = {}
): MasterContextUsage {
  return {
    ...DEFAULT_MASTER_CONTEXT_USAGE,
    ...overrides,
  };
}

afterEach(() => {
  appStore.resetStore();
});

describe("compactSessionHelpers — real CLI context telemetry (zero latency heuristics)", () => {
  it("slices uncompacted messages strictly after the latest compaction divider", () => {
    const msgs: MasterMessage[] = [
      makeMsg("user", "old 1", 1),
      makeMsg("assistant", "old 2", 2),
      makeDivider(3),
      makeMsg("user", "fresh 1", 4),
      makeMsg("assistant", "fresh 2", 5),
    ];

    expect(isCompactionDividerMessage(msgs[2])).toBe(true);
    expect(isCompactionDividerMessage(msgs[0])).toBe(false);
    expect(countActiveUncompactedMessages(msgs)).toBe(2);
    expect(sliceActiveUncompactedMessages(msgs).map((m) => m.id)).toEqual([
      "m-4",
      "m-5",
    ]);
    expect(canCompactSession(COMPACT_BUTTON_MIN_MESSAGES - 1)).toBe(false);
    expect(canCompactSession(COMPACT_BUTTON_MIN_MESSAGES)).toBe(true);
  });

  it("formats token metrics cleanly across units", () => {
    expect(formatCompactMetric(850)).toBe("850");
    expect(formatCompactMetric(16_390)).toBe("16.4K");
    expect(formatCompactMetric(112_000)).toBe("112K");
    expect(formatCompactMetric(1_048_576)).toBe("1.0M");
  });

  it("renders exact CLI context percentage and auto-compact policy when window is reported", () => {
    const t = createTranslator("zh-CN");
    const msgs = [
      makeMsg("user", "a", 1),
      makeMsg("assistant", "b", 2),
      makeMsg("user", "c", 3),
      makeMsg("assistant", "d", 4),
    ];

    const view = buildContextIndicatorView(
      makeUsage({
        usedTokens: 36_000,
        contextWindow: 200_000,
        usageRatio: 0.18,
        isExact: true,
        activeMessageCount: 4,
        shouldAutoCompact: false,
      }),
      msgs,
      t
    );

    expect(view.canCompact).toBe(true);
    expect(view.usageBadge).toBe("18%");
    expect(view.isWarm).toBe(false);
    expect(view.tooltip.headline).toContain("36K / 200K");
    expect(view.tooltip.headline).toContain("18%");
    expect(view.tooltip.policyLine).toContain("65%");
    expect(view.tooltip.policyLine).toContain("110K");
    expect(view.tooltip.actionHint).toBeTruthy();
  });

  it("warms quietly when approaching auto-compaction ceiling (ratio or absolute cap)", () => {
    const t = createTranslator("en-US");
    const msgs = Array.from({ length: 6 }, (_, i) =>
      makeMsg(i % 2 === 0 ? "user" : "assistant", `msg ${i}`, i)
    );

    // 1M window at 90K tokens = 82% of the 110K absolute cap -> quiet warm tint
    const nearCap = buildContextIndicatorView(
      makeUsage({
        usedTokens: 90_000,
        contextWindow: 1_048_576,
        usageRatio: 90_000 / 1_048_576,
        isExact: true,
        activeMessageCount: 6,
        shouldAutoCompact: false,
      }),
      msgs,
      t
    );

    expect(nearCap.usageBadge).toBe("9%");
    expect(nearCap.isWarm).toBe(true);
    expect(nearCap.tooltip.headline).toContain("90K / 1.0M");
    expect(nearCap.tooltip.policyLine).toContain("65%");
    expect(nearCap.tooltip.policyLine).toContain("110K");
  });

  it("falls back cleanly to quiet label when no CLI telemetry has arrived yet", () => {
    const t = createTranslator("zh-CN");
    const msgs = [makeMsg("user", "hi", 1), makeMsg("assistant", "hello", 2)];
    const view = buildContextIndicatorView(makeUsage(), msgs, t);

    expect(view.canCompact).toBe(false);
    expect(view.usageBadge).toBeNull();
    expect(view.isWarm).toBe(false);
    expect(view.tooltip.actionHint).toBeNull();
    expect(view.tooltip.headline).toContain(String(COMPACT_BUTTON_MIN_MESSAGES));
  });
});

describe("CompactSessionToolbarButton SSR contract", () => {
  it("renders quiet compact label before CLI usage arrives and disables under min messages", () => {
    appStore.setMasterMessages([
      makeMsg("user", "u1", 1),
      makeMsg("assistant", "a1", 2),
    ]);
    appStore.setMasterContextUsage(makeUsage());

    const html = renderToStaticMarkup(
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: false,
        onCompact: vi.fn(async () => {}),
      })
    );

    expect(html).toContain('data-testid="compact-session-btn"');
    expect(html).toContain('data-usage-exact="false"');
    expect(html).toContain('data-warm="false"');
    expect(html).toMatch(/<button[^>]*\sdisabled(?:=|\s|>)/);
    expect(html).not.toContain('data-testid="compact-session-badge"');
  });

  it("renders real CLI usage ratio pill without noisy warning pings", () => {
    appStore.setMasterMessages(
      Array.from({ length: 6 }, (_, i) =>
        makeMsg(i % 2 === 0 ? "user" : "assistant", `turn ${i}`, i)
      )
    );
    appStore.setMasterContextUsage(
      makeUsage({
        usedTokens: 48_000,
        contextWindow: 200_000,
        usageRatio: 0.24,
        isExact: true,
        activeMessageCount: 6,
      })
    );

    const html = renderToStaticMarkup(
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: false,
        onCompact: vi.fn(async () => {}),
      })
    );

    expect(html).toContain('data-usage-exact="true"');
    expect(html).toContain('data-testid="context-usage-badge"');
    expect(html).toContain("24%");
    expect(html).not.toMatch(/<button[^>]*\sdisabled(?:=|\s|>)/);
    expect(html).not.toContain("animate-ping");
  });
});
