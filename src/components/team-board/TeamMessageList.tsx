import React, { useState } from "react";
import {
  ArrowDown,
  Award,
  ChevronDown,
  ChevronRight,
  MessageSquare,
} from "lucide-react";
import type { TeamMessage } from "../../types";
import { MarkdownBlock } from "../MarkdownBlock";
import { AttachmentGallery } from "../AttachmentStrip";
import { useI18n } from "../../i18n";

interface TeamMessageListProps {
  messages: TeamMessage[];
  scrollContainerRef: React.Ref<HTMLDivElement>;
  contentContainerRef: React.Ref<HTMLDivElement>;
  onScroll: () => void;
  showScrollToBottom: boolean;
  onScrollToBottom: () => void;
}

export const TeamMessageList: React.FC<TeamMessageListProps> = ({
  messages,
  scrollContainerRef,
  contentContainerRef,
  onScroll,
  showScrollToBottom,
  onScrollToBottom,
}) => {
  const { t, formatRelativeTime } = useI18n();
  const [expandedArtifacts, setExpandedArtifacts] = useState<
    Record<number, boolean>
  >({});

  return (
    <div className="relative flex-1 min-h-0 flex flex-col">
      <div
        ref={scrollContainerRef}
        onScroll={onScroll}
        className="flex-1 overflow-y-auto px-4 py-3 scroll-stable no-scroll-anchor"
      >
        <div ref={contentContainerRef} className="space-y-2.5">
          <div className="flex items-center gap-1.5 text-[11px] text-slate-500">
            <MessageSquare className="w-3 h-3" />
            <span>
              {t("team.boardTitle")} ({messages.length})
            </span>
          </div>

          {messages.length === 0 ? (
            <p className="text-[12px] text-slate-500 py-8 text-center">
              {t("team.noMessages")}
            </p>
          ) : (
            messages.map((msg) => {
              const isSystem = msg.senderName === "system";
              const isUser = msg.senderName === "user";
              const isMaster = msg.senderName === "master";
              const artOpen = Boolean(expandedArtifacts[msg.seq]);

              return (
                <div
                  key={msg.seq}
                  className={`rounded-xl px-3 py-2 border ${
                    msg.isConclusion
                      ? "bg-emerald-500/10 border-emerald-400/35"
                      : isSystem
                      ? "bg-tint-subtle border-line-subtle text-slate-400"
                      : isUser
                      ? "bg-indigo-500/12 border-indigo-400/30"
                      : "bg-card-header border-line"
                  }`}
                >
                  <div className="flex items-center justify-between gap-2 mb-1 text-[11px]">
                    <div className="flex items-center gap-1.5 flex-wrap">
                      <span className="font-mono text-[10px] text-slate-500">
                        #{msg.seq}
                      </span>
                      <span
                        className={`font-semibold ${
                          isSystem
                            ? "text-slate-400"
                            : isUser
                            ? "text-indigo-200"
                            : isMaster
                            ? "text-violet-300"
                            : "text-emerald-300 font-mono"
                        }`}
                      >
                        {isSystem || isUser || isMaster
                          ? msg.senderName
                          : `@${msg.senderName}`}
                      </span>
                      {msg.isConclusion && (
                        <span
                          data-testid="team-message-conclusion-badge"
                          className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded-full bg-emerald-500/20 border border-emerald-400/35 text-emerald-200 text-[10px] font-medium"
                        >
                          <Award className="w-2.5 h-2.5" />
                          {t("team.conclusion.badgeExplicit")}
                        </span>
                      )}
                      {msg.mentions.length > 0 && (
                        <span className="text-[10.5px] text-slate-500">
                          → {msg.mentions.map((m) => `@${m}`).join(" ")}
                        </span>
                      )}
                    </div>
                    <span className="text-[10.5px] text-slate-500 shrink-0">
                      {formatRelativeTime(msg.createdAt)}
                    </span>
                  </div>

                  <div className="text-[12.5px] text-slate-200 overflow-x-auto">
                    <MarkdownBlock content={msg.content} />
                  </div>
                  <AttachmentGallery attachments={msg.attachments} />

                  {msg.artifactSummary && (
                    <div className="mt-2">
                      <button
                        type="button"
                        onClick={() =>
                          setExpandedArtifacts((prev) => ({
                            ...prev,
                            [msg.seq]: !prev[msg.seq],
                          }))
                        }
                        className="inline-flex items-center gap-1 text-[11px] text-indigo-300 hover:text-indigo-200 cursor-pointer"
                      >
                        {artOpen ? (
                          <ChevronDown className="w-3 h-3" />
                        ) : (
                          <ChevronRight className="w-3 h-3" />
                        )}
                        <span>{t("team.artifactToggle")}</span>
                      </button>
                      {artOpen && (
                        <pre className="mt-1.5 rounded-lg bg-field border border-line-subtle p-2.5 text-[11px] font-mono text-slate-300 max-h-56 overflow-y-auto whitespace-pre-wrap break-all">
                          {msg.artifactSummary}
                        </pre>
                      )}
                    </div>
                  )}
                </div>
              );
            })
          )}
        </div>
      </div>
      {showScrollToBottom && (
        <button
          type="button"
          onClick={onScrollToBottom}
          className="absolute bottom-3 right-5 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-elevated text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-slate-100 transition-colors cursor-pointer"
        >
          <ArrowDown className="w-3 h-3" />
          {t("masterChat.latestMessages")}
        </button>
      )}
    </div>
  );
};
