import React, { createContext, useContext, useEffect, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { useI18n } from "../../i18n";

export const WIDGET_COLLAPSE_STORAGE_KEY = "baton.collapsedWidgets.v1";
export const MAX_PERSISTED_COLLAPSED_WIDGETS = 200;

const WidgetPersistKeyContext = createContext<string | undefined>(undefined);

export const WidgetPersistKeyProvider: React.FC<{
  persistKey?: string;
  children: React.ReactNode;
}> = ({ persistKey, children }) => (
  <WidgetPersistKeyContext.Provider value={persistKey}>
    {children}
  </WidgetPersistKeyContext.Provider>
);

function getStorage(): Storage | null {
  try {
    if (typeof window === "undefined" || !window.localStorage) return null;
    return window.localStorage;
  } catch {
    return null;
  }
}

function readCollapsedList(): string[] {
  const storage = getStorage();
  if (!storage) return [];
  try {
    const raw = storage.getItem(WIDGET_COLLAPSE_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is string => typeof item === "string" && item.length > 0
    );
  } catch {
    return [];
  }
}

function writeCollapsedList(keys: string[]): void {
  const storage = getStorage();
  if (!storage) return;
  try {
    if (keys.length === 0) {
      storage.removeItem(WIDGET_COLLAPSE_STORAGE_KEY);
    } else {
      storage.setItem(WIDGET_COLLAPSE_STORAGE_KEY, JSON.stringify(keys));
    }
  } catch {
    // Ignore storage quota / private-mode write errors gracefully
  }
}

/** Reads whether a specific widget card key was manually collapsed by the user. */
export function isWidgetPersistedCollapsed(persistKey?: string): boolean {
  if (!persistKey) return false;
  return readCollapsedList().includes(persistKey);
}

/**
 * Persists manual widget collapse state in a bounded LRU list (max 200 keys)
 * so collapsed cards stay folded across restarts and session switches without
 * unbounded storage growth.
 */
export function setWidgetPersistedCollapsed(
  persistKey: string,
  collapsed: boolean
): void {
  if (!persistKey) return;
  const filtered = readCollapsedList().filter((k) => k !== persistKey);
  if (collapsed) {
    filtered.push(persistKey);
    const capped =
      filtered.length > MAX_PERSISTED_COLLAPSED_WIDGETS
        ? filtered.slice(filtered.length - MAX_PERSISTED_COLLAPSED_WIDGETS)
        : filtered;
    writeCollapsedList(capped);
  } else {
    writeCollapsedList(filtered);
  }
}

export function clearPersistedCollapsedWidgets(): void {
  const storage = getStorage();
  if (!storage) return;
  try {
    storage.removeItem(WIDGET_COLLAPSE_STORAGE_KEY);
  } catch {
    // ignore
  }
}

export interface CollapsibleWidgetShellProps {
  icon: React.ReactNode;
  title: React.ReactNode;
  badge?: React.ReactNode;
  subtitle?: React.ReactNode;
  /** Optional header actions shown on the right while expanded. */
  actions?: React.ReactNode;
  defaultCollapsed?: boolean;
  /** Optional explicit persistence key; falls back to `WidgetPersistKeyProvider`. */
  persistKey?: string;
  children?: React.ReactNode;
}

/**
 * Shared collapsible container for all inline interactive chat widgets
 * (`tasks`, `projects`, `repos`, `sessions`).
 *
 * Clicking the header title or chevron smoothly folds the card into a single
 * 1-line compact header bar so long lists never distract from ongoing chat,
 * and remembers manually collapsed cards across restarts and session switches.
 */
export const CollapsibleWidgetShell: React.FC<CollapsibleWidgetShellProps> = ({
  icon,
  title,
  badge,
  subtitle,
  actions,
  defaultCollapsed = false,
  persistKey,
  children,
}) => {
  const { t } = useI18n();
  const contextKey = useContext(WidgetPersistKeyContext);
  const effectiveKey = persistKey ?? contextKey;

  const [collapsed, setCollapsed] = useState<boolean>(() =>
    effectiveKey
      ? isWidgetPersistedCollapsed(effectiveKey) || defaultCollapsed
      : defaultCollapsed
  );

  useEffect(() => {
    if (!effectiveKey) return;
    setCollapsed(isWidgetPersistedCollapsed(effectiveKey) || defaultCollapsed);
  }, [effectiveKey, defaultCollapsed]);

  const handleToggle = () => {
    setCollapsed((prev) => {
      const next = !prev;
      if (effectiveKey) {
        setWidgetPersistedCollapsed(effectiveKey, next);
      }
      return next;
    });
  };

  const toggleLabel = collapsed
    ? t("widgets.common.expand")
    : t("widgets.common.collapse");

  return (
    <div
      data-widget-collapsed={collapsed ? "true" : "false"}
      className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden"
    >
      <div
        className={`px-3 py-2 bg-[#111625] flex items-center justify-between gap-2 flex-wrap ${
          collapsed ? "" : "border-b border-white/[0.06]"
        }`}
      >
        <button
          type="button"
          onClick={handleToggle}
          aria-expanded={!collapsed}
          title={toggleLabel}
          className="group flex items-center gap-2 min-w-0 text-left cursor-pointer hover:text-white transition-colors"
        >
          <span className="text-slate-500 group-hover:text-slate-300 transition-colors shrink-0">
            {collapsed ? (
              <ChevronRight className="w-3.5 h-3.5" />
            ) : (
              <ChevronDown className="w-3.5 h-3.5" />
            )}
          </span>
          <span className="shrink-0 flex items-center">{icon}</span>
          <span className="text-[12px] font-medium text-slate-200 group-hover:text-white shrink-0">
            {title}
          </span>
          {badge !== undefined && badge !== null && (
            <span className="text-[10.5px] font-mono px-1.5 py-0.2 rounded bg-white/[0.06] text-slate-400 shrink-0">
              {badge}
            </span>
          )}
          {subtitle && (
            <span className="text-[10.5px] font-mono text-slate-500 truncate min-w-0">
              {subtitle}
            </span>
          )}
        </button>

        <div className="flex items-center gap-1.5 shrink-0">
          {!collapsed && actions}
          <button
            type="button"
            onClick={handleToggle}
            aria-label={toggleLabel}
            title={toggleLabel}
            className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded-md text-[10.5px] text-slate-500 hover:text-slate-200 hover:bg-white/[0.07] transition-colors cursor-pointer shrink-0"
          >
            <span>{toggleLabel}</span>
          </button>
        </div>
      </div>

      {!collapsed && children}
    </div>
  );
};
