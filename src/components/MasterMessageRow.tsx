import React, { useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowUpRight,
  Ban,
  Bell,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  CornerUpLeft,
  ExternalLink,
  GitPullRequest,
  Loader2,
  Minimize2,
  ShieldCheck,
  Sparkles,
  User,
  Users,
  XCircle,
} from "lucide-react";
import type {
  MasterBusyEvent,
  MasterMessage,
  MasterStreamEvent,
  MasterTraceEvent,
  Project,
  SkillDef,
  Task,
  TeamDetail,
} from "../types";
import { api } from "../lib/api";
import { useI18n } from "../i18n";
import {
  formatTaskProjectLabel,
  isTeamRunning,
  resolveMessageEntities,
} from "../store/appStore";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
import { InlineTaskCard } from "./InlineTaskCard";
import { TeamSummaryRow } from "./TeamSummaryRow";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { WidgetList, type WidgetContext } from "./widgets/WidgetRegistry";
import { MentionChip } from "./composer/MentionChip";
import { SkillIcon } from "./composer/SkillIcon";
import {
  mentionKey,
  parseUserMessageContent,
  reconcileMentionsWithRelatedIds,
  tokenizeUserMessageBody,
  type ComposerMention,
} from "./composer/mentionHelpers";
import {
  extractQuoteExcerpt,
  parseLeadingUserQuote,
  type ComposerQuote,
} from "./composer/messageQuote";
import { AttachmentGallery } from "./AttachmentStrip";
import {
  resolveMasterMessageTemplate,
  type SystemReportTone,
} from "./masterMessageTemplates";

const SYSTEM_REPORT_TONE_STYLES: Record<
  SystemReportTone,
  {
    avatar: string;
    label: string;
    border: string;
    icon: "error" | "attention" | "team" | "done" | "info";
  }
> = {
  error: {
    avatar: "bg-rose-500/18 border-rose-400/35 text-rose-300",
    label: "text-rose-300",
    border: "border-line-subtle border-l-2 border-l-rose-400/75 bg-elevated",
    icon: "error",
  },
  attention: {
    avatar: "bg-amber-500/18 border-amber-400/35 text-amber-300",
    label: "text-amber-300",
    border: "border-line-subtle border-l-2 border-l-amber-400/75 bg-elevated",
    icon: "attention",
  },
  team: {
    avatar: "bg-violet-500/18 border-violet-400/35 text-violet-300",
    label: "text-violet-300",
    border: "border-line-subtle border-l-2 border-l-violet-400/70 bg-card-header",
    icon: "team",
  },
  done: {
    avatar: "bg-emerald-500/18 border-emerald-400/35 text-emerald-300",
    label: "text-emerald-300",
    border: "border-line-subtle border-l-2 border-l-emerald-400/70 bg-card",
    icon: "done",
  },
  info: {
    avatar: "bg-emerald-500/18 border-emerald-400/30 text-emerald-300",
    label: "text-emerald-300",
    border: "border-line-subtle border-l-2 border-l-emerald-400/65 bg-card",
    icon: "info",
  },
};

