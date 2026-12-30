import React, { useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ChevronDown,
  ChevronUp,
  CornerUpLeft,
  Sparkles,
} from "lucide-react";
import type { Task, TeamDetail } from "../types";
import { useI18n } from "../i18n";
import { resolveMessageEntities } from "../store/appStore";
import { MarkdownBlock, type MarkdownInlineMentionConfig } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { WidgetList } from "./widgets/WidgetRegistry";
import { MentionChip } from "./composer/MentionChip";
import {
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
import {
  resolveMasterMessageTemplate,
  resolveSystemReportHeaderKey,
} from "./masterMessageTemplates";
import { MasterUserBubble } from "./master-chat/MasterUserBubble";
import { MasterRelatedEntities } from "./master-chat/MasterRelatedEntities";
import { MasterLiveSection } from "./master-chat/MasterLiveSection";
import {
  CancelledTurnNoticeRow,
  CompactionDividerRow,
  SystemToneIcon,
} from "./master-chat/MasterSystemNotices";
import { SYSTEM_REPORT_TONE_STYLES } from "./master-chat/systemReportStyles";
import {
  areMasterMessageRowPropsEqual,
  type MessageRowComparableProps,
} from "./master-chat/messageRowComparison";

export { MasterLiveSection };

interface MessageRowProps extends MessageRowComparableProps {
  onJumpToMessage?: (msgId: string) => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge?: (taskId: string) => void;
  onArchiveTask: (taskId: string, force?: boolean) => void;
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
      onQuoteMessage({ messageId: msg.id, sourceLabel, excerpt });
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
        if (!owner || owner === msg.id) nextLiveTeams.push(detail);
        else nextSupersededTeams.push(detail);
      }
      const nextLiveTasks: Task[] = [];
      const nextSupersededTasks: Task[] = [];
      for (const task of relatedTasks) {
        const owner = latestEntityOwners[`task:${task.id}`];
        if (!owner || owner === msg.id) nextLiveTasks.push(task);
        else nextSupersededTasks.push(task);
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

    const {
      visibleRelatedTeams,
      visibleRelatedTasks,
      visibleLiveTeams,
      visibleSupersededTeams,
      visibleLiveTasks,
      visibleSupersededTasks,
    } = useMemo(() => {
      const covered = template?.scopedTasksCardIds;
      if (!covered || covered.size === 0) {
        return {
          visibleRelatedTeams: relatedTeams,
          visibleRelatedTasks: relatedTasks,
          visibleLiveTeams: liveTeams,
          visibleSupersededTeams: supersededTeams,
          visibleLiveTasks: liveTasks,
          visibleSupersededTasks: supersededTasks,
        };
      }
      const keepTeam = (d: TeamDetail) =>
        !covered.has(d.team.id) && !covered.has(`team:${d.team.id}`);
      const keepTask = (t: Task) => !covered.has(t.id);
      return {
        visibleRelatedTeams: relatedTeams.filter(keepTeam),
        visibleRelatedTasks: relatedTasks.filter(keepTask),
        visibleLiveTeams: liveTeams.filter(keepTeam),
        visibleSupersededTeams: supersededTeams.filter(keepTeam),
        visibleLiveTasks: liveTasks.filter(keepTask),
        visibleSupersededTasks: supersededTasks.filter(keepTask),
      };
    }, [
      template,
      relatedTeams,
      relatedTasks,
      liveTeams,
      supersededTeams,
      liveTasks,
      supersededTasks,
    ]);

    const leadingUserQuote = useMemo(
      () =>
        msg.role === "user"
          ? parseLeadingUserQuote(msg.content)
          : { quote: null, rest: msg.content },
      [msg.role, msg.content]
    );

    const mentionLookupContext = useMemo(
      () => ({ projects, teams: allTeams, tasks: allTasks }),
      [projects, allTeams, allTasks]
    );

    const parsedUser = useMemo(() => {
      if (msg.role !== "user") return null;
      const parsed = parseUserMessageContent(
        leadingUserQuote.rest,
        mentionLookupContext
      );
      if (msg.relatedTaskIds.length === 0 || parsed.mentions.length === 0) {
        return parsed;
      }
      return {
        ...parsed,
        mentions: reconcileMentionsWithRelatedIds(
          parsed.mentions,
          msg.relatedTaskIds,
          mentionLookupContext
        ),
      };
    }, [
      msg.role,
      msg.relatedTaskIds,
      leadingUserQuote.rest,
      mentionLookupContext,
    ]);

    const matchedUserSkill = useMemo(() => {
      if (!parsedUser?.skillCmd) return null;
      const target = parsedUser.skillCmd.toLowerCase();
      return skills.find((s) => s.cmd.toLowerCase() === target) ?? null;
    }, [parsedUser?.skillCmd, skills]);

    const hasInlineMentions = useMemo(() => {
      if (msg.role !== "user" || !parsedUser?.body) return false;
      return tokenizeUserMessageBody(parsedUser.body, mentionLookupContext).some(
        (seg) => seg.kind === "mention"
      );
    }, [msg.role, parsedUser?.body, mentionLookupContext]);

    const renderMentionChip = React.useCallback(
      (mention: ComposerMention, key: string) => {
        const canInspect =
          (mention.kind === "team" && teamMap.has(mention.id)) ||
          (mention.kind === "task" && taskMap.has(mention.id));
        const handleClick = canInspect
          ? (m: ComposerMention) => {
              if (m.kind === "team" && teamMap.has(m.id)) {
                handleOpenTeam(m.id);
              } else if (m.kind === "task" && taskMap.has(m.id)) {
                onInspectTask(m.id, "timeline");
              }
            }
          : undefined;
        return (
          <MentionChip
            key={key}
            mention={mention}
            surface="bubble"
            onClick={handleClick}
          />
        );
      },
      [teamMap, taskMap, handleOpenTeam, onInspectTask]
    );

    const inlineMentionsConfig = useMemo<MarkdownInlineMentionConfig | undefined>(
      () =>
        hasInlineMentions
          ? {
              context: mentionLookupContext,
              relatedTaskIds: msg.relatedTaskIds,
              headerMentions: parsedUser?.mentions,
              renderMention: renderMentionChip,
            }
          : undefined,
      [
        hasInlineMentions,
        mentionLookupContext,
        msg.relatedTaskIds,
        parsedUser?.mentions,
        renderMentionChip,
      ]
    );

    if (msg.role === "user") {
      return (
        <MasterUserBubble
          msg={msg}
          highlighted={highlighted}
          bubbleRef={bubbleRef}
          leadingUserQuote={leadingUserQuote}
          parsedUser={parsedUser}
          matchedUserSkill={matchedUserSkill}
          hasInlineMentions={hasInlineMentions}
          inlineMentionsConfig={inlineMentionsConfig}
          renderMentionChip={renderMentionChip}
          onJumpToMessage={onJumpToMessage}
          onQuoteMessage={
            onQuoteMessage
              ? () =>
                  triggerQuoteMessage(
                    t("masterChat.roleUser"),
                    leadingUserQuote.rest
                  )
              : undefined
          }
        />
      );
    }

    if (!template) return null;

    if (template.kind === "compaction_divider" && template.compaction) {
      return (
        <CompactionDividerRow
          msgId={msg.id}
          createdAt={msg.createdAt}
          header={template.compaction.header}
          summary={template.compaction.summary}
        />
      );
    }

    if (template.kind === "assistant_cancelled") {
      return (
        <CancelledTurnNoticeRow
          msgId={msg.id}
          createdAt={msg.createdAt}
          cleanText={template.cleanText}
        />
      );
    }

    const isSystem = template.kind === "system_report";
    const isError = template.kind === "assistant_error";
    const systemTone = template.reportTone ?? "info";
    const systemToneStyle = SYSTEM_REPORT_TONE_STYLES[systemTone];

    const headerLabel = isSystem
      ? t(
          resolveSystemReportHeaderKey(
            systemTone,
            template.reportSource ?? "task"
          )
        )
      : isError
      ? t("masterChat.templates.assistantError")
      : t("masterChat.roleMaster");

    const dispatchBadge =
      template.kind === "assistant_dispatch"
        ? template.dispatchScope === "mixed"
          ? t("masterChat.templates.dispatchMixedBadge", {
              teams: visibleRelatedTeams.length,
              tasks: visibleRelatedTasks.length,
            })
          : template.dispatchScope === "team"
          ? t("masterChat.templates.dispatchTeamBadge", {
              count: visibleRelatedTeams.length,
            })
          : t("masterChat.templates.dispatchTasksBadge", {
              count: visibleRelatedTasks.length,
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

            {!template.hasUnscopedTasksCard &&
              (visibleRelatedTeams.length > 0 ||
                visibleRelatedTasks.length > 0) && (
                <MasterRelatedEntities
                  isSystem={isSystem}
                  relatedTeams={visibleRelatedTeams}
                  relatedTasks={visibleRelatedTasks}
                  liveTeams={visibleLiveTeams}
                  supersededTeams={visibleSupersededTeams}
                  liveTasks={visibleLiveTasks}
                  supersededTasks={visibleSupersededTasks}
                  onOpenTeam={handleOpenTeam}
                  onResumeTeam={widgetContext.onResumeTeam}
                  onRestoreTeam={widgetContext.onRestoreTeam}
                  onDisbandTeam={widgetContext.onDisbandTeam}
                  onInspectTask={onInspectTask}
                  onStopTask={onStopTask}
                  onResumeTask={onResumeTask}
                  onQuickApprove={onQuickApprove}
                  onQuickMerge={onQuickMerge}
                  onRunTaskVerification={widgetContext.onRunTaskVerification}
                  onArchiveTask={onArchiveTask}
                  onUnarchiveTask={widgetContext.onUnarchiveTask}
                  onQuoteTaskToMaster={onQuoteTaskToMaster}
                  onQuoteTeamToMaster={widgetContext.onQuoteTeamToMaster}
                />
              )}
          </div>
        </div>
      </div>
    );
  },
  areMasterMessageRowPropsEqual
);
