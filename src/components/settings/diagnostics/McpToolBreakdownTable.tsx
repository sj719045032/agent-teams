import React, { useMemo, useState } from "react";
import { ChevronDown, ChevronUp } from "lucide-react";
import type { McpToolTelemetryBreakdown } from "../../../types";
import { useI18n } from "../../../i18n";
import {
  HealthTone,
  McpSortKey,
  formatDurationCompact,
  formatRatePercent,
  getHealthTone,
  sortMcpToolBreakdown,
} from "./telemetryFormatters";

interface McpToolBreakdownTableProps {
  tools: McpToolTelemetryBreakdown[];
}

const TONE_BADGE_CLASS: Record<HealthTone, string> = {
  [HealthTone.Healthy]:
    "bg-emerald-500/15 text-emerald-300 border-emerald-400/25",
  [HealthTone.Warn]: "bg-amber-500/15 text-amber-300 border-amber-400/25",
  [HealthTone.Critical]: "bg-rose-500/15 text-rose-300 border-rose-400/25",
};

const DEFAULT_VISIBLE_MCP_ROWS = 6;

export const McpToolBreakdownTable: React.FC<McpToolBreakdownTableProps> = ({
  tools,
}) => {
  const { t } = useI18n();
  const [mcpSortBy, setMcpSortBy] = useState<McpSortKey>(McpSortKey.Calls);
  const [showAllTools, setShowAllTools] = useState(false);

  const sortedTools = useMemo(
    () => sortMcpToolBreakdown(tools, mcpSortBy),
    [tools, mcpSortBy]
  );

  if (sortedTools.length === 0) return null;

  const visibleTools = showAllTools
    ? sortedTools
    : sortedTools.slice(0, DEFAULT_VISIBLE_MCP_ROWS);

  return (
    <div className="p-3 rounded-xl bg-field border border-line-subtle space-y-2">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <span className="text-[11.5px] font-medium text-slate-300">
          {t("settings.diagnostics.mcpBreakdownTitle")}
        </span>
        <div className="inline-flex items-center gap-1 text-[10.5px]">
          <span className="text-slate-500 mr-0.5">
            {t("settings.diagnostics.sortBy")}
          </span>
          {(
            [
              {
                id: McpSortKey.Calls,
                label: t("settings.diagnostics.sortCalls"),
              },
              {
                id: McpSortKey.Errors,
                label: t("settings.diagnostics.sortErrors"),
              },
              {
                id: McpSortKey.Latency,
                label: t("settings.diagnostics.sortLatency"),
              },
            ] as const
          ).map((opt) => (
            <button
              key={opt.id}
              type="button"
              onClick={() => setMcpSortBy(opt.id)}
              className={`px-1.5 py-0.5 rounded border cursor-pointer transition-colors ${
                mcpSortBy === opt.id
                  ? "bg-sky-500/20 text-sky-200 border-sky-400/30"
                  : "text-slate-400 hover:text-slate-200 border-transparent"
              }`}
            >
              {opt.label}
            </button>
          ))}
        </div>
      </div>

      <div className="overflow-x-auto">
        <table className="w-full text-left border-collapse text-[11px]">
          <thead>
            <tr className="border-b border-line-subtle text-slate-500">
              <th className="py-1.5 pr-2 font-medium">
                {t("settings.diagnostics.colPlane")}
              </th>
              <th className="py-1.5 pr-2 font-medium">
                {t("settings.diagnostics.colTool")}
              </th>
              <th className="py-1.5 px-2 font-medium text-right">
                {t("settings.diagnostics.colCalls")}
              </th>
              <th className="py-1.5 px-2 font-medium text-right">
                {t("settings.diagnostics.colFailRate")}
              </th>
              <th className="py-1.5 pl-2 font-medium text-right">
                {t("settings.diagnostics.colLatency")}
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-line-subtle/60">
            {visibleTools.map((tool) => {
              const tone = getHealthTone(tool.failureRate);
              return (
                <tr
                  key={`${tool.plane}:${tool.toolName}`}
                  className="text-slate-300"
                >
                  <td className="py-1.5 pr-2">
                    <span className="px-1.5 py-0.5 rounded bg-tint text-[10px] font-mono text-slate-400">
                      {tool.plane}
                    </span>
                  </td>
                  <td className="py-1.5 pr-2 font-mono text-slate-200">
                    {tool.toolName}
                  </td>
                  <td className="py-1.5 px-2 text-right font-mono tabular-nums">
                    {tool.callCount}
                    {tool.errorCount > 0 && (
                      <span className="text-rose-300 ml-1">
                        ({tool.errorCount}✗)
                      </span>
                    )}
                  </td>
                  <td className="py-1.5 px-2 text-right">
                    <span
                      className={`inline-block px-1.5 py-0.2 rounded border text-[10px] font-mono tabular-nums ${TONE_BADGE_CLASS[tone]}`}
                    >
                      {formatRatePercent(tool.failureRate)}
                    </span>
                  </td>
                  <td className="py-1.5 pl-2 text-right font-mono tabular-nums text-slate-400">
                    {formatDurationCompact(tool.avgDurationMs)} /{" "}
                    {formatDurationCompact(tool.maxDurationMs)}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      {sortedTools.length > DEFAULT_VISIBLE_MCP_ROWS && (
        <button
          type="button"
          onClick={() => setShowAllTools((v) => !v)}
          className="inline-flex items-center gap-1 text-[11px] text-sky-300 hover:text-sky-200 cursor-pointer"
        >
          {showAllTools ? (
            <>
              <ChevronUp className="w-3.5 h-3.5" />
              {t("settings.diagnostics.showLess")}
            </>
          ) : (
            <>
              <ChevronDown className="w-3.5 h-3.5" />
              {t("settings.diagnostics.showAllTools", {
                count: sortedTools.length,
              })}
            </>
          )}
        </button>
      )}
    </div>
  );
};
