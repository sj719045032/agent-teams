import React, { useState } from "react";
import {
  AlertTriangle,
  Ban,
  Bell,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Minimize2,
  Users,
  XCircle,
} from "lucide-react";
import { useI18n } from "../../i18n";
import { MarkdownBlock } from "../MarkdownBlock";
import type { SystemToneIconKind } from "./systemReportStyles";

export function SystemToneIcon({ kind }: { kind: SystemToneIconKind }) {
  switch (kind) {
    case "error":
      return <XCircle className="w-3.5 h-3.5 text-rose-300" />;
    case "attention":
      return <AlertTriangle className="w-3.5 h-3.5 text-amber-300" />;
    case "team":
      return <Users className="w-3.5 h-3.5 text-violet-300" />;
    case "done":
      return <CheckCircle2 className="w-3.5 h-3.5 text-emerald-300" />;
    default:
      return <Bell className="w-3.5 h-3.5 text-emerald-300" />;
  }
}

export const CompactionDividerRow: React.FC<{
  msgId: string;
  createdAt: number;
  header?: string;
  summary?: string;
}> = ({ msgId, createdAt, header, summary }) => {
  const { t, formatRelativeTime } = useI18n();
  const [expanded, setExpanded] = useState(false);

  return (
    <div
      data-msg-id={msgId}
      data-msg-template="compaction_divider"
      className="cv-auto py-1"
    >
      <div className="flex items-center gap-3">
        <div className="h-px flex-1 bg-tint" />
        <div className="inline-flex items-center gap-2 px-3 py-1 rounded-full bg-indigo-500/[0.08] border border-indigo-400/20 text-[11.5px] text-indigo-200/90 max-w-full">
          <Minimize2 className="w-3 h-3 text-indigo-300 shrink-0" />
          <span className="truncate font-medium">
            {header || t("masterChat.templates.compactionTitle")}
          </span>
          <span className="text-[10.5px] text-slate-500 shrink-0">
            {formatRelativeTime(createdAt)}
          </span>
          {summary && (
            <button
              type="button"
              onClick={() => setExpanded((v) => !v)}
              className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded text-[10.5px] text-indigo-300 hover:text-indigo-100 hover:bg-indigo-500/20 transition-colors cursor-pointer shrink-0"
            >
              {expanded ? (
                <>
                  <ChevronUp className="w-3 h-3" />
                  <span>{t("masterChat.templates.compactionCollapse")}</span>
                </>
              ) : (
                <>
                  <ChevronDown className="w-3 h-3" />
                  <span>{t("masterChat.templates.compactionExpand")}</span>
                </>
              )}
            </button>
          )}
        </div>
        <div className="h-px flex-1 bg-tint" />
      </div>
      {expanded && summary && (
        <div className="mt-2 mx-auto max-w-2xl rounded-xl border border-indigo-400/18 bg-card px-4 py-3">
          <MarkdownBlock content={summary} />
        </div>
      )}
    </div>
  );
};

export const CancelledTurnNoticeRow: React.FC<{
  msgId: string;
  createdAt: number;
  cleanText?: string;
}> = ({ msgId, createdAt, cleanText }) => {
  const { t, formatRelativeTime } = useI18n();
  return (
    <div
      data-msg-id={msgId}
      data-msg-template="assistant_cancelled"
      className="cv-auto flex items-center gap-2 pl-9 py-0.5 text-[11.5px] text-slate-400"
    >
      <span className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-tint-subtle border border-line-subtle">
        <Ban className="w-3 h-3 text-slate-400 shrink-0" />
        <span>
          {cleanText || t("masterChat.templates.assistantCancelled")}
        </span>
        <span className="text-[10.5px] text-slate-500">
          · {formatRelativeTime(createdAt)}
        </span>
      </span>
    </div>
  );
};
