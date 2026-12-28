import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  CollapsibleWidgetShell,
  MAX_PERSISTED_COLLAPSED_WIDGETS,
  WIDGET_COLLAPSE_STORAGE_KEY,
  WidgetPersistKeyProvider,
  clearPersistedCollapsedWidgets,
  isWidgetPersistedCollapsed,
  setWidgetPersistedCollapsed,
} from "../components/widgets/CollapsibleWidgetShell";

class MemoryStorage implements Storage {
  private map = new Map<string, string>();
  get length(): number {
    return this.map.size;
  }
  clear(): void {
    this.map.clear();
  }
  getItem(key: string): string | null {
    return this.map.has(key) ? this.map.get(key)! : null;
  }
  key(index: number): string | null {
    return Array.from(this.map.keys())[index] ?? null;
  }
  removeItem(key: string): void {
    this.map.delete(key);
  }
  setItem(key: string, value: string): void {
    this.map.set(key, String(value));
  }
}

const originalWindow = globalThis.window;

beforeEach(() => {
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: { localStorage: new MemoryStorage() },
  });
});

afterEach(() => {
  clearPersistedCollapsedWidgets();
  if (originalWindow === undefined) {
    // @ts-expect-error restore Node test global
    delete globalThis.window;
  } else {
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      value: originalWindow,
    });
  }
});

describe("CollapsibleWidgetShell persistence", () => {
  it("persists collapsed keys, clears on expand, and handles corrupt storage safely", () => {
    const key = "msg-1:projects:0";
    expect(isWidgetPersistedCollapsed(key)).toBe(false);

    setWidgetPersistedCollapsed(key, true);
    expect(isWidgetPersistedCollapsed(key)).toBe(true);

    setWidgetPersistedCollapsed(key, false);
    expect(isWidgetPersistedCollapsed(key)).toBe(false);
    expect(window.localStorage.getItem(WIDGET_COLLAPSE_STORAGE_KEY)).toBeNull();

    // Corrupt JSON fails closed without throwing
    window.localStorage.setItem(WIDGET_COLLAPSE_STORAGE_KEY, "{not-valid-json");
    expect(isWidgetPersistedCollapsed(key)).toBe(false);
  });

  it("enforces bounded LRU eviction at MAX_PERSISTED_COLLAPSED_WIDGETS", () => {
    for (let i = 0; i < MAX_PERSISTED_COLLAPSED_WIDGETS + 15; i++) {
      setWidgetPersistedCollapsed(`msg-${i}:tasks:0`, true);
    }

    const stored = JSON.parse(
      window.localStorage.getItem(WIDGET_COLLAPSE_STORAGE_KEY) || "[]"
    ) as string[];
    expect(stored).toHaveLength(MAX_PERSISTED_COLLAPSED_WIDGETS);
    expect(isWidgetPersistedCollapsed("msg-0:tasks:0")).toBe(false);
    expect(
      isWidgetPersistedCollapsed(
        `msg-${MAX_PERSISTED_COLLAPSED_WIDGETS + 14}:tasks:0`
      )
    ).toBe(true);
  });

  it("renders collapsed on first frame when WidgetPersistKeyProvider matches a persisted key", () => {
    const key = "msg-42:projects:0";
    setWidgetPersistedCollapsed(key, true);

    const collapsedHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(WidgetPersistKeyProvider, {
          persistKey: key,
          children: React.createElement(
            CollapsibleWidgetShell,
            {
              icon: React.createElement("span", null, "icon"),
              title: "已接入项目",
              badge: 6,
            },
            React.createElement("div", null, "PROJECT_BODY_CONTENT")
          ),
        }),
      })
    );

    expect(collapsedHtml).toContain('data-widget-collapsed="true"');
    expect(collapsedHtml).not.toContain("PROJECT_BODY_CONTENT");

    // Unpersisted sibling key renders expanded by default
    const expandedHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(WidgetPersistKeyProvider, {
          persistKey: "msg-43:projects:0",
          children: React.createElement(
            CollapsibleWidgetShell,
            {
              icon: React.createElement("span", null, "icon"),
              title: "已接入项目",
              badge: 6,
            },
            React.createElement("div", null, "PROJECT_BODY_CONTENT")
          ),
        }),
      })
    );

    expect(expandedHtml).toContain('data-widget-collapsed="false"');
    expect(expandedHtml).toContain("PROJECT_BODY_CONTENT");
  });
});
