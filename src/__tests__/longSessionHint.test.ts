import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  LONG_SESSION_HINT_REMIND_DELTA,
  LONG_SESSION_HINT_THRESHOLD,
  reconcileLongSessionDismiss,
  shouldShowLongSessionHint,
} from "../components/composer/longSessionHintHelpers";
import { LongSessionHint } from "../components/composer/LongSessionHint";
import { EngineModelPairSection } from "../components/settings/EngineModelPairSection";
import { I18nProvider, type Locale } from "../i18n";
import { appStore } from "../store/appStore";
import type { MasterMessage } from "../types";

function renderWithLocale(locale: Locale, element: React.ReactNode): string {
  return renderToStaticMarkup(
    React.createElement(I18nProvider, { locale, children: element })
  );
}

function makeMessages(count: number): MasterMessage[] {
  return Array.from({ length: count }, (_, idx) => ({
    id: `msg-${idx}`,
    role: idx % 2 === 0 ? "user" : "assistant",
    content: `Message ${idx}`,
    relatedTaskIds: [],
    createdAt: 1_700_000_000_000 + idx * 1000,
  }));
}

describe("Long-session speedup hint threshold & dismiss behavior", () => {
  beforeEach(() => {
    appStore.resetStore();
  });

  it("enforces >= 60 message threshold with zero clutter below threshold", () => {
    expect(LONG_SESSION_HINT_THRESHOLD).toBe(60);
    expect(shouldShowLongSessionHint(0, null)).toBe(false);
    expect(shouldShowLongSessionHint(30, null)).toBe(false);
    expect(shouldShowLongSessionHint(59, null)).toBe(false);
    expect(shouldShowLongSessionHint(60, null)).toBe(true);
    expect(shouldShowLongSessionHint(85, null)).toBe(true);
  });

  it("hides after dismiss until the session resets or grows significantly", () => {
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

  it("reconciles dismissal cleanly when session resets and grows back to threshold", () => {
    // Active dismissal persists while conversation stays at or above watermark
    expect(reconcileLongSessionDismiss(60, 60)).toBe(60);
    expect(reconcileLongSessionDismiss(60, 82)).toBe(60);

    // Resetting the session clears the dismissal watermark
    expect(reconcileLongSessionDismiss(60, 0)).toBeNull();
    expect(reconcileLongSessionDismiss(60, 12)).toBeNull();
    expect(reconcileLongSessionDismiss(90, 65)).toBeNull();

    // After reset clears watermark to null, hitting 60 again shows the hint
    const cleared = reconcileLongSessionDismiss(60, 0);
    expect(cleared).toBeNull();
    expect(shouldShowLongSessionHint(60, cleared)).toBe(true);
  });

  it("renders nothing under 60 messages and localized 1-line hint at >= 60 messages", () => {
    const onReset = vi.fn(async () => {});

    appStore.setMasterMessages(makeMessages(59));
    const underMarkup = renderWithLocale(
      "zh-CN",
      React.createElement(LongSessionHint, { isWorking: false, onReset })
    );
    expect(underMarkup).toBe("");

    appStore.setMasterMessages(makeMessages(60));
    const zhMarkup = renderWithLocale(
      "zh-CN",
      React.createElement(LongSessionHint, { isWorking: false, onReset })
    );
    expect(zhMarkup).toContain('data-testid="long-session-hint"');
    expect(zhMarkup).toContain("60");
    expect(zhMarkup).toContain("开启新会话");
    expect(zhMarkup).toContain("暂时隐藏提示");

    const enMarkup = renderWithLocale(
      "en-US",
      React.createElement(LongSessionHint, { isWorking: true, onReset })
    );
    expect(enMarkup).toContain('data-testid="long-session-hint"');
    expect(enMarkup).toContain("60");
    expect(enMarkup).toContain("New Session");
    expect(enMarkup).toContain("Dismiss hint");
    expect(enMarkup).toContain("disabled");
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
