import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { DEFAULT_SETTINGS } from "../store/appStore";
import { PreferencesTab } from "../components/settings/PreferencesTab";
import { MentionChip } from "../components/composer/MentionChip";
import {
  THEME_STORAGE_KEY,
  ThemeProvider,
  cycleThemePreference,
  loadStoredThemePreference,
  normalizeThemePreference,
  persistThemePreference,
  resolveTheme,
} from "../theme";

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

describe("Theme state machine & persistence", () => {
  it("normalizes preferences and resolves system theme deterministically", () => {
    expect(normalizeThemePreference("light")).toBe("light");
    expect(normalizeThemePreference("SYSTEM")).toBe("system");
    expect(normalizeThemePreference("auto")).toBe("system");
    expect(normalizeThemePreference("unknown")).toBe("dark");
    expect(normalizeThemePreference(null)).toBe("dark");

    expect(resolveTheme("dark", "light")).toBe("dark");
    expect(resolveTheme("light", "dark")).toBe("light");
    expect(resolveTheme("system", "light")).toBe("light");
    expect(resolveTheme("system", "dark")).toBe("dark");
  });

  it("cycles dark -> light -> system -> dark and persists cleanly", () => {
    expect(cycleThemePreference("dark")).toBe("light");
    expect(cycleThemePreference("light")).toBe("system");
    expect(cycleThemePreference("system")).toBe("dark");

    expect(loadStoredThemePreference()).toBe("dark");
    persistThemePreference("light");
    expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("light");
    expect(loadStoredThemePreference()).toBe("light");

    persistThemePreference("system");
    expect(loadStoredThemePreference()).toBe("system");
  });

  it("renders Dark / Light / System appearance controls in PreferencesTab", () => {
    const html = renderToStaticMarkup(
      React.createElement(ThemeProvider, {
        initialTheme: "light",
        children: React.createElement(I18nProvider, {
          initialLocale: "zh-CN",
          children: React.createElement(PreferencesTab, {
            form: { ...DEFAULT_SETTINGS },
            onPatchForm: () => {},
          }),
        }),
      })
    );

    expect(html).toContain("界面外观主题");
    expect(html).toContain("深色");
    expect(html).toContain("浅色");
    expect(html).toContain("跟随系统");
    expect(html).toContain('aria-pressed="true"');
  });

  it("renders bubble MentionChip with theme-adaptive semantic classes instead of dark-only fills", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(MentionChip, {
          surface: "bubble",
          mention: {
            kind: "task",
            id: "t-1",
            label: "核查镜像并生成测试部署包",
            subtitle: "cbdc-chain",
          },
          onClick: () => {},
        }),
      })
    );
    expect(html).toContain("user-mention-chip");
    expect(html).toContain("user-mention-chip-sub");
    expect(html).not.toContain("bg-teal-950");
    expect(html).not.toContain("text-teal-200");
  });
});
