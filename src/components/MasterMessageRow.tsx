import React, { useMemo, useState } from "react";
import {
  Bell,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  ExternalLink,
  GitPullRequest,
  Loader2,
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
  Task,
  TeamDetail,
} from "../types";
import { api } from "../lib/api";
import { useI18n } from "../i18n";
import { isTeamRunning, resolveMessageEntities } from "../store/appStore";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
import { InlineTaskCard } from "./InlineTaskCard";
import { TeamSummaryRow } from "./TeamSummaryRow";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { parseMessageDirectives } from "./widgets/widgetDirectives";
import { WidgetList, type WidgetContext } from "./widgets/WidgetRegistry";
import { MentionChip } from "./composer/MentionChip";
import {
  mentionKey,
  parseUserMessageContent,
  type ComposerMention,
} from "./composer/mentionHelpers";
import { AttachmentGallery } from "./AttachmentStrip";
import { splitCardLeadAndVerbose } from "./masterChatUtils";

/* ============================================================================
 * Island 1: Pure Tailwind Memoized Message Row
 * ============================================================================ */
interface MessageRowProps {
  msg: MasterMessage;
  projects: Project[];
  allTasks: Task[];
  allTeams: TeamDetail[];
  taskMap: Map<string, Task>;
  teamMap: Map<string, TeamDetail>;
  widgetContext: WidgetContext;
  latestSingletonOwners?: Record<string, string>;
  onJumpToMessage?: (msgId: string) => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge?: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
}

