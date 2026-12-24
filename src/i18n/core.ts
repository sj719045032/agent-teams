import { enUS, type EnUSDict } from "./locales/en-US.ts";
import { zhCN, type ZhCNDict } from "./locales/zh-CN.ts";
import type {
  ExtractPlaceholders,
  InterpolationValues,
  Locale,
  LocaleOption,
  TranslateFn,
  TranslationDict,
  TranslationKey,
} from "./types.ts";

export const DEFAULT_LOCALE: Locale = "zh-CN";
export const LOCALE_STORAGE_KEY = "agent-teams:locale";

export const LOCALES: readonly LocaleOption[] = [
  {
    value: "zh-CN",
    label: "简体中文",
    nativeLabel: "简体中文",
    shortLabel: "中文",
  },
  {
    value: "en-US",
    label: "English",
    nativeLabel: "English",
    shortLabel: "EN",
  },
] as const;

export const TRANSLATIONS: Record<Locale, TranslationDict> = {
  "zh-CN": zhCN,
  "en-US": enUS,
};

// Compile-time check: every key's `{var}` placeholder set must match between zh-CN and en-US.
type ExactEqual<A, B> = [A] extends [B]
  ? [B] extends [A]
    ? true
    : never
  : never;

type CheckPlaceholderParity<A, B> = {
  [K in keyof A & keyof B]: A[K] extends string
    ? B[K] extends string
      ? ExactEqual<ExtractPlaceholders<A[K]>, ExtractPlaceholders<B[K]>>
      : never
    : CheckPlaceholderParity<A[K], B[K]>;
};

type AllTrue<T> = T extends true
  ? true
  : T extends Record<string, unknown>
    ? AllTrue<T[keyof T]>
    : never;

// eslint-disable-next-line @typescript-eslint/no-unused-vars
const _assertLocalePlaceholderParity: AllTrue<
  CheckPlaceholderParity<ZhCNDict, EnUSDict>
> = true;
void _assertLocalePlaceholderParity;

/**
 * Normalizes any raw locale string (e.g. "en", "en_GB", "zh-Hans") into a supported Locale.
 */
export function normalizeLocale(raw?: string | null): Locale {
  if (!raw) return DEFAULT_LOCALE;
  const cleaned = raw.trim().toLowerCase().replace(/_/g, "-");
  if (!cleaned) return DEFAULT_LOCALE;
  if (cleaned === "en" || cleaned.startsWith("en-") || cleaned === "english") {
    return "en-US";
  }
  if (cleaned === "zh" || cleaned.startsWith("zh-") || cleaned === "chinese") {
    return "zh-CN";
  }
  return DEFAULT_LOCALE;
}

/**
 * Detects the best matching Locale from browser/OS language settings.
 * Chinese system locales map to `zh-CN`; other non-empty locales map to `en-US`.
 */
export function detectSystemLocale(): Locale {
  try {
    const nav =
      typeof navigator !== "undefined"
        ? (navigator as { languages?: readonly string[]; language?: string })
        : undefined;
    const candidates: string[] = [];
    if (nav?.languages && nav.languages.length > 0) {
      candidates.push(...nav.languages);
    } else if (nav?.language) {
      candidates.push(nav.language);
    } else if (typeof Intl !== "undefined" && Intl.DateTimeFormat) {
      const resolved = Intl.DateTimeFormat().resolvedOptions().locale;
      if (resolved) candidates.push(resolved);
    }

    for (const raw of candidates) {
      const lower = raw.trim().toLowerCase().replace(/_/g, "-");
      if (!lower) continue;
      if (lower === "zh" || lower.startsWith("zh-")) {
        return "zh-CN";
      }
      if (lower === "en" || lower.startsWith("en-")) {
        return "en-US";
      }
    }
    if (candidates.some((c) => c.trim().length > 0)) {
      return "en-US";
    }
  } catch {
    // ignore environment access failures
  }
  return DEFAULT_LOCALE;
}

/**
 * Loads the persisted locale with priority:
 * 1. Explicit `settingsLanguage` (e.g. from `AppSettings.language`)
 * 2. Saved value in `localStorage`
 * 3. `detectSystemLocale()`
 */
