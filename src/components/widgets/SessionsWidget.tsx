import React, { useMemo, useState } from "react";
import { History, Loader2, RotateCcw } from "lucide-react";
import { api } from "../../lib/api";
import { formatRelativeTime, useI18n } from "../../i18n";
import { appStoreActions } from "../../store/appStore";
import { CollapsibleWidgetShell } from "./CollapsibleWidgetShell";
import { MarkdownBlock } from "../MarkdownBlock";
import type { WidgetRenderer } from "./widgetTypes";

interface RecalledSessionItem {
  sessionId?: string;
  session_id?: string;
  title?: string;
  summary?: string;
  messageCount?: number;
  message_count?: number;
  archivedAt?: number;
  archived_at?: number;
  matchedSnippets?: string[];
  matched_snippets?: string[];
}

export const SessionsWidget: WidgetRenderer = ({ card }) => {
  const { t, locale } = useI18n();
  const [restoringId, setRestoringId] = useState<string | null>(null);

  const query = typeof card.query === "string" ? card.query.trim() : "";
  const sessions = useMemo(() => {
    if (!Array.isArray(card.sessions)) return [];
    return (card.sessions as RecalledSessionItem[])
      .map((raw) => {
        const id = String(raw.sessionId ?? raw.session_id ?? "").trim();
        const title = String(raw.title ?? "").trim();
        const summary = String(raw.summary ?? "").trim();
        const messageCount = Number(raw.messageCount ?? raw.message_count ?? 0);
        const archivedAt = Number(raw.archivedAt ?? raw.archived_at ?? 0);
        const snippets = Array.isArray(raw.matchedSnippets)
          ? raw.matchedSnippets
          : Array.isArray(raw.matched_snippets)
          ? raw.matched_snippets
          : [];
        return {
          id,
          title: title || t("widgets.sessions.untitled"),
          summary,
          messageCount: Number.isFinite(messageCount) ? messageCount : 0,
          archivedAt: Number.isFinite(archivedAt) ? archivedAt : 0,
          snippet: snippets.find((s) => typeof s === "string" && s.trim()) ?? "",
        };
      })
      .filter((s) => s.id.length > 0);
  }, [card.sessions, t]);

  const handleRestore = async (sessionId: string) => {
    if (restoringId) return;
    setRestoringId(sessionId);
    try {
      const res = await api.restorePastSession(sessionId);
      appStoreActions.pushToast({
        type: "success",
        text: t("widgets.sessions.restoredToast", {
          title: res.title,
          count: res.messageCount,
        }),
      });
    } catch (e) {
      appStoreActions.pushToast({
        type: "error",
        text: String(e),
      });
    } finally {
      setRestoringId(null);
    }
  };

  return (
    <CollapsibleWidgetShell
      icon={<History className="w-3.5 h-3.5 text-violet-400" />}
      title={t("widgets.sessions.title")}
      badge={sessions.length}
      subtitle={query ? `"${query}"` : undefined}
    >
      <div className="p-2 space-y-1.5 max-h-[300px] overflow-y-auto">
        {sessions.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("widgets.sessions.empty")}
          </div>
        ) : (
          sessions.map((s) => {
            const preview = s.snippet || s.summary;
            const isRestoring = restoringId === s.id;
            return (
              <div
                key={s.id}
                className="rounded-lg px-3 py-2 bg-tint-subtle hover:bg-tint border border-line-subtle transition-colors flex items-start justify-between gap-3"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-[12.5px] font-medium text-slate-100 truncate max-w-[320px]">
                      {s.title}
                    </span>
                    <span className="text-[10px] font-mono px-1.5 py-0.2 rounded bg-tint text-slate-400 shrink-0">
                      {t("widgets.sessions.messageCount", {
                        count: s.messageCount,
                      })}
                    </span>
                    {s.archivedAt > 0 && (
                      <span className="text-[10.5px] text-slate-500 shrink-0">
                        {formatRelativeTime(s.archivedAt, locale)}
                      </span>
                    )}
                  </div>
                  {preview && (
                    <MarkdownBlock
                      content={preview}
                      density="quote"
                      tone="inherit"
                      className="mt-1 text-[11.5px] text-slate-400 leading-relaxed line-clamp-2"
                    />
                  )}
                </div>

                <button
                  type="button"
                  disabled={Boolean(restoringId)}
                  onClick={() => void handleRestore(s.id)}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-[11px] font-medium text-violet-200 bg-violet-500/16 hover:bg-violet-500/28 border border-violet-400/25 disabled:opacity-45 cursor-pointer transition-colors shrink-0 mt-0.5"
                >
                  {isRestoring ? (
                    <Loader2 className="w-3 h-3 animate-spin" />
                  ) : (
                    <RotateCcw className="w-3 h-3" />
                  )}
                  <span>{t("widgets.sessions.restoreBtn")}</span>
                </button>
              </div>
            );
          })
        )}
      </div>
    </CollapsibleWidgetShell>
  );
};
