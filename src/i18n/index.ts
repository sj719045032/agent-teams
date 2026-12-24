import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  createTranslator,
  DEFAULT_LOCALE,
  detectSystemLocale,
  enUS,
  formatRelativeTime,
  interpolate,
  loadSavedLocale,
  LOCALES,
  LOCALE_STORAGE_KEY,
  normalizeLocale,
  saveLocale,
  TRANSLATIONS,
  zhCN,
  type AppTranslateFn,
  type EnUSDict,
  type ZhCNDict,
} from "./core.ts";
import type {
  DotPath,
  ExtractPlaceholders,
  I18nContextValue,
  InterpolationValues,
  LeafValueAt,
  Locale,
  LocaleOption,
  ProviderCopy,
  SlashCommandCopy,
  TranslateFn,
  TranslationDict,
  TranslationKey,
  VarsForTemplate,
} from "./types.ts";

export type {
  AppTranslateFn,
  DotPath,
  EnUSDict,
  ExtractPlaceholders,
  I18nContextValue,
  InterpolationValues,
  LeafValueAt,
  Locale,
  LocaleOption,
  ProviderCopy,
  SlashCommandCopy,
  TranslateFn,
  TranslationDict,
  TranslationKey,
  VarsForTemplate,
  ZhCNDict,
};

export {
  createTranslator,
  DEFAULT_LOCALE,
  detectSystemLocale,
  enUS,
  formatRelativeTime,
  interpolate,
  loadSavedLocale,
  LOCALES,
  LOCALE_STORAGE_KEY,
  normalizeLocale,
  saveLocale,
  TRANSLATIONS,
  zhCN,
};

const defaultContextValue: I18nContextValue<ZhCNDict> = {
  locale: DEFAULT_LOCALE,
  setLocale: () => {},
  t: createTranslator(DEFAULT_LOCALE),
  formatRelativeTime: (timestampMs: number, overrideLocale?: Locale) =>
    formatRelativeTime(timestampMs, overrideLocale ?? DEFAULT_LOCALE),
  locales: LOCALES,
};

const I18nContext =
  createContext<I18nContextValue<ZhCNDict>>(defaultContextValue);

export interface I18nProviderProps {
  children: React.ReactNode;
  /** Initial locale (e.g. from `AppSettings.language`) used on first mount. */
  initialLocale?: string | null;
  /** Optional external locale synced from `AppSettings.language` updates. */
  locale?: string | null;
  /** Invoked whenever the user switches locale via `setLocale`. */
  onLocaleChange?: (locale: Locale) => void;
}

export const I18nProvider: React.FC<I18nProviderProps> = ({
  children,
  initialLocale,
  locale: syncedLocale,
  onLocaleChange,
}) => {
  const [locale, setLocaleState] = useState<Locale>(() =>
    loadSavedLocale(syncedLocale ?? initialLocale)
  );
  const lastSyncedRef = useRef<Locale | null>(
    syncedLocale && syncedLocale.trim() ? normalizeLocale(syncedLocale) : null
  );

  // Sync automatically when backend `AppSettings.language` changes, without clobbering local toggles.
  useEffect(() => {
    if (!syncedLocale || !syncedLocale.trim()) return;
    const normalized = normalizeLocale(syncedLocale);
    if (lastSyncedRef.current === normalized) return;
    lastSyncedRef.current = normalized;
    saveLocale(normalized);
    setLocaleState((prev) => (prev === normalized ? prev : normalized));
  }, [syncedLocale]);

  // Keep <html lang="..."> updated for accessibility and OS text rendering.
  useEffect(() => {
    if (typeof document !== "undefined" && document.documentElement) {
      document.documentElement.lang = locale;
    }
  }, [locale]);

  const setLocale = useCallback(
    (next: Locale | string) => {
      const normalized = saveLocale(next);
      lastSyncedRef.current = normalized;
      setLocaleState(normalized);
      onLocaleChange?.(normalized);
    },
    [onLocaleChange]
  );

  const t = useMemo(() => createTranslator(locale), [locale]);

  const boundFormatRelativeTime = useCallback(
    (timestampMs: number, overrideLocale?: Locale) =>
      formatRelativeTime(timestampMs, overrideLocale ?? locale),
    [locale]
  );

  const value = useMemo<I18nContextValue<ZhCNDict>>(
    () => ({
      locale,
      setLocale,
      t,
      formatRelativeTime: boundFormatRelativeTime,
      locales: LOCALES,
    }),
    [locale, setLocale, t, boundFormatRelativeTime]
  );

  return React.createElement(I18nContext.Provider, { value }, children);
};

export function useI18n(): I18nContextValue<ZhCNDict> {
  return useContext(I18nContext);
}
