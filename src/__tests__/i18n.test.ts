import { describe, expect, it } from "vitest";
import {
  createTranslator,
  DEFAULT_LOCALE,
  enUS,
  formatRelativeTime,
  interpolate,
  LOCALES,
  normalizeLocale,
  zhCN,
} from "../i18n/core";
import { verifyI18n } from "../i18n/verify";

function flattenKeys(
  obj: Record<string, unknown>,
  prefix = ""
): Map<string, string> {
  const out = new Map<string, string>();
  for (const [k, v] of Object.entries(obj)) {
    const path = prefix ? `${prefix}.${k}` : k;
    if (typeof v === "string") {
      out.set(path, v);
    } else if (v !== null && typeof v === "object") {
      for (const [subK, subV] of flattenKeys(
        v as Record<string, unknown>,
        path
      )) {
        out.set(subK, subV);
      }
    }
  }
  return out;
}

function extractPlaceholders(template: string): string[] {
  const vars = new Set<string>();
  const re = /\{([a-zA-Z0-9_]+)\}/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(template)) !== null) {
    vars.add(m[1]);
  }
  return [...vars].sort();
}

describe("i18n dictionaries and formatting", () => {
  it("passes full verifyI18n integrity suite with >= 382 symmetric keys", () => {
    const summary = verifyI18n();
    expect(summary.checksPassed).toBeGreaterThanOrEqual(6);
    expect(summary.totalKeys).toBeGreaterThanOrEqual(382);
    expect(summary.placeholderKeys).toBeGreaterThanOrEqual(20);
  });

  it("maintains 100% key symmetry and placeholder parity between zh-CN and en-US", () => {
    expect(LOCALES).toHaveLength(2);
    expect(DEFAULT_LOCALE).toBe("zh-CN");

    const zhMap = flattenKeys(zhCN as unknown as Record<string, unknown>);
    const enMap = flattenKeys(enUS as unknown as Record<string, unknown>);

    const zhKeys = [...zhMap.keys()].sort();
    const enKeys = [...enMap.keys()].sort();

    expect(zhKeys).toEqual(enKeys);
    expect(zhKeys.length).toBeGreaterThanOrEqual(382);

    for (const key of zhKeys) {
      const zhVal = zhMap.get(key)!;
      const enVal = enMap.get(key)!;
      expect(zhVal.trim().length, `empty zh-CN key: ${key}`).toBeGreaterThan(0);
      expect(enVal.trim().length, `empty en-US key: ${key}`).toBeGreaterThan(0);
      expect(
        extractPlaceholders(zhVal),
        `placeholder mismatch at ${key}`
      ).toEqual(extractPlaceholders(enVal));
    }
  });

  it("normalizes locales and interpolates parameters safely", () => {
    expect(normalizeLocale("zh-CN")).toBe("zh-CN");
    expect(normalizeLocale("zh_Hans")).toBe("zh-CN");
    expect(normalizeLocale("en-US")).toBe("en-US");
    expect(normalizeLocale("en_GB")).toBe("en-US");
    expect(normalizeLocale("unknown")).toBe("zh-CN");

    const tZh = createTranslator("zh-CN");
    const tEn = createTranslator("en-US");

    expect(tZh("settings.concurrency.label")).toContain("1~24");
    expect(tEn("settings.concurrency.label")).toContain("1–24");
    expect(
      tEn("settings.concurrency.hardwareHint", {
        cpus: 14,
        memGb: 36,
        recommended: 8,
      })
    ).toContain("14 cores / 36 GB RAM (recommended: 8)");
    expect(
      tEn("settings.diagnostics.exportSuccess", { path: "/tmp/diag.md" })
    ).toBe("Sanitized diagnostic bundle exported to: /tmp/diag.md");
    expect(interpolate("Run {count} ({missing})", { count: 0 })).toBe(
      "Run 0 ({missing})"
    );
  });

  it("formats relative times consistently for zh-CN and en-US", () => {
    const now = Date.UTC(2026, 11, 24, 12, 0, 0);

    expect(formatRelativeTime(now - 5_000, "zh-CN", now)).toBe("刚刚");
    expect(formatRelativeTime(now - 5_000, "en-US", now)).toBe("just now");
    expect(formatRelativeTime(now + 15_000, "en-US", now)).toBe("just now");

    expect(formatRelativeTime(now - 42_000, "zh-CN", now)).toBe("42 秒前");
    expect(formatRelativeTime(now - 42_000, "en-US", now)).toBe("42s ago");

    expect(formatRelativeTime(now - 7 * 60_000, "zh-CN", now)).toBe("7 分钟前");
    expect(formatRelativeTime(now - 7 * 60_000, "en-US", now)).toBe("7m ago");

    expect(formatRelativeTime(now - 5 * 3_600_000, "zh-CN", now)).toBe("5 小时前");
    expect(formatRelativeTime(now - 5 * 3_600_000, "en-US", now)).toBe("5h ago");

    expect(formatRelativeTime(now - 4 * 86_400_000, "zh-CN", now)).toBe("4 天前");
    expect(formatRelativeTime(now - 4 * 86_400_000, "en-US", now)).toBe("4d ago");

    expect(formatRelativeTime(now - 12 * 86_400_000, "zh-CN", now)).toMatch(
      /^\d{1,2}\/\d{1,2} \d{2}:\d{2}$/
    );
    expect(formatRelativeTime(now - 12 * 86_400_000, "en-US", now)).toMatch(
      /^[A-Z][a-z]{2} \d{1,2}, \d{2}:\d{2}$/
    );
    expect(formatRelativeTime(Number.NaN, "zh-CN", now)).toBe("");
  });
});
