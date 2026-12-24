import {
  createTranslator,
  DEFAULT_LOCALE,
  enUS,
  formatRelativeTime,
  interpolate,
  LOCALES,
  normalizeLocale,
  TRANSLATIONS,
  zhCN,
} from "./core.ts";
import type { TranslationKey } from "./types.ts";

function assert(condition: unknown, message: string): void {
  if (!condition) {
    throw new Error(`i18n check failed: ${message}`);
  }
}

function assertEqual<T>(actual: T, expected: T, label: string): void {
  if (actual !== expected) {
    throw new Error(
      `i18n assertion failed (${label}): expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`
    );
  }
}

function flattenDict(
  obj: Record<string, unknown>,
  prefix = ""
): Map<string, string> {
  const out = new Map<string, string>();
  for (const [k, v] of Object.entries(obj)) {
    const path = prefix ? `${prefix}.${k}` : k;
    if (typeof v === "string") {
      out.set(path, v);
    } else if (v !== null && typeof v === "object") {
      for (const [subK, subV] of flattenDict(
        v as Record<string, unknown>,
        path
      )) {
        out.set(subK, subV);
      }
    } else {
      throw new Error(`Invalid translation value at ${path}: ${typeof v}`);
    }
  }
  return out;
}

function extractPlaceholders(template: string): string[] {
  const set = new Set<string>();
  const re = /\{([a-zA-Z0-9_]+)\}/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(template)) !== null) {
    set.add(m[1]);
  }
  return [...set].sort();
}

export interface VerifySummary {
  totalKeys: number;
  placeholderKeys: number;
  checksPassed: number;
}

