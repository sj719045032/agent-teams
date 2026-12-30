import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  ArrowDownWideNarrow,
  ArrowUpNarrowWide,
  Loader2,
  MousePointerClick,
  RefreshCw,
  Trash2,
} from "lucide-react";
import type { UiActionStat } from "../../../types";
import { api } from "../../../lib/api";
import { isTauriRuntime } from "../../../lib/appUpdater";
import { useI18n } from "../../../i18n";
import { ConfirmPopover } from "../../ConfirmPopover";

export type UiActionStatsSortDir = "desc" | "asc";

export interface UiActionStatsSectionProps {
  /** Optional stats override for deterministic unit testing. */
  statsOverride?: UiActionStat[];
  onClearOverride?: () => Promise<void> | void;
}

export function sortUiActionStats(
  stats: readonly UiActionStat[],
  dir: UiActionStatsSortDir
): UiActionStat[] {
  return [...stats].sort((a, b) => {
    const delta =
      dir === "desc"
        ? b.clickCount - a.clickCount
        : a.clickCount - b.clickCount;
    if (delta !== 0) return delta;
    if (b.lastClickedAt !== a.lastClickedAt) {
      return b.lastClickedAt - a.lastClickedAt;
    }
    return a.actionId.localeCompare(b.actionId);
  });
}

