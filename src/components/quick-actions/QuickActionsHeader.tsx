import React from "react";
import { Search, X, Zap } from "lucide-react";
import { useI18n } from "../../i18n";
import type { QuickActionCategoryFilter } from "../../utils/quickActions";

export interface QuickActionCategoryTab {
  key: QuickActionCategoryFilter;
  label: string;
  count?: number;
  urgent?: boolean;
}

interface QuickActionsHeaderProps {
  query: string;
  onQueryChange: (value: string) => void;
  searchInputRef: React.RefObject<HTMLInputElement | null>;
  onClose: () => void;
  categoryFilter: QuickActionCategoryFilter;
  onCategoryChange: (filter: QuickActionCategoryFilter) => void;
  tabs: QuickActionCategoryTab[];
}

export const QuickActionsHeader: React.FC<QuickActionsHeaderProps> = ({
  query,
  onQueryChange,
  searchInputRef,
  onClose,
  categoryFilter,
  onCategoryChange,
  tabs,
}) => {
  const { t } = useI18n();

  return (
    <>
      <div className="px-4 py-3 border-b border-line-subtle bg-card-header flex items-center gap-2.5">
        <Zap className="w-4 h-4 text-indigo-400 shrink-0" />
        <Search className="w-4 h-4 text-slate-500 shrink-0" />
        <input
          ref={searchInputRef}
          data-testid="quick-actions-search-input"
          value={query}
          onChange={(e) => onQueryChange(e.target.value)}
          placeholder={t("quickActions.searchPlaceholder")}
          className="w-full bg-transparent text-[13.5px] text-slate-100 placeholder:text-slate-500 focus:outline-none"
        />
        {query && (
          <button
            type="button"
            onClick={() => onQueryChange("")}
            className="p-1 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint cursor-pointer"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        )}
        <button
          type="button"
          onClick={onClose}
          title={t("common.actions.closeEsc")}
          className="px-1.5 py-0.5 rounded bg-tint border border-line font-mono text-[10.5px] text-slate-400 hover:text-slate-100 cursor-pointer shrink-0"
        >
          Esc
        </button>
      </div>

      <div className="px-3.5 py-2 border-b border-line-subtle bg-panel flex items-center gap-1.5 flex-wrap">
        {tabs.map((tab) => {
          const active = categoryFilter === tab.key;
          return (
            <button
              key={tab.key}
              type="button"
              data-testid={`quick-actions-tab-${tab.key}`}
              onClick={() => onCategoryChange(tab.key)}
              className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium transition-colors cursor-pointer ${
                active
                  ? "bg-indigo-500/22 text-indigo-100 border border-indigo-400/40"
                  : "text-slate-400 hover:text-slate-200 hover:bg-tint border border-transparent"
              }`}
            >
              <span>{tab.label}</span>
              {tab.count ? (
                <span
                  className={`px-1.5 py-0.2 rounded-full text-[10px] tabular-nums leading-none ${
                    tab.urgent
                      ? "bg-rose-500 text-white"
                      : "bg-tint-strong text-slate-300"
                  }`}
                >
                  {tab.count}
                </span>
              ) : null}
            </button>
          );
        })}
      </div>
    </>
  );
};
