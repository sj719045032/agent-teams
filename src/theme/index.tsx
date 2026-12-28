import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";

export type ThemePreference = "dark" | "light" | "system";
export type ResolvedTheme = "dark" | "light";

export const THEME_STORAGE_KEY = "baton.theme.v1";

export function normalizeThemePreference(raw?: string | null): ThemePreference {
  const trimmed = (raw ?? "").trim().toLowerCase();
  if (trimmed === "light") return "light";
  if (trimmed === "system" || trimmed === "auto") return "system";
  return "dark";
}

export function detectSystemTheme(): ResolvedTheme {
  try {
    if (
      typeof window !== "undefined" &&
      typeof window.matchMedia === "function"
    ) {
      return window.matchMedia("(prefers-color-scheme: dark)").matches
        ? "dark"
        : "light";
    }
  } catch {
    // ignore in SSR / non-browser runtimes
  }
  return "dark";
}

export function resolveTheme(
  preference: ThemePreference,
  systemTheme: ResolvedTheme = detectSystemTheme()
): ResolvedTheme {
  return preference === "system" ? systemTheme : preference;
}

export function loadStoredThemePreference(): ThemePreference {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      return normalizeThemePreference(
        window.localStorage.getItem(THEME_STORAGE_KEY)
      );
    }
  } catch {
    // ignore storage access errors
  }
  return "dark";
}

export function persistThemePreference(preference: ThemePreference): void {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(THEME_STORAGE_KEY, preference);
    }
  } catch {
    // ignore storage quota / private-mode errors
  }
}

/**
 * Applies the resolved theme cleanly to the root document element (`data-theme`,
 * `.dark`/`.light` class, and native `color-scheme`) and syncs the native Tauri
 * macOS window chrome theme when running inside the desktop shell.
 */
export function applyThemeToDocument(
  resolved: ResolvedTheme,
  preference: ThemePreference
): void {
  if (typeof document !== "undefined" && document.documentElement) {
    const root = document.documentElement;
    root.setAttribute("data-theme", resolved);
    root.classList.toggle("dark", resolved === "dark");
    root.classList.toggle("light", resolved === "light");
    root.style.colorScheme = resolved;
  }
  if (typeof window !== "undefined") {
    try {
      void getCurrentWindow()
        .setTheme(preference === "system" ? null : resolved)
        .catch(() => {});
    } catch {
      // ignore outside Tauri webview
    }
  }
}

export function cycleThemePreference(
  current: ThemePreference
): ThemePreference {
  if (current === "dark") return "light";
  if (current === "light") return "system";
  return "dark";
}

export interface ThemeContextValue {
  theme: ThemePreference;
  resolvedTheme: ResolvedTheme;
  setTheme: (next: ThemePreference) => void;
  cycleTheme: () => void;
}

const ThemeContext = createContext<ThemeContextValue>({
  theme: "dark",
  resolvedTheme: "dark",
  setTheme: () => {},
  cycleTheme: () => {},
});

export interface ThemeProviderProps {
  initialTheme?: ThemePreference;
  children: React.ReactNode;
}

export const ThemeProvider: React.FC<ThemeProviderProps> = ({
  initialTheme,
  children,
}) => {
  const [theme, setThemeState] = useState<ThemePreference>(() =>
    initialTheme ? normalizeThemePreference(initialTheme) : loadStoredThemePreference()
  );
  const [systemTheme, setSystemTheme] = useState<ResolvedTheme>(() =>
    detectSystemTheme()
  );

  const resolvedTheme = resolveTheme(theme, systemTheme);

  const setTheme = useCallback((next: ThemePreference) => {
    const normalized = normalizeThemePreference(next);
    setThemeState(normalized);
    persistThemePreference(normalized);
  }, []);

  const cycleTheme = useCallback(() => {
    setThemeState((prev) => {
      const next = cycleThemePreference(prev);
      persistThemePreference(next);
      return next;
    });
  }, []);

  // Listen to OS dark/light theme changes when running in browser/webview
  useEffect(() => {
    if (
      typeof window === "undefined" ||
      typeof window.matchMedia !== "function"
    ) {
      return;
    }
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const handleChange = (e: MediaQueryListEvent) => {
      setSystemTheme(e.matches ? "dark" : "light");
    };
    setSystemTheme(mq.matches ? "dark" : "light");
    mq.addEventListener("change", handleChange);
    return () => mq.removeEventListener("change", handleChange);
  }, []);

  // Apply to DOM + Tauri native window chrome on every resolution change
  useEffect(() => {
    applyThemeToDocument(resolvedTheme, theme);
  }, [resolvedTheme, theme]);

  const value = useMemo<ThemeContextValue>(
    () => ({
      theme,
      resolvedTheme,
      setTheme,
      cycleTheme,
    }),
    [theme, resolvedTheme, setTheme, cycleTheme]
  );

  return (
    <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>
  );
};

export function useTheme(): ThemeContextValue {
  return useContext(ThemeContext);
}