export const UiActionStatsSection: React.FC<UiActionStatsSectionProps> = ({
  statsOverride,
  onClearOverride,
}) => {
  const { t, formatRelativeTime } = useI18n();
  const [liveStats, setLiveStats] = useState<UiActionStat[]>([]);
  const [loading, setLoading] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [sortDir, setSortDir] = useState<UiActionStatsSortDir>("desc");

  const loadStats = useCallback(async () => {
    if (statsOverride !== undefined) return;
    if (!isTauriRuntime()) return;
    setLoading(true);
    setError(null);
    try {
      const rows = await api.listUiActionStats();
      setLiveStats(rows);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, [statsOverride]);

  useEffect(() => {
    void loadStats();
  }, [loadStats]);

  const stats = statsOverride ?? liveStats;
  const sortedStats = useMemo(
    () => sortUiActionStats(stats, sortDir),
    [stats, sortDir]
  );
  const totalClicks = useMemo(
    () => stats.reduce((acc, row) => acc + row.clickCount, 0),
    [stats]
  );

  const handleClear = async () => {
    setClearing(true);
    try {
      if (onClearOverride) {
        await onClearOverride();
      } else {
        await api.clearUiActionStats();
        setLiveStats([]);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setClearing(false);
    }
  };

  return (
    <div
      data-testid="ui-action-stats-section"
      className="p-4 rounded-xl bg-tint-subtle border border-line-subtle space-y-3"
    >
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="min-w-0">
          <div className="flex items-center gap-1.5 text-[13px] font-medium text-slate-100">
            <MousePointerClick className="w-3.5 h-3.5 text-sky-400" />
            <span>{t("settings.diagnostics.uiClicksTitle")}</span>
            {stats.length > 0 && (
              <span className="px-1.5 py-0.2 rounded bg-tint font-mono text-[10.5px] text-slate-300 tabular-nums">
                {t("settings.diagnostics.uiClicksTotalBadge", {
                  actions: stats.length,
                  clicks: totalClicks,
                })}
              </span>
            )}
          </div>
          <p className="text-[11px] text-slate-500 mt-0.5">
            {t("settings.diagnostics.uiClicksDesc")}
          </p>
        </div>

        <div className="flex items-center gap-1.5 shrink-0">
          {stats.length > 1 && (
            <button
              type="button"
              data-testid="ui-action-stats-sort-btn"
              onClick={() =>
                setSortDir((cur) => (cur === "desc" ? "asc" : "desc"))
              }
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11px] font-medium text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer transition-colors"
            >
              {sortDir === "desc" ? (
                <ArrowDownWideNarrow className="w-3 h-3 text-sky-300" />
              ) : (
                <ArrowUpNarrowWide className="w-3 h-3 text-sky-300" />
              )}
              <span>
                {sortDir === "desc"
                  ? t("settings.diagnostics.uiClicksSortDesc")
                  : t("settings.diagnostics.uiClicksSortAsc")}
              </span>
            </button>
          )}

          {statsOverride === undefined && (
            <button
              type="button"
              disabled={loading}
              onClick={() => void loadStats()}
              title={t("settings.diagnostics.refreshBtn")}
              className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer disabled:opacity-45 transition-colors"
            >
              <RefreshCw
                className={`w-3 h-3 ${loading ? "animate-spin" : ""}`}
              />
            </button>
          )}

          {stats.length > 0 && (
            <ConfirmPopover
              title={t("settings.diagnostics.uiClicksClearConfirmTitle")}
              description={t("settings.diagnostics.uiClicksClearConfirmDesc")}
              okText={t("settings.diagnostics.uiClicksClearBtn")}
              cancelText={t("common.actions.cancel")}
              danger
              disabled={clearing}
              onConfirm={handleClear}
            >
              <button
                type="button"
                data-testid="ui-action-stats-clear-btn"
                disabled={clearing}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11px] font-medium text-rose-300 bg-rose-500/10 hover:bg-rose-500/20 border border-rose-400/25 cursor-pointer disabled:opacity-45 transition-colors"
              >
                {clearing ? (
                  <Loader2 className="w-3 h-3 animate-spin" />
                ) : (
                  <Trash2 className="w-3 h-3" />
                )}
                <span>{t("settings.diagnostics.uiClicksClearBtn")}</span>
              </button>
            </ConfirmPopover>
          )}
        </div>
      </div>

      {error && (
        <p className="text-[11px] text-rose-300 break-words px-1">{error}</p>
      )}

      {loading && stats.length === 0 ? (
        <div className="flex items-center gap-2 text-[11.5px] text-slate-400 px-1 py-2">
          <Loader2 className="w-3.5 h-3.5 animate-spin text-sky-400" />
          <span>{t("common.empty.loading")}</span>
        </div>
      ) : sortedStats.length === 0 ? (
        <p className="text-[11.5px] text-slate-500 px-1">
          {t("settings.diagnostics.uiClicksEmpty")}
        </p>
      ) : (
        <div className="p-3 rounded-xl bg-field border border-line-subtle overflow-x-auto max-h-[260px] overflow-y-auto">
          <table className="w-full text-left border-collapse text-[11px]">
            <thead>
              <tr className="border-b border-line-subtle text-slate-500">
                <th className="py-1 pr-2 font-medium">
                  {t("settings.diagnostics.uiClicksColAction")}
                </th>
                <th className="py-1 px-2 font-medium">
                  {t("settings.diagnostics.uiClicksColSurface")}
                </th>
                <th className="py-1 px-2 font-medium text-right">
                  {t("settings.diagnostics.uiClicksColCount")}
                </th>
                <th className="py-1 pl-2 font-medium text-right">
                  {t("settings.diagnostics.uiClicksColLastClicked")}
                </th>
              </tr>
            </thead>
            <tbody className="divide-y divide-line-subtle/60">
              {sortedStats.map((row) => (
                <tr
                  key={`${row.surface}::${row.actionId}`}
                  data-testid="ui-action-stats-row"
                  className="text-slate-300"
                >
                  <td className="py-1.5 pr-2 font-mono text-slate-200">
                    {row.actionId}
                  </td>
                  <td className="py-1.5 px-2">
                    <span className="px-1.5 py-0.2 rounded bg-tint text-[10px] font-mono text-slate-400">
                      {row.surface}
                    </span>
                  </td>
                  <td className="py-1.5 px-2 text-right font-mono tabular-nums font-semibold text-sky-200">
                    {row.clickCount}
                  </td>
                  <td className="py-1.5 pl-2 text-right text-slate-400 tabular-nums">
                    {row.lastClickedAt > 0
                      ? formatRelativeTime(row.lastClickedAt)
                      : "-"}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
};