export function verifyI18n(): VerifySummary {
  let checksPassed = 0;

  // 1. Supported locale list integrity
  assertEqual(LOCALES.length, 2, "LOCALES.length");
  assertEqual(DEFAULT_LOCALE, "zh-CN", "DEFAULT_LOCALE");
  assert(Boolean(TRANSLATIONS["zh-CN"]), "zh-CN dictionary exists");
  assert(Boolean(TRANSLATIONS["en-US"]), "en-US dictionary exists");
  checksPassed++;

  // 2. Complete key symmetry + non-empty values
  const zhMap = flattenDict(zhCN as unknown as Record<string, unknown>);
  const enMap = flattenDict(enUS as unknown as Record<string, unknown>);

  const zhKeys = [...zhMap.keys()].sort();
  const enKeys = [...enMap.keys()].sort();

  const missingInEn = zhKeys.filter((k) => !enMap.has(k));
  const extraInEn = enKeys.filter((k) => !zhMap.has(k));
  assert(
    missingInEn.length === 0,
    `Keys missing in en-US: ${missingInEn.join(", ")}`
  );
  assert(
    extraInEn.length === 0,
    `Extra keys in en-US: ${extraInEn.join(", ")}`
  );
  assert(zhKeys.length >= 180, `Expected >= 180 keys, got ${zhKeys.length}`);
  checksPassed++;

  // 3. Non-empty strings and 100% `{var}` placeholder parity across every key
  let placeholderKeys = 0;
  for (const key of zhKeys) {
    const zhVal = zhMap.get(key)!;
    const enVal = enMap.get(key)!;
    assert(zhVal.trim().length > 0, `Empty zh-CN string for key "${key}"`);
    assert(enVal.trim().length > 0, `Empty en-US string for key "${key}"`);

    const zhVars = extractPlaceholders(zhVal);
    const enVars = extractPlaceholders(enVal);
    if (zhVars.length > 0) placeholderKeys++;

    assertEqual(
      zhVars.join(","),
      enVars.join(","),
      `Placeholder mismatch at "${key}" (zh=[${zhVars.join(",")}], en=[${enVars.join(",")}])`
    );
  }
  assert(placeholderKeys >= 20, `Expected >= 20 interpolated keys`);
  checksPassed++;

  // 4. normalizeLocale edge cases
  assertEqual(normalizeLocale("zh-CN"), "zh-CN", "normalize zh-CN");
  assertEqual(normalizeLocale("zh_Hans"), "zh-CN", "normalize zh_Hans");
  assertEqual(normalizeLocale("zh"), "zh-CN", "normalize zh");
  assertEqual(normalizeLocale("en-US"), "en-US", "normalize en-US");
  assertEqual(normalizeLocale("en_GB"), "en-US", "normalize en_GB");
  assertEqual(normalizeLocale("EN"), "en-US", "normalize EN");
  assertEqual(normalizeLocale(""), "zh-CN", "normalize empty");
  assertEqual(normalizeLocale(undefined), "zh-CN", "normalize undefined");
  assertEqual(normalizeLocale("fr-FR"), "zh-CN", "normalize unknown fallback");
  checksPassed++;

  // 5. createTranslator & interpolation behavior (including 0 and safe fallback)
  const tZh = createTranslator("zh-CN");
  const tEn = createTranslator("en-US");

  assertEqual(tZh("common.status.running"), "运行中", "zh status running");
  assertEqual(tEn("common.status.running"), "Running", "en status running");
  assertEqual(
    tZh("topBar.tasks.runningAndAttention", { running: 2, attention: 1 }),
    "2 运行中 · 1 待处理",
    "zh multi-var interpolation"
  );
  assertEqual(
    tEn("topBar.tasks.runningAndAttention", { running: 2, attention: 1 }),
    "2 running · 1 attention",
    "en multi-var interpolation"
  );
  assertEqual(
    tZh("topBar.tasks.count", { count: 0 }),
    "任务 (0)",
    "numeric 0 interpolation"
  );
  assertEqual(
    tEn("widgets.diff.subtitle", { files: 3, additions: 42, deletions: 7 }),
    "3 files · +42 -7",
    "widget diff interpolation"
  );
  assertEqual(
    interpolate("Hello {name}, {missing}!", { name: "Ada" }),
    "Hello Ada, {missing}!",
    "missing placeholder preserved safely"
  );
  assertEqual(
    tEn("nonexistent.runtime.key" as unknown as TranslationKey),
    "nonexistent.runtime.key",
    "unknown runtime key returns key safely"
  );
  checksPassed++;

  // 6. formatRelativeTime across ranges in both zh-CN and en-US
  const now = Date.UTC(2026, 11, 24, 12, 0, 0);
  assertEqual(
    formatRelativeTime(now - 5_000, "zh-CN", now),
    "刚刚",
    "zh just now"
  );
  assertEqual(
    formatRelativeTime(now - 5_000, "en-US", now),
    "just now",
    "en just now"
  );
  assertEqual(
    formatRelativeTime(now + 10_000, "en-US", now),
    "just now",
    "future timestamp clamped"
  );
  assertEqual(
    formatRelativeTime(now - 35_000, "zh-CN", now),
    "35 秒前",
    "zh seconds ago"
  );
  assertEqual(
    formatRelativeTime(now - 35_000, "en-US", now),
    "35s ago",
    "en seconds ago"
  );
  assertEqual(
    formatRelativeTime(now - 3 * 60_000, "zh-CN", now),
    "3 分钟前",
    "zh minutes ago"
  );
  assertEqual(
    formatRelativeTime(now - 3 * 60_000, "en-US", now),
    "3m ago",
    "en minutes ago"
  );
  assertEqual(
    formatRelativeTime(now - 2 * 3_600_000, "zh-CN", now),
    "2 小时前",
    "zh hours ago"
  );
  assertEqual(
    formatRelativeTime(now - 2 * 3_600_000, "en-US", now),
    "2h ago",
    "en hours ago"
  );
  assertEqual(
    formatRelativeTime(now - 3 * 86_400_000, "zh-CN", now),
    "3 天前",
    "zh days ago"
  );
  assertEqual(
    formatRelativeTime(now - 3 * 86_400_000, "en-US", now),
    "3d ago",
    "en days ago"
  );
  const oldZh = formatRelativeTime(now - 10 * 86_400_000, "zh-CN", now);
  const oldEn = formatRelativeTime(now - 10 * 86_400_000, "en-US", now);
  assert(/^\d{1,2}\/\d{1,2} \d{2}:\d{2}$/.test(oldZh), `zh date format: ${oldZh}`);
  assert(
    /^[A-Z][a-z]{2} \d{1,2}, \d{2}:\d{2}$/.test(oldEn),
    `en date format: ${oldEn}`
  );
  assertEqual(
    formatRelativeTime(Number.NaN, "en-US", now),
    "",
    "NaN timestamp returns empty string"
  );
  checksPassed++;

  return {
    totalKeys: zhKeys.length,
    placeholderKeys,
    checksPassed,
  };
}

// Auto-run when executed directly via `node src/i18n/verify.ts`
const maybeProcess = (
  globalThis as { process?: { argv?: string[]; exitCode?: number } }
).process;
if (maybeProcess?.argv?.some((arg) => arg.endsWith("verify.ts"))) {
  const summary = verifyI18n();
  console.log(
    `[i18n verify] PASS: ${summary.checksPassed} suites, ${summary.totalKeys} symmetric keys (${summary.placeholderKeys} with placeholders).`
  );
}
