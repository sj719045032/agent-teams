import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  COMPACT_BUTTON_MIN_MESSAGES,
  LONG_SESSION_HINT_REMIND_DELTA,
  LONG_SESSION_HINT_THRESHOLD,
  canCompactSession,
  countActiveUncompactedMessages,
  isCompactionDividerMessage,
  reconcileLongSessionDismiss,
  shouldShowLongSessionHint,
} from "../components/composer/longSessionHintHelpers";
import {
  CompactSessionToolbarButton,
  LongSessionHint,
} from "../components/composer/LongSessionHint";
import { EngineModelPairSection } from "../components/settings/EngineModelPairSection";
import { I18nProvider, type Locale } from "../i18n";
import { appStore } from "../store/appStore";
import type { MasterMessage } from "../types";

function renderWithLocale(locale: Locale, element: React.ReactNode): string {
  return renderToStaticMarkup(
    React.createElement(I18nProvider, { locale, children: element })
  );
}

function makeMessages(count: number, startIdx = 0): MasterMessage[] {
  return Array.from({ length: count }, (_, idx) => {
    const n = startIdx + idx;
    return {
      id: `msg-${n}`,
      role: n % 2 === 0 ? "user" : "assistant",
      content: `Message ${n}`,
      relatedTaskIds: [],
      createdAt: 1_700_000_000_000 + n * 1000,
    };
  });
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

describe("Master session compaction counting, threshold & dismiss behavior", () => {
  beforeEach(() => {
    appStore.resetStore();
  });

  it("counts active uncompacted messages after the latest 📦 compaction divider", () => {
    expect(countActiveUncompactedMessages([])).toBe(0);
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

    // New messages after the divider are counted cleanly (works for English divider too)
    const compactedEn = [
      ...compactedZh,
      ...makeMessages(14, 100),
      makeCompactionDivider(
        "compact-2",
        "📦 Session context compacted (fresh lightweight session started)\n- Key decisions preserved"
      ),
      ...makeMessages(5, 200),
    ];
    expect(countActiveUncompactedMessages(compactedEn)).toBe(5);
  });

  it("enforces >= 60 active message threshold with zero clutter below threshold", () => {
    expect(LONG_SESSION_HINT_THRESHOLD).toBe(60);
    expect(shouldShowLongSessionHint(0, null)).toBe(false);
    expect(shouldShowLongSessionHint(30, null)).toBe(false);
    expect(shouldShowLongSessionHint(59, null)).toBe(false);
    expect(shouldShowLongSessionHint(60, null)).toBe(true);
    expect(shouldShowLongSessionHint(85, null)).toBe(true);
  });

  it("hides after dismiss until the session compacts/resets or grows significantly", () => {
    const dismissedAt = 60;

    // Hidden immediately at and slightly above the dismissed watermark
    expect(shouldShowLongSessionHint(60, dismissedAt)).toBe(false);
    expect(shouldShowLongSessionHint(75, dismissedAt)).toBe(false);
    expect(
      shouldShowLongSessionHint(
        dismissedAt + LONG_SESSION_HINT_REMIND_DELTA - 1,
        dismissedAt
      )
    ).toBe(false);

    // Re-surfaces once conversation grows significantly (+REMIND_DELTA)
    const resurfaceAt = dismissedAt + LONG_SESSION_HINT_REMIND_DELTA;
    expect(shouldShowLongSessionHint(resurfaceAt, dismissedAt)).toBe(true);
    expect(shouldShowLongSessionHint(resurfaceAt + 5, dismissedAt)).toBe(true);

    // Dismissing again at the new watermark hides until the next delta
    expect(shouldShowLongSessionHint(resurfaceAt, resurfaceAt)).toBe(false);
    expect(
      shouldShowLongSessionHint(
        resurfaceAt + LONG_SESSION_HINT_REMIND_DELTA,
        resurfaceAt
      )
    ).toBe(true);
  });

  it("reconciles dismissal cleanly when session compacts or resets and grows back to threshold", () => {
    // Active dismissal persists while active count stays at or above watermark
    expect(reconcileLongSessionDismiss(60, 60)).toBe(60);
    expect(reconcileLongSessionDismiss(60, 82)).toBe(60);

    // Compacting/resetting drops active count below threshold and clears watermark
    expect(reconcileLongSessionDismiss(60, 0)).toBeNull();
    expect(reconcileLongSessionDismiss(60, 12)).toBeNull();
    expect(reconcileLongSessionDismiss(90, 65)).toBeNull();

    // After compaction clears watermark to null, hitting 60 new messages shows the hint again
    const cleared = reconcileLongSessionDismiss(60, 0);
    expect(cleared).toBeNull();
    expect(shouldShowLongSessionHint(60, cleared)).toBe(true);
  });

  it("renders nothing when active messages < 60 (including post-compaction) and shows Compact Session CTA at >= 60", () => {
    const onCompact = vi.fn(async () => {});

    // 59 active messages -> hidden
    appStore.setMasterMessages(makeMessages(59));
    expect(
      renderWithLocale(
        "zh-CN",
        React.createElement(LongSessionHint, {
          isWorking: false,
          compacting: false,
          onCompact,
        })
      )
    ).toBe("");

    // 60 active messages -> visible with Compact Session CTA (zh-CN)
    appStore.setMasterMessages(makeMessages(60));
    const zhMarkup = renderWithLocale(
      "zh-CN",
      React.createElement(LongSessionHint, {
        isWorking: false,
        compacting: false,
        onCompact,
      })
    );
    expect(zhMarkup).toContain('data-testid="long-session-hint"');
    expect(zhMarkup).toContain("60");
    expect(zhMarkup).toContain("压缩会话");
    expect(zhMarkup).toContain("暂时隐藏提示");

    // Compacting state shows spinner label and disables button (en-US)
    const enCompactingMarkup = renderWithLocale(
      "en-US",
      React.createElement(LongSessionHint, {
        isWorking: false,
        compacting: true,
        onCompact,
      })
    );
    expect(enCompactingMarkup).toContain('data-testid="long-session-hint"');
    expect(enCompactingMarkup).toContain("Compacting...");
    expect(enCompactingMarkup).toContain('disabled=""');

    // After appending compaction divider (60 old + 1 divider + 10 new = 71 total, 10 active) -> hidden!
    appStore.setMasterMessages([
      ...makeMessages(60),
      makeCompactionDivider("compact-1"),
      ...makeMessages(10, 100),
    ]);
    expect(
      renderWithLocale(
        "en-US",
        React.createElement(LongSessionHint, {
          isWorking: false,
          compacting: false,
          onCompact,
        })
      )
    ).toBe("");

    // Once 60 NEW messages accumulate after compaction -> visible again with count 60!
    appStore.setMasterMessages([
      ...makeMessages(60),
      makeCompactionDivider("compact-1"),
      ...makeMessages(60, 100),
    ]);
    const postCompactTrigger = renderWithLocale(
      "en-US",
      React.createElement(LongSessionHint, {
        isWorking: false,
        compacting: false,
        onCompact,
      })
    );
    expect(postCompactTrigger).toContain('data-testid="long-session-hint"');
    expect(postCompactTrigger).toContain("60");
    expect(postCompactTrigger).toContain("Compact Session");
  });

  it("enables toolbar Compact Session button only when active uncompacted messages >= 8 and idle", () => {
    const onCompact = vi.fn(async () => {});
    expect(COMPACT_BUTTON_MIN_MESSAGES).toBe(8);
    expect(canCompactSession(7)).toBe(false);
    expect(canCompactSession(8)).toBe(true);

    // 7 active messages -> disabled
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
    expect(disabledUnderMin).toContain('disabled=""');
    expect(disabledUnderMin).toContain("压缩会话");

    // 8 active messages & idle -> enabled
    appStore.setMasterMessages(makeMessages(8));
    const enabledAtMin = renderWithLocale(
      "en-US",
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: false,
        onCompact,
      })
    );
    expect(enabledAtMin).toContain("Compact Session");
    expect(enabledAtMin).not.toContain('disabled=""');

    // 20 old + compaction divider + 3 new -> 3 active (< 8) -> disabled!
    appStore.setMasterMessages([
      ...makeMessages(20),
      makeCompactionDivider("compact-1"),
      ...makeMessages(3, 100),
    ]);
    const disabledPostCompact = renderWithLocale(
      "en-US",
      React.createElement(CompactSessionToolbarButton, {
        isWorking: false,
        compacting: false,
        onCompact,
      })
    );
    expect(disabledPostCompact).toContain('disabled=""');

    // Busy or compacting -> disabled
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