export const MasterMessageRow = React.memo<MessageRowProps>(
  ({
    msg,
    projects,
    allTasks,
    allTeams,
    taskMap,
    teamMap,
    widgetContext,
    latestSingletonOwners,
    onJumpToMessage,
    onInspectTask,
    onOpenTeamBoard,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onQuickMerge,
    onArchiveTask,
    onQuoteTaskToMaster,
  }) => {
    const { t, locale, formatRelativeTime } = useI18n();
    const [proseExpanded, setProseExpanded] = useState(false);

    const { teams: relatedTeams, tasks: relatedTasks } = useMemo(
      () =>
        msg.relatedTaskIds.length > 0
          ? resolveMessageEntities(msg.relatedTaskIds, taskMap, teamMap)
          : { teams: [], tasks: [] },
      [msg.relatedTaskIds, taskMap, teamMap]
    );

    const handleOpenTeam = onOpenTeamBoard ?? widgetContext.onOpenTeamBoard;

    const { cleanText, cards: rawCards } = useMemo(
      () =>
        msg.role === "user"
          ? { cleanText: msg.content, cards: [] }
          : parseMessageDirectives(msg.content),
      [msg.role, msg.content]
    );

    // Avoid redundant "任务态势" wrapper box when this message already tracks specific dispatched/reported entities
    const cards = useMemo(() => {
      if (
        relatedTasks.length === 0 &&
        relatedTeams.length === 0 &&
        msg.role !== "system_event"
      ) {
        return rawCards;
      }
      return rawCards.filter((c) => c.type !== "tasks");
    }, [rawCards, relatedTasks.length, relatedTeams.length, msg.role]);

    const hasTasksCard = useMemo(
      () => cards.some((c) => c.type === "tasks"),
      [cards]
    );

    const collapsedCardProse = useMemo(
      () => (cards.length > 0 ? splitCardLeadAndVerbose(cleanText) : null),
      [cards.length, cleanText]
    );

    const parsedUser = useMemo(
      () =>
        msg.role === "user"
          ? parseUserMessageContent(msg.content, {
              projects,
              teams: allTeams,
              tasks: allTasks,
            })
          : null,
      [msg.role, msg.content, projects, allTeams, allTasks]
    );

    if (msg.role === "user") {
      const hasMentions = Boolean(parsedUser && parsedUser.mentions.length > 0);
      const handleBubbleMentionClick = (mention: ComposerMention) => {
        if (mention.kind === "team" && teamMap.has(mention.id)) {
          handleOpenTeam(mention.id);
        } else if (mention.kind === "task" && taskMap.has(mention.id)) {
          onInspectTask(mention.id, "summary");
        }
      };

      return (
        <div
          data-msg-id={msg.id}
          className="cv-auto flex items-start justify-end gap-2.5"
        >
          <div className="flex flex-col items-end max-w-[82%] min-w-0">
            <div className="rounded-2xl rounded-tr-sm px-4 py-2.5 text-[13.5px] leading-[1.65] text-white border border-indigo-300/20 bg-gradient-to-br from-indigo-600/92 to-violet-600/86 break-words">
              {hasMentions && parsedUser ? (
                <div className="space-y-1.5">
                  <div className="flex items-center gap-1.5 flex-wrap">
                    {parsedUser.skillCmd && (
                      <span className="inline-flex items-center px-1.5 py-0.5 rounded-lg bg-white/18 border border-white/25 font-mono text-[11.5px] font-semibold text-white leading-tight">
                        {parsedUser.skillCmd}
                      </span>
                    )}
                    {parsedUser.mentions.map((mention) => {
                      const canInspect =
                        (mention.kind === "team" && teamMap.has(mention.id)) ||
                        (mention.kind === "task" && taskMap.has(mention.id));
                      return (
                        <MentionChip
                          key={mentionKey(mention)}
                          mention={mention}
                          surface="bubble"
                          onClick={
                            canInspect ? handleBubbleMentionClick : undefined
                          }
                        />
                      );
                    })}
                  </div>
                  {parsedUser.body && (
                    <div className="whitespace-pre-wrap break-words">
                      {parsedUser.body}
                    </div>
                  )}
                </div>
              ) : parsedUser?.skillCmd ? (
                <div className="whitespace-pre-wrap break-words">
                  <span className="inline-flex items-center px-1.5 py-0.2 mr-1.5 rounded-md bg-white/18 border border-white/25 font-mono text-[11.5px] font-semibold text-white align-baseline">
                    {parsedUser.skillCmd}
                  </span>
                  {parsedUser.body}
                </div>
              ) : (
                <div className="whitespace-pre-wrap break-words">
                  {msg.content}
                </div>
              )}
              <AttachmentGallery attachments={msg.attachments} />
            </div>
            <div className="mt-1 flex items-center gap-2 pr-0.5">
              <span className="text-[10.5px] text-slate-500">
                {formatRelativeTime(msg.createdAt)}
              </span>
              <CopyButton text={msg.content} />
            </div>
          </div>
          <div className="w-7 h-7 rounded-full bg-indigo-500/25 border border-indigo-400/35 flex items-center justify-center shrink-0 mt-0.5">
            <User className="w-3.5 h-3.5 text-indigo-200" />
          </div>
        </div>
      );
    }

    const isSystem = msg.role === "system_event";

    return (
      <div data-msg-id={msg.id} className="cv-auto flex items-start gap-2.5">
        <div
          className={`w-7 h-7 rounded-full flex items-center justify-center shrink-0 mt-0.5 border ${
            isSystem
              ? "bg-emerald-500/18 border-emerald-400/30"
              : "bg-indigo-500/18 border-indigo-400/30"
          }`}
        >
          {isSystem ? (
            <Bell className="w-3.5 h-3.5 text-emerald-300" />
          ) : (
            <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
          )}
        </div>

        <div className="flex-1 min-w-0">
          <div className="flex items-center gap-2 mb-1 text-[11.5px]">
            <span
              className={`font-medium ${
                isSystem ? "text-emerald-300" : "text-indigo-300"
              }`}
            >
              {isSystem
                ? t("masterChat.roleSystem")
                : t("masterChat.roleMaster")}
            </span>
            <span className="text-[10.5px] text-slate-500">
              {formatRelativeTime(msg.createdAt)}
            </span>
          </div>

          <div
            className={`rounded-2xl px-4 py-3 border ${
              isSystem
                ? "border-white/[0.07] border-l-2 border-l-emerald-400/65 bg-[#121623]"
                : "rounded-tl-sm border-white/[0.07] bg-[#131724]"
            }`}
          >
            {cleanText &&
              (collapsedCardProse ? (
                <div className="space-y-1.5">
                  {proseExpanded ? (
                    <MarkdownBlock content={cleanText} />
                  ) : (
                    collapsedCardProse.hasLead && (
                      <MarkdownBlock content={collapsedCardProse.lead} />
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
                        <span>
                          {locale === "en-US"
                            ? "Hide text details"
                            : "收起文字说明"}
                        </span>
                      </>
                    ) : (
                      <>
                        <ChevronDown className="w-3 h-3" />
                        <span>
                          {locale === "en-US"
                            ? "Show text details"
                            : "展开文字说明"}
                        </span>
                      </>
                    )}
                  </button>
                </div>
              ) : (
                <MarkdownBlock content={cleanText} />
              ))}

            {cards.length > 0 && (
              <WidgetList
                cards={cards}
                ctx={widgetContext}
                messageId={msg.id}
                latestSingletonOwners={latestSingletonOwners}
                onJumpToMessage={onJumpToMessage}
              />
            )}

            {!hasTasksCard && (relatedTeams.length > 0 || relatedTasks.length > 0) && (
              isSystem ? (
                <div className="mt-2.5 pt-2 border-t border-white/[0.06] flex flex-wrap items-center gap-1.5">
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
                        <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${dotColor}`} />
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
                            className="px-1.5 py-0.2 rounded bg-indigo-500/18 hover:bg-indigo-500/30 text-[10.5px] font-mono text-indigo-200 cursor-pointer shrink-0"
                          >
                            +{totalAdd} -{totalDel}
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
                        className="inline-flex items-center gap-1.5 pl-2 pr-1 py-0.5 rounded-lg bg-white/[0.035] border border-white/[0.07] text-[11.5px] max-w-full"
                      >
                        <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${dotColor}`} />
                        <button
                          type="button"
                          onClick={() => onInspectTask(task.id, "summary")}
                          className="text-slate-200 hover:text-indigo-200 truncate max-w-[220px] cursor-pointer"
                          title={`${task.projectName} · ${task.title}`}
                        >
                          {task.title}
                        </button>
                        {hasDiff && (
                          <button
                            type="button"
                            onClick={() => onInspectTask(task.id, "diff")}
                            className="px-1.5 py-0.2 rounded bg-indigo-500/18 hover:bg-indigo-500/30 text-[10.5px] font-mono text-indigo-200 cursor-pointer shrink-0"
                          >
                            +{task.diffAdditions} -{task.diffDeletions}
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
                        {task.status === "error" && (
                          <button
                            type="button"
                            onClick={() => onResumeTask(task)}
                            className="px-1.5 py-0.2 rounded bg-sky-500/18 hover:bg-sky-500/28 text-[10.5px] text-sky-200 cursor-pointer shrink-0"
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
                  {relatedTeams.map((detail) => (
                    <TeamSummaryRow
                      key={detail.team.id}
                      detail={detail}
                      density="inline"
                      onOpenTeamBoard={handleOpenTeam}
                      onResumeTeam={widgetContext.onResumeTeam}
                      onDisbandTeam={widgetContext.onDisbandTeam}
                    />
                  ))}
                  {relatedTasks.length > 0 && (
                    <div className="rounded-xl border border-white/[0.07] bg-white/[0.015] divide-y divide-white/[0.05] overflow-hidden">
                      {relatedTasks.map((task) => (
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
                </div>
              )
            )}
          </div>

          <div className="mt-1 flex items-center gap-2 pl-0.5">
            <CopyButton text={cleanText} />
          </div>
        </div>
      </div>
    );
  },
  (prev, next) => {
    if (prev.msg !== next.msg) return false;
    if (prev.msg.role === "user") {
      const mayContainRef =
        prev.msg.content.includes("@") ||
        prev.msg.content.includes("「") ||
        prev.msg.content.includes('"');
      if (!mayContainRef) return true;
      return (
        prev.projects === next.projects &&
        prev.allTeams === next.allTeams &&
        prev.allTasks === next.allTasks
      );
    }
    if (
      prev.msg.content.toLowerCase().includes("<ui_cards>") &&
      (prev.widgetContext !== next.widgetContext ||
        prev.latestSingletonOwners !== next.latestSingletonOwners)
    ) {
      return false;
    }
    if (prev.msg.relatedTaskIds.length === 0) return true;
    return prev.msg.relatedTaskIds.every((id) => {
      if (id.startsWith("team:")) {
        const teamId = id.slice(5);
        return prev.teamMap.get(teamId) === next.teamMap.get(teamId);
      }
      const prevTask = prev.taskMap.get(id);
      const nextTask = next.taskMap.get(id);
      if (prevTask !== nextTask) return false;
      const teamId = prevTask?.teamId ?? nextTask?.teamId;
      if (teamId) {
        return prev.teamMap.get(teamId) === next.teamMap.get(teamId);
      }
      return true;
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
          <div className="w-7 h-7 rounded-full bg-indigo-500/18 border border-indigo-400/30 flex items-center justify-center shrink-0 mt-0.5">
            <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2 mb-1 text-[11.5px]">
              <span className="font-medium text-indigo-300">
                {stream.role === "system_event"
                  ? t("masterChat.roleSystem")
                  : t("masterChat.roleMaster")}
              </span>
              <span className="text-[10.5px] text-slate-500">
                {t("masterChat.streaming")}
              </span>
            </div>
            <div className="rounded-2xl rounded-tl-sm px-4 py-3 border border-indigo-400/25 bg-[#131724]">
              <MarkdownBlock
                content={parseMessageDirectives(stream.text).cleanText}
                isStreaming
              />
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
            <div className="inline-flex items-center gap-1.5 rounded-2xl rounded-tl-sm px-4 py-3 border border-white/[0.07] bg-[#131724]">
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