function SystemToneIcon({
  kind,
}: {
  kind: "error" | "attention" | "team" | "done" | "info";
}) {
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

/* ============================================================================
 * Island 1: Pure Tailwind Memoized Templated Message Row
 * ============================================================================ */
interface MessageRowProps {
  msg: MasterMessage;
  projects: Project[];
  allTasks: Task[];
  allTeams: TeamDetail[];
  skills?: SkillDef[];
  taskMap: Map<string, Task>;
  teamMap: Map<string, TeamDetail>;
  widgetContext: WidgetContext;
  latestSingletonOwners?: Record<string, string>;
  latestEntityOwners?: Record<string, string>;
  highlighted?: boolean;
  onJumpToMessage?: (msgId: string) => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge?: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onQuoteMessage?: (quote: ComposerQuote) => void;
}

export const MasterMessageRow = React.memo<MessageRowProps>(
  ({
    msg,
    projects,
    allTasks,
    allTeams,
    skills = [],
    taskMap,
    teamMap,
    widgetContext,
    latestSingletonOwners,
    latestEntityOwners,
    highlighted = false,
    onJumpToMessage,
    onInspectTask,
    onOpenTeamBoard,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onQuickMerge,
    onArchiveTask,
    onQuoteTaskToMaster,
    onQuoteMessage,
  }) => {
    const { t, formatRelativeTime } = useI18n();
    const [proseExpanded, setProseExpanded] = useState(false);
    const [compactionExpanded, setCompactionExpanded] = useState(false);
    const bubbleRef = useRef<HTMLDivElement>(null);

    const triggerQuoteMessage = (sourceLabel: string, fallbackRawText: string) => {
      if (!onQuoteMessage) return;
      let chosen = "";
      if (typeof window !== "undefined") {
        const sel = window.getSelection();
        if (
          sel &&
          !sel.isCollapsed &&
          sel.anchorNode &&
          sel.focusNode &&
          bubbleRef.current?.contains(sel.anchorNode) &&
          bubbleRef.current?.contains(sel.focusNode)
        ) {
          chosen = sel.toString().trim();
          sel.removeAllRanges();
        }
      }
      const excerpt = extractQuoteExcerpt(chosen || fallbackRawText);
      if (!excerpt) return;
      onQuoteMessage({
        messageId: msg.id,
        sourceLabel,
        excerpt,
      });
    };

    const { teams: relatedTeams, tasks: relatedTasks } = useMemo(
      () =>
        msg.relatedTaskIds.length > 0
          ? resolveMessageEntities(msg.relatedTaskIds, taskMap, teamMap)
          : { teams: [], tasks: [] },
      [msg.relatedTaskIds, taskMap, teamMap]
    );

    const { liveTeams, supersededTeams, liveTasks, supersededTasks } = useMemo(() => {
      if (!latestEntityOwners) {
        return {
          liveTeams: relatedTeams,
          supersededTeams: [] as TeamDetail[],
          liveTasks: relatedTasks,
          supersededTasks: [] as Task[],
        };
      }
      const nextLiveTeams: TeamDetail[] = [];
      const nextSupersededTeams: TeamDetail[] = [];
      for (const detail of relatedTeams) {
        const owner = latestEntityOwners[`team:${detail.team.id}`];
        if (!owner || owner === msg.id) {
          nextLiveTeams.push(detail);
        } else {
          nextSupersededTeams.push(detail);
        }
      }
      const nextLiveTasks: Task[] = [];
      const nextSupersededTasks: Task[] = [];
      for (const task of relatedTasks) {
        const owner = latestEntityOwners[`task:${task.id}`];
        if (!owner || owner === msg.id) {
          nextLiveTasks.push(task);
        } else {
          nextSupersededTasks.push(task);
        }
      }
      return {
        liveTeams: nextLiveTeams,
        supersededTeams: nextSupersededTeams,
        liveTasks: nextLiveTasks,
        supersededTasks: nextSupersededTasks,
      };
    }, [latestEntityOwners, msg.id, relatedTeams, relatedTasks]);

    const handleOpenTeam = onOpenTeamBoard ?? widgetContext.onOpenTeamBoard;

    const template = useMemo(
      () =>
        msg.role === "user"
          ? null
          : resolveMasterMessageTemplate({ msg, relatedTeams, relatedTasks }),
      [msg, relatedTeams, relatedTasks]
    );

    const leadingUserQuote = useMemo(
      () =>
        msg.role === "user"
          ? parseLeadingUserQuote(msg.content)
          : { quote: null, rest: msg.content },
      [msg.role, msg.content]
    );

    const parsedUser = useMemo(() => {
      if (msg.role !== "user") return null;
      const context = { projects, teams: allTeams, tasks: allTasks };
      const parsed = parseUserMessageContent(leadingUserQuote.rest, context);
      if (msg.relatedTaskIds.length === 0 || parsed.mentions.length === 0) {
        return parsed;
      }
      return {
        ...parsed,
        mentions: reconcileMentionsWithRelatedIds(
          parsed.mentions,
          msg.relatedTaskIds,
          context
        ),
      };
    }, [
      msg.role,
      msg.relatedTaskIds,
      leadingUserQuote.rest,
      projects,
      allTeams,
      allTasks,
    ]);

    const matchedUserSkill = useMemo(() => {
      if (!parsedUser?.skillCmd) return null;
      const target = parsedUser.skillCmd.toLowerCase();
      return skills.find((s) => s.cmd.toLowerCase() === target) ?? null;
    }, [parsedUser?.skillCmd, skills]);

    const userBodySegments = useMemo(() => {
      if (!parsedUser?.body) return [];
      const context = { projects, teams: allTeams, tasks: allTasks };
      const segments = tokenizeUserMessageBody(parsedUser.body, context);
      if (msg.relatedTaskIds.length === 0) return segments;
      const inlineMentions = segments
        .filter((s) => s.kind === "mention")
        .map((s) => s.mention);
      if (inlineMentions.length === 0) return segments;
      const headerResolvedIds = new Set(
        (parsedUser.mentions ?? []).map((m) =>
          m.kind === "team" ? `team:${m.id}` : m.id
        )
      );
      const remainingIds = msg.relatedTaskIds.filter(
        (id) => !headerResolvedIds.has(id)
      );
      if (remainingIds.length === 0) return segments;
      const reconciled = reconcileMentionsWithRelatedIds(
        inlineMentions,
        remainingIds,
        context
      );
      if (reconciled === inlineMentions) return segments;
      let cursor = 0;
      return segments.map((seg) =>
        seg.kind === "mention"
          ? { ...seg, mention: reconciled[cursor++] ?? seg.mention }
          : seg
      );
    }, [
      parsedUser?.body,
      parsedUser?.mentions,
      msg.relatedTaskIds,
      projects,
      allTeams,
      allTasks,
    ]);

    // ------------------------------------------------------------------------
    // Template A: User Message Bubble (Skill Pill + Header Chips + Inline Chips)
    // ------------------------------------------------------------------------
    if (msg.role === "user") {
      const hasHeaderMentions = Boolean(
        parsedUser && parsedUser.mentions.length > 0
      );
      const hasInlineMentions = userBodySegments.some(
        (seg) => seg.kind === "mention"
      );

      const handleBubbleMentionClick = (mention: ComposerMention) => {
        if (mention.kind === "team" && teamMap.has(mention.id)) {
          handleOpenTeam(mention.id);
        } else if (mention.kind === "task" && taskMap.has(mention.id)) {
          onInspectTask(mention.id, "summary");
        }
      };

      const renderMentionChip = (mention: ComposerMention, key: string) => {
        const canInspect =
          (mention.kind === "team" && teamMap.has(mention.id)) ||
          (mention.kind === "task" && taskMap.has(mention.id));
        return (
          <MentionChip
            key={key}
            mention={mention}
            surface="bubble"
            onClick={canInspect ? handleBubbleMentionClick : undefined}
          />
        );
      };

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

      const renderUserBody = () => {
        if (!parsedUser?.body) return null;
        if (!hasInlineMentions) {
          return (
            <div className="whitespace-pre-wrap break-words">
              {parsedUser.body}
            </div>
          );
        }
        return (
          <div className="whitespace-pre-wrap break-words">
            {userBodySegments.map((seg, idx) =>
              seg.kind === "text" ? (
                <React.Fragment key={`t-${idx}`}>{seg.text}</React.Fragment>
              ) : (
                <span key={`m-${idx}`} className="inline-flex align-middle mx-0.5">
                  {renderMentionChip(
                    seg.mention,
                    `${mentionKey(seg.mention)}-${idx}`
                  )}
                </span>
              )
            )}
          </div>
        );
      };

      return (
        <div
          data-msg-id={msg.id}
          data-msg-template="user"
          className="cv-auto flex items-start justify-end gap-2.5"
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
              {leadingUserQuote.quote && (() => {
                const targetMsgId = msg.quotedMessageId?.trim() || "";
                const canJump = Boolean(targetMsgId && onJumpToMessage);
                return (
                  <div
                    role={canJump ? "button" : undefined}
                    tabIndex={canJump ? 0 : undefined}
                    onClick={
                      canJump
                        ? () => onJumpToMessage?.(targetMsgId)
                        : undefined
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
                      canJump
                        ? t("masterChat.jumpToQuotedMessage")
                        : undefined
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
                <div className="whitespace-pre-wrap break-words">
                  {leadingUserQuote.rest}
                </div>
              )}
              <AttachmentGallery attachments={msg.attachments} />
            </div>
            <div className="mt-1 flex items-center gap-2 pr-0.5">
              <span className="text-[10.5px] text-slate-500">
                {formatRelativeTime(msg.createdAt)}
              </span>
              {onQuoteMessage && (
                <button
                  type="button"
                  onMouseDown={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    triggerQuoteMessage(
                      t("masterChat.roleUser"),
                      leadingUserQuote.rest
                    );
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      triggerQuoteMessage(
                        t("masterChat.roleUser"),
                        leadingUserQuote.rest
                      );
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
          <div className="w-7 h-7 rounded-full bg-indigo-500/25 border border-indigo-400/35 flex items-center justify-center shrink-0 mt-0.5">
            <User className="w-3.5 h-3.5 text-indigo-200" />
          </div>
        </div>
      );
    }

    if (!template) return null;

    // ------------------------------------------------------------------------
    // Template B: Session Compaction Divider (Collapsible Compact Banner)
    // ------------------------------------------------------------------------
    if (template.kind === "compaction_divider" && template.compaction) {
      const { header, summary } = template.compaction;
      return (
        <div
          data-msg-id={msg.id}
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
                {formatRelativeTime(msg.createdAt)}
              </span>
              {summary && (
                <button
                  type="button"
                  onClick={() => setCompactionExpanded((v) => !v)}
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded text-[10.5px] text-indigo-300 hover:text-indigo-100 hover:bg-indigo-500/20 transition-colors cursor-pointer shrink-0"
                >
                  {compactionExpanded ? (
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
          {compactionExpanded && summary && (
            <div className="mt-2 mx-auto max-w-2xl rounded-xl border border-indigo-400/18 bg-card px-4 py-3">
              <MarkdownBlock content={summary} />
            </div>
          )}
        </div>
      );
    }

    // ------------------------------------------------------------------------
    // Template C: Cancelled Turn Compact Notice
    // ------------------------------------------------------------------------
    if (template.kind === "assistant_cancelled") {
      return (
        <div
          data-msg-id={msg.id}
          data-msg-template="assistant_cancelled"
          className="cv-auto flex items-center gap-2 pl-9 py-0.5 text-[11.5px] text-slate-400"
        >
          <span className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-tint-subtle border border-line-subtle">
            <Ban className="w-3 h-3 text-slate-400 shrink-0" />
            <span>
              {template.cleanText || t("masterChat.templates.assistantCancelled")}
            </span>
            <span className="text-[10.5px] text-slate-500">
              · {formatRelativeTime(msg.createdAt)}
            </span>
          </span>
        </div>
      );
    }

    const isSystem = template.kind === "system_report";
    const isError = template.kind === "assistant_error";
    const systemTone = template.reportTone ?? "info";
    const systemToneStyle = SYSTEM_REPORT_TONE_STYLES[systemTone];

    const headerLabel = isSystem
      ? systemTone === "error"
        ? t("masterChat.templates.reportError")
        : systemTone === "attention"
        ? t("masterChat.templates.reportAttention")
        : systemTone === "team"
        ? t("masterChat.templates.reportTeam")
        : systemTone === "done"
        ? t("masterChat.templates.reportDone")
        : t("masterChat.roleSystem")
      : isError
      ? t("masterChat.templates.assistantError")
      : t("masterChat.roleMaster");

    const dispatchBadge =
      template.kind === "assistant_dispatch"
        ? template.dispatchScope === "mixed"
          ? t("masterChat.templates.dispatchMixedBadge", {
              teams: relatedTeams.length,
              tasks: relatedTasks.length,
            })
          : template.dispatchScope === "team"
          ? t("masterChat.templates.dispatchTeamBadge", {
              count: relatedTeams.length,
            })
          : t("masterChat.templates.dispatchTasksBadge", {
              count: relatedTasks.length,
            })
        : null;

    const bubbleClass = isSystem
      ? `rounded-2xl px-4 py-3 border transition-shadow duration-300 ${systemToneStyle.border}${
          highlighted
            ? " ring-2 ring-indigo-400/75 shadow-[0_0_0_4px_rgba(99,102,241,0.18)]"
            : ""
        }`
      : isError
      ? `rounded-2xl rounded-tl-sm px-4 py-3 border border-rose-500/30 bg-rose-950/20 transition-shadow duration-300${
          highlighted
            ? " ring-2 ring-indigo-400/75 shadow-[0_0_0_4px_rgba(99,102,241,0.18)]"
            : ""
        }`
      : `rounded-2xl rounded-tl-sm px-4 py-3 border border-line-subtle bg-card-header transition-shadow duration-300${
          highlighted
            ? " ring-2 ring-indigo-400/75 shadow-[0_0_0_4px_rgba(99,102,241,0.18)]"
            : ""
        }`;

    return (
      <div
        data-msg-id={msg.id}
        data-msg-template={template.kind}
        className="group/msg cv-auto flex items-start gap-2.5"
      >
        <div
          className={`w-7 h-7 rounded-full flex items-center justify-center shrink-0 mt-0.5 border ${
            isSystem
              ? systemToneStyle.avatar
              : isError
              ? "bg-rose-500/18 border-rose-400/35"
              : "bg-indigo-500/18 border-indigo-400/30"
          }`}
        >
          {isSystem ? (
            <SystemToneIcon kind={systemToneStyle.icon} />
          ) : isError ? (
            <AlertTriangle className="w-3.5 h-3.5 text-rose-300" />
          ) : (
            <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
          )}
        </div>

        <div className="flex-1 min-w-0">
          <div className="flex items-center justify-between gap-2 mb-1 text-[11.5px]">
            <div className="flex items-center gap-2 min-w-0 flex-wrap">
              <span
                className={`font-medium ${
                  isSystem
                    ? systemToneStyle.label
                    : isError
                    ? "text-rose-300"
                    : "text-indigo-300"
                }`}
              >
                {headerLabel}
              </span>
              {dispatchBadge && (
                <span className="inline-flex items-center px-1.5 py-0.2 rounded-md text-[10.5px] font-medium bg-indigo-500/14 text-indigo-200 border border-indigo-400/25">
                  {dispatchBadge}
                </span>
              )}
              <span className="text-[10.5px] text-slate-500">
                {formatRelativeTime(msg.createdAt)}
              </span>
            </div>
            <div className="flex items-center gap-1 shrink-0 opacity-60 group-hover/msg:opacity-100 focus-within:opacity-100 transition-opacity">
              {onQuoteMessage && template.cleanText.trim().length > 0 && (
                <button
                  type="button"
                  onMouseDown={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    triggerQuoteMessage(headerLabel, template.cleanText);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      triggerQuoteMessage(headerLabel, template.cleanText);
                    }
                  }}
                  title={t("masterChat.quoteReplyTitle")}
                  className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[11px] text-slate-400 hover:text-slate-100 hover:bg-tint-strong transition-colors cursor-pointer"
                >
                  <CornerUpLeft className="w-3 h-3 shrink-0" />
                  <span>{t("masterChat.quoteReply")}</span>
                </button>
              )}
              <CopyButton text={template.cleanText} />
            </div>
          </div>

          <div ref={bubbleRef} className={bubbleClass}>
            {template.cleanText &&
              (template.collapsedCardProse ? (
                <div className="space-y-1.5">
                  {proseExpanded ? (
                    <MarkdownBlock content={template.cleanText} />
                  ) : (
                    template.collapsedCardProse.hasLead && (
                      <MarkdownBlock content={template.collapsedCardProse.lead} />
                    )
                  )}
                  <button
                    type="button"
                    onClick={() => setProseExpanded((v) => !v)}
                    className="inline-flex items-center gap-1 text-[11px] text-slate-400 hover:text-indigo-300 transition-colors cursor-pointer"
                  >
                    {proseExpanded ? (
                      <>
                        <ChevronUp className="w-3 h-3" />
                        <span>{t("masterChat.templates.collapseDetails")}</span>
                      </>
                    ) : (
                      <>
                        <ChevronDown className="w-3 h-3" />
                        <span>{t("masterChat.templates.expandDetails")}</span>
                      </>
                    )}
                  </button>
                </div>
              ) : (
                <MarkdownBlock content={template.cleanText} />
              ))}

            {template.renderableCards.length > 0 && (
              <WidgetList
                cards={template.renderableCards}
                ctx={widgetContext}
                messageId={msg.id}
                latestSingletonOwners={latestSingletonOwners}
                onJumpToMessage={onJumpToMessage}
              />
            )}

            {!template.hasTasksCard &&
              (relatedTeams.length > 0 || relatedTasks.length > 0) &&
              (isSystem ? (
                <div className="mt-2.5 pt-2 border-t border-line-subtle flex flex-wrap items-center gap-1.5">
                  {relatedTeams.map((detail) => {
                    const running = isTeamRunning(detail);
                    const totalAdd = detail.members.reduce(
                      (sum, m) => sum + (m.diffAdditions || 0),
                      0
                    );
                    const totalDel = detail.members.reduce(
                      (sum, m) => sum + (m.diffDeletions || 0),
                      0
                    );
                    const hasTeamDiff = totalAdd > 0 || totalDel > 0;
                    const dotColor =
                      detail.team.status === "paused"
                        ? "bg-amber-400"
                        : detail.team.status === "disbanded"
                        ? "bg-slate-500"
                        : running
                        ? "bg-violet-400 status-pulse"
                        : detail.team.status === "completed"
                        ? "bg-sky-400"
                        : "bg-emerald-400";
                    return (
                      <div
                        key={detail.team.id}
                        className="inline-flex items-center gap-1.5 pl-2 pr-1 py-0.5 rounded-lg bg-violet-500/[0.08] border border-violet-400/25 text-[11.5px] max-w-full"
                      >
                        <span
                          className={`w-1.5 h-1.5 rounded-full shrink-0 ${dotColor}`}
                        />
                        <Users className="w-3 h-3 text-violet-300 shrink-0" />
                        <button
                          type="button"
                          onClick={() => handleOpenTeam(detail.team.id)}
                          className="text-slate-100 hover:text-violet-200 truncate max-w-[240px] cursor-pointer"
                          title={detail.team.title}
                        >
                          {detail.team.title}
                        </button>
                        {hasTeamDiff && (
                          <button
                            type="button"
                            onClick={() => handleOpenTeam(detail.team.id)}
                            className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-tint hover:bg-tint-strong border border-line-subtle text-[10.5px] font-mono tabular-nums cursor-pointer shrink-0"
                          >
                            <span className="text-emerald-400">+{totalAdd}</span>
                            <span className="text-rose-400">-{totalDel}</span>
                          </button>
                        )}
                        {detail.team.status === "paused" &&
                          widgetContext.onResumeTeam && (
                            <button
                              type="button"
                              onClick={() =>
                                widgetContext.onResumeTeam?.(detail.team.id)
                              }
                              className="px-1.5 py-0.2 rounded bg-emerald-500/20 hover:bg-emerald-500/32 border border-emerald-400/30 text-[10.5px] font-medium text-emerald-100 cursor-pointer shrink-0"
                            >
                              {t("team.resume")}
                            </button>
                          )}
                        <button
                          type="button"
                          onClick={() => handleOpenTeam(detail.team.id)}
                          className="px-1.5 py-0.2 rounded bg-violet-500/22 hover:bg-violet-500/35 border border-violet-400/30 text-[10.5px] font-medium text-violet-100 cursor-pointer shrink-0"
                        >
                          {t("team.openBoard")}
                        </button>
                      </div>
                    );
                  })}

                  {relatedTasks.map((task) => {
                    const hasDiff =
                      task.diffFilesCount > 0 ||
                      task.diffAdditions > 0 ||
                      task.diffDeletions > 0;
                    const dotColor =
                      task.status === "error"
                        ? "bg-rose-400"
                        : task.status === "waiting_input"
                        ? "bg-amber-400"
                        : task.status === "running" || task.status === "queued"
                        ? "bg-sky-400"
                        : "bg-emerald-400";
                    return (
                      <div
                        key={task.id}
                        className="inline-flex items-center gap-1.5 pl-2 pr-1 py-0.5 rounded-lg bg-tint-subtle border border-line-subtle text-[11.5px] max-w-full"
                      >
                        <span
                          className={`w-1.5 h-1.5 rounded-full shrink-0 ${dotColor}`}
                        />
                        <button
                          type="button"
                          onClick={() => onInspectTask(task.id, "summary")}
                          className="text-slate-200 hover:text-indigo-200 truncate max-w-[220px] cursor-pointer"
                          title={`${formatTaskProjectLabel(task, t("common.generalWorkspace"))} · ${task.title}`}
                        >
                          {task.title}
                        </button>
                        {hasDiff && (
                          <button
                            type="button"
                            onClick={() => onInspectTask(task.id, "diff")}
                            className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-tint hover:bg-tint-strong border border-line-subtle text-[10.5px] font-mono tabular-nums cursor-pointer shrink-0"
                          >
                            <span className="text-emerald-400">+{task.diffAdditions}</span>
                            <span className="text-rose-400">-{task.diffDeletions}</span>
                          </button>
                        )}
                        {task.prUrl && (
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              void api.openExternalUrl(task.prUrl!);
                            }}
                            title={t("artifactDrawer.pr.openInBrowser")}
                            className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded bg-indigo-500/20 hover:bg-indigo-500/32 border border-indigo-400/35 text-[10.5px] font-medium text-indigo-200 cursor-pointer shrink-0"
                          >
                            <GitPullRequest className="w-2.5 h-2.5" />
                            <span>PR</span>
                            <ExternalLink className="w-2.5 h-2.5 opacity-80" />
                          </button>
                        )}
                        {task.status === "waiting_input" && (
                          <button
                            type="button"
                            onClick={() => onQuickApprove(task.id)}
                            className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded bg-amber-500/22 hover:bg-amber-500/32 border border-amber-400/30 text-[10.5px] font-medium text-amber-100 cursor-pointer shrink-0"
                          >
                            <ShieldCheck className="w-2.5 h-2.5" />
                            <span>{t("common.actions.quickApprove")}</span>
                          </button>
                        )}
                        {task.status === "error" && (
                          <button
                            type="button"
                            onClick={() => onResumeTask(task)}
                            className="px-1.5 py-0.2 rounded bg-sky-500/18 hover:bg-sky-500/28 text-[10px] text-sky-200 cursor-pointer shrink-0"
                          >
                            {t("common.actions.retry")}
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>
              ) : (
                <div className="mt-2.5 space-y-2">
                  {liveTeams.map((detail) => (
                    <TeamSummaryRow
                      key={detail.team.id}
                      detail={detail}
                      density="inline"
                      onOpenTeamBoard={handleOpenTeam}
                      onResumeTeam={widgetContext.onResumeTeam}
                      onDisbandTeam={widgetContext.onDisbandTeam}
                    />
                  ))}
                  {liveTasks.length > 0 && (
                    <div className="rounded-xl border border-line-subtle bg-tint-subtle divide-y divide-white/[0.05] overflow-hidden">
                      {liveTasks.map((task) => (
                        <InlineTaskCard
                          key={task.id}
                          task={task}
                          variant="row"
                          onInspectTask={onInspectTask}
                          onOpenTeamBoard={handleOpenTeam}
                          onStopTask={onStopTask}
                          onResumeTask={onResumeTask}
                          onQuickApprove={onQuickApprove}
                          onQuickMerge={onQuickMerge}
                          onArchiveTask={onArchiveTask}
                          onQuoteTaskToMaster={onQuoteTaskToMaster}
                        />
                      ))}
                    </div>
                  )}
                  {(supersededTeams.length > 0 || supersededTasks.length > 0) && (
                    <div className="flex flex-wrap items-center gap-1.5">
                      {supersededTeams.map((detail) => (
                        <button
                          key={detail.team.id}
                          type="button"
                          data-entity-superseded="true"
                          onClick={() => handleOpenTeam?.(detail.team.id)}
                          title={detail.team.title}
                          className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-tint-subtle hover:bg-tint border border-line-subtle text-[11.5px] text-slate-400 hover:text-indigo-200 transition-colors cursor-pointer max-w-full"
                        >
                          <Users className="w-3 h-3 text-violet-400/80 shrink-0" />
                          <span className="truncate max-w-[260px]">
                            {detail.team.title}
                          </span>
                          <ExternalLink className="w-2.5 h-2.5 opacity-60 shrink-0" />
                        </button>
                      ))}
                      {supersededTasks.map((task) => (
                        <button
                          key={task.id}
                          type="button"
                          data-entity-superseded="true"
                          onClick={() => onInspectTask(task.id, "summary")}
                          title={`${formatTaskProjectLabel(task, t("common.generalWorkspace"))} · ${task.title}`}
                          className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-tint-subtle hover:bg-tint border border-line-subtle text-[11.5px] text-slate-400 hover:text-indigo-200 transition-colors cursor-pointer max-w-full"
                        >
                          <span className="text-[10.5px] font-mono text-slate-500 shrink-0">
                            {formatTaskProjectLabel(
                              task,
                              t("common.generalWorkspace")
                            )}
                          </span>
                          <span className="text-slate-600 shrink-0">·</span>
                          <span className="truncate max-w-[260px]">
                            {task.title}
                          </span>
                          <ExternalLink className="w-2.5 h-2.5 opacity-60 shrink-0" />
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              ))}
          </div>
        </div>
      </div>
    );
  },
  (prev, next) => {
    if (prev.msg !== next.msg || prev.highlighted !== next.highlighted) {
      return false;
    }
    if (prev.msg.role === "user") {
      const mayContainRef =
        prev.msg.relatedTaskIds.length > 0 ||
        prev.msg.content.includes("@") ||
        prev.msg.content.includes("/") ||
        prev.msg.content.includes("「") ||
        prev.msg.content.includes("《") ||
        prev.msg.content.includes('"');
      if (!mayContainRef) return true;
      return (
        prev.projects === next.projects &&
        prev.allTeams === next.allTeams &&
        prev.allTasks === next.allTasks &&
        prev.skills === next.skills
      );
    }
    if (
      ((prev.msg.uiCards?.length ?? 0) > 0 ||
        prev.msg.content.toLowerCase().includes("<ui_cards>")) &&
      (prev.widgetContext !== next.widgetContext ||
        prev.latestSingletonOwners !== next.latestSingletonOwners)
    ) {
      return false;
    }
    if (prev.msg.relatedTaskIds.length === 0) return true;
    const msgId = prev.msg.id;
    return prev.msg.relatedTaskIds.every((id) => {
      if (id.startsWith("team:")) {
        const teamId = id.slice(5);
        const key = `team:${teamId}`;
        const prevIsOwner =
          !prev.latestEntityOwners ||
          !prev.latestEntityOwners[key] ||
          prev.latestEntityOwners[key] === msgId;
        const nextIsOwner =
          !next.latestEntityOwners ||
          !next.latestEntityOwners[key] ||
          next.latestEntityOwners[key] === msgId;
        if (prevIsOwner !== nextIsOwner) return false;
        const prevTeam = prev.teamMap.get(teamId);
        const nextTeam = next.teamMap.get(teamId);
        if (!nextIsOwner) {
          return prevTeam?.team.title === nextTeam?.team.title;
        }
        return prevTeam === nextTeam;
      }
      const prevTask = prev.taskMap.get(id);
      const nextTask = next.taskMap.get(id);
      const teamId = prevTask?.teamId ?? nextTask?.teamId;
      if (teamId) {
        const key = `team:${teamId}`;
        const prevIsOwner =
          !prev.latestEntityOwners ||
          !prev.latestEntityOwners[key] ||
          prev.latestEntityOwners[key] === msgId;
        const nextIsOwner =
          !next.latestEntityOwners ||
          !next.latestEntityOwners[key] ||
          next.latestEntityOwners[key] === msgId;
        if (prevIsOwner !== nextIsOwner) return false;
        const prevTeam = prev.teamMap.get(teamId);
        const nextTeam = next.teamMap.get(teamId);
        if (!nextIsOwner) {
          return prevTeam?.team.title === nextTeam?.team.title;
        }
        return prevTeam === nextTeam;
      }
      const key = `task:${id}`;
      const prevIsOwner =
        !prev.latestEntityOwners ||
        !prev.latestEntityOwners[key] ||
        prev.latestEntityOwners[key] === msgId;
      const nextIsOwner =
        !next.latestEntityOwners ||
        !next.latestEntityOwners[key] ||
        next.latestEntityOwners[key] === msgId;
      if (prevIsOwner !== nextIsOwner) return false;
      if (!nextIsOwner) {
        return (
          prevTask?.title === nextTask?.title &&
          prevTask?.projectName === nextTask?.projectName
        );
      }
      return prevTask === nextTask;
    });
  }
);

/* ============================================================================
 * Island 2: Live Streaming + Trace + Loading Section
 * ============================================================================ */
export const MasterLiveSection = React.memo<{
  isWorking: boolean;
  busy: MasterBusyEvent;
  stream: MasterStreamEvent;
  trace: MasterTraceEvent;
}>(({ isWorking, busy, stream, trace }) => {
  const { t } = useI18n();
  if (!isWorking && !stream.active && !trace.active) return null;

  const isSystemStream = stream.role === "system_event";

  return (
    <div className="space-y-3">
      {trace.active && trace.steps.length > 0 && (
        <div className="pl-9">
          <div className="inline-flex flex-wrap items-center gap-1.5 px-3 py-1.5 rounded-xl bg-indigo-500/[0.07] border border-indigo-400/20 text-[11.5px]">
            {trace.steps.map((step, i) => (
              <React.Fragment key={step.id}>
                {i > 0 && <span className="text-slate-600">→</span>}
                <span
                  className={`inline-flex items-center gap-1 ${
                    step.status === "error"
                      ? "text-rose-300"
                      : step.status === "running"
                      ? "text-indigo-200 font-medium"
                      : "text-emerald-300/90"
                  }`}
                >
                  {step.status === "running" && (
                    <Loader2 className="w-3 h-3 animate-spin text-indigo-300" />
                  )}
                  {step.status === "done" && (
                    <CheckCircle2 className="w-3 h-3 text-emerald-400" />
                  )}
                  {step.status === "error" && (
                    <XCircle className="w-3 h-3 text-rose-400" />
                  )}
                  <span>{step.title}</span>
                </span>
              </React.Fragment>
            ))}
          </div>
        </div>
      )}

      {stream.active && stream.text ? (
        <div className="flex items-start gap-2.5">
          <div
            className={`w-7 h-7 rounded-full flex items-center justify-center shrink-0 mt-0.5 border ${
              isSystemStream
                ? "bg-emerald-500/18 border-emerald-400/30"
                : "bg-indigo-500/18 border-indigo-400/30"
            }`}
          >
            {isSystemStream ? (
              <Bell className="w-3.5 h-3.5 text-emerald-300" />
            ) : (
              <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
            )}
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2 mb-1 text-[11.5px]">
              <span
                className={`font-medium ${
                  isSystemStream ? "text-emerald-300" : "text-indigo-300"
                }`}
              >
                {isSystemStream
                  ? t("masterChat.roleSystem")
                  : t("masterChat.roleMaster")}
              </span>
              <span className="text-[10.5px] text-slate-500">
                {t("masterChat.streaming")}
              </span>
            </div>
            <div
              className={`rounded-2xl px-4 py-3 border ${
                isSystemStream
                  ? "border-line-subtle border-l-2 border-l-emerald-400/65 bg-card"
                  : "rounded-tl-sm border-indigo-400/25 bg-card-header"
              }`}
            >
              <MarkdownBlock content={stream.text} isStreaming />
            </div>
            <div className="mt-1 h-[22px]" />
          </div>
        </div>
      ) : isWorking ? (
        <div className="flex items-start gap-2.5">
          <div className="w-7 h-7 rounded-full bg-indigo-500/18 border border-indigo-400/30 flex items-center justify-center shrink-0 mt-0.5">
            <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2 mb-1 text-[11.5px] text-indigo-300">
              <span>{busy.statusText || t("masterChat.thinkingDefault")}</span>
            </div>
            <div className="inline-flex items-center gap-1.5 rounded-2xl rounded-tl-sm px-4 py-3 border border-line-subtle bg-card-header">
              <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-400" />
              <span className="text-[12.5px] text-slate-400">
                {t("masterChat.processing")}
              </span>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
});