export function loadSavedLocale(settingsLanguage?: string | null): Locale {
  if (settingsLanguage && settingsLanguage.trim()) {
    return normalizeLocale(settingsLanguage);
  }
  try {
    if (typeof localStorage !== "undefined") {
      const saved = localStorage.getItem(LOCALE_STORAGE_KEY);
      if (saved && saved.trim()) {
        return normalizeLocale(saved);
      }
    }
  } catch {
    // ignore storage errors in restricted contexts
  }
  return detectSystemLocale();
}

/**
 * Persists the active locale to `localStorage`.
 */
export function saveLocale(locale: Locale | string): Locale {
  const normalized = normalizeLocale(locale);
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(LOCALE_STORAGE_KEY, normalized);
    }
  } catch {
    // ignore storage errors in restricted contexts
  }
  return normalized;
}

function resolvePath(dict: TranslationDict, key: string): string | undefined {
  let cursor: unknown = dict;
  const parts = key.split(".");
  for (const part of parts) {
    if (
      cursor === null ||
      typeof cursor !== "object" ||
      !(part in (cursor as Record<string, unknown>))
    ) {
      return undefined;
    }
    cursor = (cursor as Record<string, unknown>)[part];
  }
  return typeof cursor === "string" ? cursor : undefined;
}

/**
 * Interpolates `{var}` placeholders safely without throwing on missing or nullish values.
 */
export function interpolate(
  template: string,
  vars?: InterpolationValues
): string {
  if (!vars) return template;
  return template.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, name: string) => {
    if (!(name in vars)) return match;
    const val = vars[name];
    if (val === null || val === undefined) return match;
    return String(val);
  });
}

/**
 * Creates a standalone translator bound to the given locale with safe fallback to `zh-CN` and key.
 */
export function createTranslator(locale: Locale): TranslateFn<ZhCNDict> {
  const normalized = normalizeLocale(locale);
  const primary = TRANSLATIONS[normalized];
  const fallback = TRANSLATIONS[DEFAULT_LOCALE];

  const translate = (
    key: TranslationKey,
    vars?: InterpolationValues
  ): string => {
    const raw = resolvePath(primary, key) ?? resolvePath(fallback, key);
    if (raw === undefined) {
      return String(key);
    }
    return interpolate(raw, vars);
  };

  return translate as TranslateFn<ZhCNDict>;
}

/**
 * Formats a Unix millisecond timestamp as a localized relative time string.
 * Examples:
 * - zh-CN: "刚刚", "18 秒前", "3 分钟前", "2 小时前", "4 天前", "12/24 15:30"
 * - en-US: "just now", "18s ago", "3m ago", "2h ago", "4d ago", "Dec 24, 15:30"
 */
export function formatRelativeTime(
  timestampMs: number,
  locale: Locale = DEFAULT_LOCALE,
  nowMs: number = Date.now()
): string {
  if (!Number.isFinite(timestampMs)) return "";
  const normalized = normalizeLocale(locale);
  const t = createTranslator(normalized);
  const safeNow = Number.isFinite(nowMs) ? nowMs : Date.now();
  const diffSec = Math.max(0, Math.floor((safeNow - timestampMs) / 1000));

  if (diffSec < 15) return t("common.time.justNow");
  if (diffSec < 60) return t("common.time.secondsAgo", { count: diffSec });

  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return t("common.time.minutesAgo", { count: mins });

  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return t("common.time.hoursAgo", { count: hrs });

  const days = Math.floor(hrs / 24);
  if (days < 7) return t("common.time.daysAgo", { count: days });

  const d = new Date(timestampMs);
  const hh = d.getHours().toString().padStart(2, "0");
  const mm = d.getMinutes().toString().padStart(2, "0");

  if (normalized === "en-US") {
    const months = [
      "Jan",
      "Feb",
      "Mar",
      "Apr",
      "May",
      "Jun",
      "Jul",
      "Aug",
      "Sep",
      "Oct",
      "Nov",
      "Dec",
    ];
    return `${months[d.getMonth()]} ${d.getDate()}, ${hh}:${mm}`;
  }

  return `${d.getMonth() + 1}/${d.getDate()} ${hh}:${mm}`;
}

export type AppTranslateFn = TranslateFn<ZhCNDict>;
export type { ZhCNDict, EnUSDict };
export { zhCN, enUS };
