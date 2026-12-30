import React, { useMemo, useState } from "react";
import {
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Database,
  FileText,
  Terminal,
} from "lucide-react";
import type { DiagnosticExportResult } from "../../../types";
import { useI18n } from "../../../i18n";

interface DiagnosticBundlePreviewProps {
  result: DiagnosticExportResult;
}

const LOG_PREVIEW_LIMIT = 20;

export const DiagnosticBundlePreview: React.FC<
  DiagnosticBundlePreviewProps
> = ({ result }) => {
  const { t } = useI18n();
  const [logsExpanded, setLogsExpanded] = useState(false);

  const { bundle, markdownPath, jsonPath } = result;
  const totalDbRows = useMemo(
    () => bundle.database.tables.reduce((acc, tbl) => acc + tbl.rowCount, 0),
    [bundle.database.tables]
  );
  const statusEntries = useMemo(
    () => Object.entries(bundle.database.taskStatusCounts),
    [bundle.database.taskStatusCounts]
  );
  const previewLogs = useMemo(
    () => bundle.recentLogs.slice(-LOG_PREVIEW_LIMIT),
    [bundle.recentLogs]
  );

  return (
    <div className="p-3.5 rounded-xl bg-emerald-500/[0.04] border border-emerald-400/20 space-y-3">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-1.5 text-[12.5px] font-medium text-emerald-200">
          <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400" />
          <span>{t("settings.diagnostics.bundleTitle")}</span>
        </div>
        <span className="text-[10.5px] font-mono text-slate-400">
          {bundle.system.os}/{bundle.system.arch} · v{bundle.system.appVersion}
        </span>
      </div>

      {/* Exported Paths */}
      <div className="space-y-1 text-[11px] font-mono">
        <p className="text-emerald-300/90 truncate" title={markdownPath}>
          <FileText className="w-3 h-3 inline mr-1.5 text-emerald-400" />
          MD: {markdownPath}
        </p>
        <p className="text-slate-400 truncate" title={jsonPath}>
          <FileText className="w-3 h-3 inline mr-1.5 text-slate-500" />
          JSON: {jsonPath}
        </p>
      </div>

      {/* Database & Status Snapshot */}
      <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5 text-[11px]">
        <div className="px-3 py-2 rounded-lg bg-field border border-line-subtle space-y-1">
          <div className="flex items-center gap-1.5 text-slate-400">
            <Database className="w-3 h-3 text-sky-400" />
            <span>{t("settings.diagnostics.bundleDbTitle")}</span>
          </div>
          <p className="text-slate-200 font-mono tabular-nums">
            {t("settings.diagnostics.bundleDbSummary", {
              version: bundle.database.schemaVersion,
              tables: bundle.database.tables.length,
              rows: totalDbRows,
            })}
          </p>
        </div>

        <div className="px-3 py-2 rounded-lg bg-field border border-line-subtle space-y-1">
          <div className="flex items-center gap-1.5 text-slate-400">
            <Terminal className="w-3 h-3 text-indigo-400" />
            <span>{t("settings.diagnostics.bundleTaskStatuses")}</span>
          </div>
          {statusEntries.length > 0 ? (
            <div className="flex items-center gap-1.5 flex-wrap">
              {statusEntries.map(([status, count]) => (
                <span
                  key={status}
                  className="px-1.5 py-0.5 rounded bg-tint text-[10px] font-mono text-slate-300 tabular-nums"
                >
                  {status}:{count}
                </span>
              ))}
            </div>
          ) : (
            <p className="text-slate-500">—</p>
          )}
        </div>
      </div>

      {/* Recent Sanitized Logs Collapsible */}
      {previewLogs.length > 0 && (
        <div className="space-y-1.5">
          <button
            type="button"
            onClick={() => setLogsExpanded((v) => !v)}
            className="inline-flex items-center gap-1 text-[11px] text-slate-300 hover:text-slate-100 cursor-pointer"
          >
            {logsExpanded ? (
              <ChevronUp className="w-3.5 h-3.5" />
            ) : (
              <ChevronDown className="w-3.5 h-3.5" />
            )}
            <span>
              {t("settings.diagnostics.bundleRecentLogs", {
                shown: previewLogs.length,
                total: bundle.logTotalLinesRead,
              })}
            </span>
          </button>

          {logsExpanded && (
            <pre className="p-2.5 rounded-lg bg-canvas border border-line-subtle text-[10.5px] font-mono text-slate-300 overflow-x-auto max-h-44 leading-relaxed whitespace-pre-wrap break-all">
              {previewLogs.join("\n")}
            </pre>
          )}
        </div>
      )}
    </div>
  );
};
