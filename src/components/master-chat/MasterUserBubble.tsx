import React from "react";
import { ArrowUpRight, CornerUpLeft, User } from "lucide-react";
import type { MasterMessage, SkillDef } from "../../types";
import { useI18n } from "../../i18n";
import { MarkdownBlock, type MarkdownInlineMentionConfig } from "../MarkdownBlock";
import { CollapsibleMarkdown } from "../CollapsibleMarkdown";
import { CopyButton } from "../CopyButton";
import { SkillIcon } from "../composer/SkillIcon";
import {
  mentionKey,
  type ComposerMention,
  type ParsedUserMessage,
} from "../composer/mentionHelpers";
import type { ParsedUserQuote } from "../composer/messageQuote";
import { AttachmentGallery } from "../AttachmentStrip";

interface MasterUserBubbleProps {
  msg: MasterMessage;
  highlighted: boolean;
  bubbleRef: React.RefObject<HTMLDivElement | null>;
  leadingUserQuote: { quote: ParsedUserQuote | null; rest: string };
  parsedUser: ParsedUserMessage | null;
  matchedUserSkill: SkillDef | null;
  hasInlineMentions: boolean;
  inlineMentionsConfig?: MarkdownInlineMentionConfig;
  renderMentionChip: (mention: ComposerMention, key: string) => React.ReactNode;
  onJumpToMessage?: (msgId: string) => void;
  onQuoteMessage?: () => void;
}

export const MasterUserBubble: React.FC<MasterUserBubbleProps> = ({
  msg,
  highlighted,
  bubbleRef,
  leadingUserQuote,
  parsedUser,
  matchedUserSkill,
  hasInlineMentions,
  inlineMentionsConfig,
  renderMentionChip,
  onJumpToMessage,
  onQuoteMessage,
}) => {
  const { t, formatRelativeTime } = useI18n();
  const hasHeaderMentions = Boolean(
    parsedUser && parsedUser.mentions.length > 0
  );

  const renderSkillBadge = (cmd: string) => (
    <span
      title={
        matchedUserSkill
          ? `${matchedUserSkill.cmd} · ${matchedUserSkill.label}`
          : cmd
      }
      className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-lg border font-mono text-[11.5px] font-semibold leading-tight align-middle user-skill-badge"
    >
      {matchedUserSkill && (
        <SkillIcon icon={matchedUserSkill.icon} className="w-3 h-3 opacity-90" />
      )}
      <span>{cmd}</span>
    </span>
  );

  const renderUserMarkdown = (text: string) => {
    if (!text) return null;
    return (
      <CollapsibleMarkdown
        content={text}
        tone="user-bubble"
        preserveLineBreaks
        inlineMentions={inlineMentionsConfig}
        className="leading-[1.65]"
      />
    );
  };

  const renderUserBody = () => {
    if (!parsedUser?.body) return null;
    return renderUserMarkdown(parsedUser.body);
  };

  return (
    <div
      data-msg-id={msg.id}
      data-msg-template="user"
      className="group/msg cv-auto flex items-start justify-end gap-2.5"
    >
      <div className="flex flex-col items-end max-w-[82%] min-w-0">
        <div
          ref={bubbleRef}
          className={`rounded-2xl rounded-tr-sm px-4 py-2.5 text-[13.5px] leading-[1.65] border user-bubble-surface break-words transition-shadow duration-300 ${
            highlighted
              ? "ring-2 ring-indigo-400/80 shadow-[0_0_0_4px_rgba(99,102,241,0.22)]"
              : ""
          }`}
        >
          {leadingUserQuote.quote &&
            (() => {
              const targetMsgId = msg.quotedMessageId?.trim() || "";
              const canJump = Boolean(targetMsgId && onJumpToMessage);
              return (
                <div
                  role={canJump ? "button" : undefined}
                  tabIndex={canJump ? 0 : undefined}
                  onClick={
                    canJump ? () => onJumpToMessage?.(targetMsgId) : undefined
                  }
                  onKeyDown={
                    canJump
                      ? (e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            onJumpToMessage?.(targetMsgId);
                          }
                        }
                      : undefined
                  }
                  title={
                    canJump ? t("masterChat.jumpToQuotedMessage") : undefined
                  }
                  className={`group/quote relative mb-2 pl-3 pr-2.5 py-1.5 rounded-lg user-quote-block text-[12px] leading-[1.5] overflow-hidden ${
                    canJump
                      ? "cursor-pointer hover:brightness-110 transition-all"
                      : ""
                  }`}
                >
                  <span
                    aria-hidden="true"
                    className="absolute left-0 top-0 bottom-0 w-[3px] user-quote-accent"
                  />
                  {leadingUserQuote.quote.sourceLabel && (
                    <div className="flex items-center justify-between gap-1.5 text-[10.5px] font-medium user-quote-label mb-0.5">
                      <span className="truncate">
                        {leadingUserQuote.quote.sourceLabel}
                      </span>
                      {canJump && (
                        <ArrowUpRight className="w-3 h-3 shrink-0 opacity-65 group-hover/quote:opacity-100 transition-opacity" />
                      )}
                    </div>
                  )}
                  <MarkdownBlock
                    content={leadingUserQuote.quote.excerpt}
                    density="quote"
                    className="line-clamp-3"
                  />
                </div>
              );
            })()}
          {hasHeaderMentions && parsedUser ? (
            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5 flex-wrap">
                {parsedUser.skillCmd && renderSkillBadge(parsedUser.skillCmd)}
                {parsedUser.mentions.map((mention) =>
                  renderMentionChip(mention, mentionKey(mention))
                )}
              </div>
              {renderUserBody()}
            </div>
          ) : parsedUser?.skillCmd ? (
            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5 flex-wrap">
                {renderSkillBadge(parsedUser.skillCmd)}
                {matchedUserSkill && (
                  <span className="text-[11px] user-bubble-muted">
                    {matchedUserSkill.label}
                  </span>
                )}
              </div>
              {renderUserBody()}
            </div>
          ) : hasInlineMentions ? (
            renderUserBody()
          ) : (
            renderUserMarkdown(leadingUserQuote.rest)
          )}
          <AttachmentGallery attachments={msg.attachments} />
        </div>
        <div className="mt-1 flex items-center gap-2 pr-0.5">
          <span className="text-[10.5px] text-slate-500">
            {formatRelativeTime(msg.createdAt)}
          </span>
          <div className="inline-flex items-center gap-1 opacity-0 group-hover/msg:opacity-100 focus-within:opacity-100 transition-opacity">
            {onQuoteMessage && (
              <button
                type="button"
                onMouseDown={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  onQuoteMessage();
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    onQuoteMessage();
                  }
                }}
                title={t("masterChat.quoteReplyTitle")}
                className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[11px] text-slate-400 hover:text-slate-100 hover:bg-tint-strong transition-colors cursor-pointer"
              >
                <CornerUpLeft className="w-3 h-3 shrink-0" />
                <span>{t("masterChat.quoteReply")}</span>
              </button>
            )}
            <CopyButton text={leadingUserQuote.rest} />
          </div>
        </div>
      </div>
      <div className="w-7 h-7 rounded-full bg-indigo-500/25 border border-indigo-400/35 flex items-center justify-center shrink-0 mt-0.5">
        <User className="w-3.5 h-3.5 text-indigo-200" />
      </div>
    </div>
  );
};
