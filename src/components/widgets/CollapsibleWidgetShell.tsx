import React, { useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { useI18n } from "../../i18n";

export interface CollapsibleWidgetShellProps {
  icon: React.ReactNode;
  title: React.ReactNode;
  badge?: React.ReactNode;
  subtitle?: React.ReactNode;
  /** Optional header actions shown on the right while expanded. */
  actions?: React.ReactNode;
  defaultCollapsed?: boolean;
  children?: React.ReactNode;
}

/**
 * Shared collapsible container for all inline interactive chat widgets
 * (`tasks`, `projects`, `repos`, `sessions`).
 *
 * Clicking the header title or chevron smoothly folds the card into a single
 * 1-line compact header bar so long lists never distract from ongoing chat.
 */
export const CollapsibleWidgetShell: React.FC<CollapsibleWidgetShellProps> = ({
  icon,
  title,
  badge,
  subtitle,
  actions,
  defaultCollapsed = false,
  children,
}) => {
  const { t } = useI18n();
  const [collapsed, setCollapsed] = useState(defaultCollapsed);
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
          onClick={() => setCollapsed((v) => !v)}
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
            onClick={() => setCollapsed((v) => !v)}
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
