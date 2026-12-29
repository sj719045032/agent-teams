import React from "react";
import { ArrowUpRight, CornerUpLeft, X } from "lucide-react";
import { useI18n } from "../../i18n";
import { MarkdownBlock } from "../MarkdownBlock";
import type { ComposerQuote } from "./messageQuote";

interface ComposerQuoteBannerProps {
  quote: ComposerQuote;
  onJumpToMessage?: (msgId: string) => void;
  onClear: () => void;
}

export const ComposerQuoteBanner: React.FC<ComposerQuoteBannerProps> = ({
  quote,
  onJumpToMessage,
  onClear,
}) => {
  const { t } = useI18n();

  return (
    <div className="px-3 pt-2.5">
      <div
        role={onJumpToMessage ? "button" : undefined}
        tabIndex={onJumpToMessage ? 0 : undefined}
        onClick={
          onJumpToMessage ? () => onJumpToMessage(quote.messageId) : undefined
        }
        onKeyDown={
          onJumpToMessage
            ? (e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  onJumpToMessage(quote.messageId);
                }
              }
            : undefined
        }
        title={
          onJumpToMessage ? t("masterChat.jumpToQuotedMessage") : undefined
        }
        className={`group/quote-bar relative flex items-start justify-between gap-2 pl-3.5 pr-2 py-1.5 rounded-xl bg-indigo-500/[0.08] border border-indigo-400/20 overflow-hidden ${
          onJumpToMessage
            ? "cursor-pointer hover:bg-indigo-500/[0.12] transition-colors"
            : ""
        }`}
      >
        <span
          aria-hidden="true"
          className="absolute left-0 top-0 bottom-0 w-[3px] bg-indigo-400/85"
        />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5 text-[10.5px] font-medium text-indigo-300 mb-0.5">
            <CornerUpLeft className="w-3 h-3 shrink-0" />
            <span className="truncate">
              {t("masterChat.quoteReplyStripLabel", {
                source: quote.sourceLabel,
              })}
            </span>
            {onJumpToMessage && (
              <ArrowUpRight className="w-3 h-3 shrink-0 opacity-60 group-hover/quote-bar:opacity-100 transition-opacity" />
            )}
          </div>
          <MarkdownBlock
            content={quote.excerpt}
            density="quote"
            className="text-[11.5px] leading-[1.55] text-slate-300 line-clamp-2"
          />
        </div>
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            onClear();
          }}
          title={t("masterChat.clearQuoteTitle")}
          className="p-0.5 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint transition-colors cursor-pointer shrink-0 mt-0.5"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      </div>
    </div>
  );
};
