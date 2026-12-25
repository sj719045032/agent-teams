import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DarkSelect } from "./DarkSelect";
import { ConfirmPopover } from "./ConfirmPopover";
import {
  Sparkles,
  RotateCcw,
  Bell,
  FolderPlus,
  FolderGit2,
  User,
  Zap,
  Compass,
  ListChecks,
  Cpu,
  ArrowDown,
  ArrowUp,
  Square,
  ImagePlus,
  AtSign,
  Slash,
  CheckCircle2,
  Loader2,
  XCircle,
  GitMerge,
  SearchCode,
  Wrench,
  History,
  SlidersHorizontal,
  Trash2,
  FileDiff,
  HelpCircle,
  ChevronDown,
  ChevronUp,
  Terminal,
  Users,
} from "lucide-react";
import type {
  ApprovalDecisionAction,
  MasterBusyEvent,
  MasterMessage,
  MasterStreamEvent,
  MasterTraceEvent,
  ModelInfo,
  PendingApproval,
  Project,
  ProviderBinaryStatus,
  Task,
} from "../types";
import { EngineConfigPopover } from "./EngineConfigPopover";
import { ApprovalBanner } from "./ApprovalBanner";
import { api } from "../lib/api";
import { useI18n, type Locale } from "../i18n";
import { ONBOARDING_TARGETS } from "./onboarding";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
import { InlineTaskCard } from "./InlineTaskCard";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import {
  parseMessageDirectives,
  WidgetList,
  type NextActionChip,
  type WidgetContext,
} from "./widgets/WidgetRegistry";
import {
  AttachmentGallery,
  PendingAttachmentBar,
  pickAndUploadImages,
  uploadImageFiles,
  uploadImagePaths,
  useNativeImageDrop,
  type PendingAttachment,
} from "./AttachmentStrip";

interface MasterChatProps {
  messages: MasterMessage[];
  tasks: Task[];
  projects: Project[];
  busy: MasterBusyEvent;
  stream: MasterStreamEvent;
  trace: MasterTraceEvent;
  models: ModelInfo[];
  masterProvider?: string;
  masterModel: string;
  providers?: ProviderBinaryStatus[];
  defaultWorkerProvider?: string;
  workerModel?: string;
  defaultWorkerMode?: string;
  widgetContext: WidgetContext;
  nativeDropEnabled?: boolean;
  onChangeMasterProvider?: (provider: string) => void;
  onChangeMasterModel: (model: string) => void;
  onChangeDefaultWorkerProvider?: (provider: string) => void;
  onChangeWorkerModel?: (model: string) => void;
  onChangeWorkerMode?: (mode: string) => void;
  onSend: (text: string, attachmentIds: string[]) => Promise<void>;
  onCancelMaster: () => void;
  onReset: () => Promise<void>;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  pendingApprovals?: PendingApproval[];
  onResolveApproval?: (
    approvalId: string,
    decision: ApprovalDecisionAction,
    reason?: string,
    answers?: Record<string, string[]>
  ) => Promise<void>;
  onQuickMerge: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  prefillInput?: string;
  onClearPrefill?: () => void;
  onboardingSlot?: React.ReactNode;
  onOpenOnboarding?: () => void;
}

interface SlashCommandDef {
  cmd: string;
  label: string;
  desc: string;
  icon: React.ReactNode;
  template: string;
  autoSend?: boolean;
  action?: "open_onboarding";
}

const INITIAL_VISIBLE_MESSAGES = 24;
const LOAD_MORE_STEP = 30;

/**
 * Fallback guard when a message includes structured `<ui_cards>`:
 * If the model still outputs a verbose bulleted/multi-line text block alongside a card,
 * keep only the short 1-line lead summary visible and collapse the rest behind a subtle toggle
 * so the interactive card remains the visual hero.
 */
export function splitCardLeadAndVerbose(
  text: string
): { lead: string; hasLead: boolean } | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  const nonEmptyLines = trimmed
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  const listLineCount = nonEmptyLines.filter((l) =>
    /^([-*•]|\d+[.)])\s+/.test(l)
  ).length;
  const hasMarkdownTable = nonEmptyLines.some((l) => /^\|.*\|$/.test(l));

  if (listLineCount < 2 && nonEmptyLines.length <= 3 && !hasMarkdownTable) {
    return null;
  }

  const firstLine = nonEmptyLines[0] ?? "";
  const firstIsListOrTable =
    /^([-*•]|\d+[.)])\s+/.test(firstLine) || /^\|.*\|$/.test(firstLine);
  if (!firstIsListOrTable && firstLine.length <= 140) {
    return { lead: firstLine, hasLead: true };
  }
  return { lead: "", hasLead: false };
}

/** Zero-latency fallback suggestions for older messages or when Master omits <next_actions>. */
function inferFallbackActions(
  msg: MasterMessage,
  taskMap: Map<string, Task>,
  locale: Locale
): NextActionChip[] {
  if (msg.role === "user") return [];
  const isEn = locale === "en-US";
  const chips: NextActionChip[] = [];
  const related = msg.relatedTaskIds
    .map((id) => taskMap.get(id))
    .filter((t): t is Task => Boolean(t));
  const text = msg.content;

  const waiting = related.find((t) => t.status === "waiting_input");
  const errored = related.find((t) => t.status === "error");
  const doneWorktree = related.find(
    (t) =>
      t.status === "done" &&
      t.isolationType === "worktree" &&
      (t.diffFilesCount > 0 || t.diffAdditions > 0 || t.diffDeletions > 0)
  );
  const doneReadOnly = related.find(
    (t) =>
      t.status === "done" &&
      t.diffFilesCount === 0 &&
      t.diffAdditions === 0 &&
      t.diffDeletions === 0
  );
  const doneAny = related.find((t) => t.status === "done");

  if (waiting) {
    chips.push({
      label: isEn ? "Approve & Continue" : "放行并继续执行",
      prompt: isEn
        ? `Approve permissions for [${waiting.projectName}] task "${waiting.title}" (${waiting.id.slice(0, 8)}) and continue in Turbo mode.`
        : `批准 [${waiting.projectName}] 任务「${waiting.title}」(${waiting.id.slice(0, 8)}) 的权限请求并切 Turbo 继续完成。`,
      send: true,
    });
  }
  if (errored) {
    chips.push({
      label: isEn ? "Retry Task" : "重试该任务",
      prompt: isEn
        ? `Please retry [${errored.projectName}] task "${errored.title}" (${errored.id.slice(0, 8)}).`
        : `请重试 [${errored.projectName}] 任务「${errored.title}」(${errored.id.slice(0, 8)})。`,
      send: true,
    });
  }
  if (doneWorktree) {
    chips.push({
      label: isEn ? "Review Diff & Merge" : "检查 Diff 并合回主分支",
      prompt: isEn
        ? `Review the diff of [${doneWorktree.projectName}] task "${doneWorktree.title}" (${doneWorktree.id.slice(0, 8)}) and merge into main if clean.`
        : `检查 [${doneWorktree.projectName}] 任务「${doneWorktree.title}」(${doneWorktree.id.slice(0, 8)}) 的 Diff，没问题就直接合回主分支。`,
      send: true,
    });
  }
  if (doneReadOnly && /P0|P1|优化|修复|清单|问题|fix|optimi|issue/i.test(text)) {
    chips.push({
      label: isEn ? "Dispatch Fixes from Checklist" : "按清单派发优化任务",
      prompt: isEn
        ? `Based on the findings of [${doneReadOnly.projectName}] task "${doneReadOnly.title}" (${doneReadOnly.id.slice(0, 8)}), dispatch prioritized fix tasks and verify with tests.`
        : `基于 [${doneReadOnly.projectName}] 任务「${doneReadOnly.title}」(${doneReadOnly.id.slice(0, 8)}) 的结论，按优先级派发代码修复与优化任务并验证测试。`,
      send: true,
    });
  }
  if (doneAny) {
    chips.push({
      label: isEn ? "Archive Completed" : "归档已完成任务",
      prompt: isEn
        ? related.filter((t) => t.status === "done").length > 1
          ? "Archive these completed tasks."
          : `Archive task "${doneAny.title}" (${doneAny.id.slice(0, 8)}).`
        : related.filter((t) => t.status === "done").length > 1
        ? "帮我把这几个已完成的任务归档。"
        : `帮我归档任务「${doneAny.title}」(${doneAny.id.slice(0, 8)})。`,
      send: true,
    });
  }

  if (chips.length === 0) {
    if (/扫描|git 仓库|可接入|repositories|git repo/i.test(text)) {
      chips.push({
        label: isEn ? "Connect Discovered Repos" : "接入上述新仓库",
        prompt: isEn
          ? "Connect the newly discovered repositories above to my project list: "
          : "帮我把上面未接入的仓库添加到项目列表：",
        send: false,
      });
    } else if (/全局配置|偏好|权限模式|IDE|settings|preferences/i.test(text)) {
      chips.push({
        label: isEn ? "Switch IDE to Cursor" : "修改 IDE 为 Cursor",
        prompt: isEn
          ? "Change external IDE command to cursor"
          : "把外部 IDE 命令改成 cursor",
        send: true,
      });
      chips.push({
        label: isEn ? "Adjust Model or Preferences" : "调整模型或偏好",
        prompt: isEn ? "Update my settings: " : "帮我调整配置：",
        send: false,
      });
    } else if (/建议下一步|next step/i.test(text)) {
      chips.push({
        label: isEn ? "Run Suggested Next Step" : "按建议执行下一步",
        prompt: isEn
          ? "Proceed with the next step you just recommended."
          : "按你刚才建议的下一步继续执行。",
        send: true,
      });
    }
  }

  return chips.slice(0, 3);
}

type PaletteItem =
  | { kind: "slash"; key: string; cmd: SlashCommandDef }
  | { kind: "project"; key: string; project: Project }
  | { kind: "task"; key: string; task: Task };

/* ============================================================================
 * Island 1: Pure Tailwind Memoized Message Row
 * ============================================================================ */
interface MessageRowProps {
  msg: MasterMessage;
  taskMap: Map<string, Task>;
  widgetContext: WidgetContext;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
}

const MasterMessageRow = React.memo<MessageRowProps>(
  ({
    msg,
    taskMap,
    widgetContext,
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

    const relatedTasks = useMemo(() => {
      if (!msg.relatedTaskIds.length) return [];
      return msg.relatedTaskIds
        .map((tid) => taskMap.get(tid))
        .filter((t): t is Task => Boolean(t));
    }, [msg.relatedTaskIds, taskMap]);

    const { cleanText, cards: rawCards } = useMemo(
      () =>
        msg.role === "user"
          ? { cleanText: msg.content, cards: [] }
          : parseMessageDirectives(msg.content),
      [msg.role, msg.content]
    );

    // Avoid redundant "任务态势" wrapper box when this message already tracks specific dispatched/reported tasks
    const cards = useMemo(() => {
      if (relatedTasks.length === 0 && msg.role !== "system_event") {
        return rawCards;
      }
      return rawCards.filter((c) => c.type !== "tasks");
    }, [rawCards, relatedTasks.length, msg.role]);

    const hasTasksCard = useMemo(
      () => cards.some((c) => c.type === "tasks"),
      [cards]
    );

    const collapsedCardProse = useMemo(
      () => (cards.length > 0 ? splitCardLeadAndVerbose(cleanText) : null),
      [cards.length, cleanText]
    );

    if (msg.role === "user") {
      return (
        <div className="cv-auto flex items-start justify-end gap-2.5">
          <div className="flex flex-col items-end max-w-[82%] min-w-0">
            <div className="rounded-2xl rounded-tr-sm px-4 py-2.5 text-[13.5px] leading-[1.65] text-white border border-indigo-300/20 bg-gradient-to-br from-indigo-600/92 to-violet-600/86 break-words">
              <div className="whitespace-pre-wrap break-words">{msg.content}</div>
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
      <div className="cv-auto flex items-start gap-2.5">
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
              <WidgetList cards={cards} ctx={widgetContext} />
            )}

            {!hasTasksCard && relatedTasks.length > 0 && (
              isSystem ? (
                <div className="mt-2.5 pt-2 border-t border-white/[0.06] flex flex-wrap items-center gap-1.5">
                  {relatedTasks.map((t) => {
                    const hasDiff =
                      t.diffFilesCount > 0 ||
                      t.diffAdditions > 0 ||
                      t.diffDeletions > 0;
                    const dotColor =
                      t.status === "error"
                        ? "bg-rose-400"
                        : t.status === "waiting_input"
                        ? "bg-amber-400"
                        : t.status === "running" || t.status === "queued"
                        ? "bg-sky-400"
                        : "bg-emerald-400";
                    return (
                      <div
                        key={t.id}
                        className="inline-flex items-center gap-1.5 pl-2 pr-1 py-0.5 rounded-lg bg-white/[0.035] border border-white/[0.07] text-[11.5px] max-w-full"
                      >
                        <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${dotColor}`} />
                        <button
                          type="button"
                          onClick={() => onInspectTask(t.id, "summary")}
                          className="text-slate-200 hover:text-indigo-200 truncate max-w-[220px] cursor-pointer"
                          title={`${t.projectName} · ${t.title}`}
                        >
                          {t.title}
                        </button>
                        {hasDiff && (
                          <button
                            type="button"
                            onClick={() => onInspectTask(t.id, "diff")}
                            className="px-1.5 py-0.2 rounded bg-indigo-500/18 hover:bg-indigo-500/30 text-[10.5px] font-mono text-indigo-200 cursor-pointer shrink-0"
                          >
                            +{t.diffAdditions} -{t.diffDeletions}
                          </button>
                        )}
                        {t.status === "done" &&
                          t.isolationType === "worktree" &&
                          hasDiff && (
                            <button
                              type="button"
                              onClick={() => onQuickMerge(t.id)}
                              className="px-1.5 py-0.2 rounded bg-emerald-500/18 hover:bg-emerald-500/28 text-[10.5px] text-emerald-200 cursor-pointer shrink-0"
                            >
                              合回
                            </button>
                          )}
                        {t.status === "error" && (
                          <button
                            type="button"
                            onClick={() => onResumeTask(t)}
                            className="px-1.5 py-0.2 rounded bg-sky-500/18 hover:bg-sky-500/28 text-[10.5px] text-sky-200 cursor-pointer shrink-0"
                          >
                            重试
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>
              ) : (
                <div className="mt-2.5 rounded-xl border border-white/[0.07] bg-white/[0.015] divide-y divide-white/[0.05] overflow-hidden">
                  {relatedTasks.map((t) => (
                    <InlineTaskCard
                      key={t.id}
                      task={t}
                      variant="row"
                      onInspectTask={onInspectTask}
                      onOpenTeamBoard={onOpenTeamBoard}
                      onStopTask={onStopTask}
                      onResumeTask={onResumeTask}
                      onQuickApprove={onQuickApprove}
                      onQuickMerge={onQuickMerge}
                      onArchiveTask={onArchiveTask}
                      onQuoteTaskToMaster={onQuoteTaskToMaster}
                    />
                  ))}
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
    if (
      prev.msg.content.toLowerCase().includes("<ui_cards>") &&
      prev.widgetContext !== next.widgetContext
    ) {
      return false;
    }
    if (prev.msg.relatedTaskIds.length === 0) return true;
    return prev.msg.relatedTaskIds.every(
      (id) => prev.taskMap.get(id) === next.taskMap.get(id)
    );
  }
);

/* ============================================================================
 * Island 2: Live Streaming + Trace + Loading Section
 * ============================================================================ */
const MasterLiveSection = React.memo<{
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

/* ============================================================================
 * Island 3: Zero-lag Native Composer (Supports Folder & Image Drop + @ + /)
 * ============================================================================ */
interface MasterComposerProps {
  projects: Project[];
  activeTasks: Task[];
  models: ModelInfo[];
  masterProvider?: string;
  masterModel: string;
  providers: ProviderBinaryStatus[];
  defaultWorkerProvider: string;
  workerModel?: string;
  defaultWorkerMode?: string;
  hasMessages: boolean;
  isWorking: boolean;
  nativeDropEnabled: boolean;
  nextActions: NextActionChip[];
  prefillInput?: string;
  onClearPrefill?: () => void;
  onChangeMasterProvider?: (provider: string) => void;
  onChangeMasterModel: (model: string) => void;
  onChangeDefaultWorkerProvider?: (provider: string) => void;
  onChangeWorkerModel?: (model: string) => void;
  onChangeWorkerMode?: (mode: string) => void;
  onSend: (text: string, attachmentIds: string[]) => Promise<void>;
  onCancelMaster: () => void;
  onReset: () => Promise<void>;
  onSendingChange: (sending: boolean) => void;
  onBeforeSendScroll: () => void;
  onDragOverChange: (over: boolean) => void;
  onOpenOnboarding?: () => void;
}

const MasterComposer = React.memo<MasterComposerProps>(
  ({
    projects,
    activeTasks,
    models,
    masterProvider = "agy",
    masterModel,
    providers,
    defaultWorkerProvider,
    workerModel = "",
    defaultWorkerMode = "turbo",
    hasMessages,
    isWorking,
    nativeDropEnabled,
    nextActions,
    prefillInput,
    onClearPrefill,
    onChangeMasterProvider,
    onChangeMasterModel,
    onChangeDefaultWorkerProvider,
    onChangeWorkerModel,
    onChangeWorkerMode,
    onSend,
    onCancelMaster,
    onReset,
    onSendingChange,
    onBeforeSendScroll,
    onDragOverChange,
    onOpenOnboarding,
  }) => {
    const { t, locale } = useI18n();
    const [input, setInput] = useState("");
    const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
    const [uploadingImage, setUploadingImage] = useState(false);
    const [attachError, setAttachError] = useState<string | null>(null);
    const [paletteIdx, setPaletteIdx] = useState(0);
    const [paletteDismissedFor, setPaletteDismissedFor] = useState<string | null>(
      null
    );
    const textareaRef = useRef<HTMLTextAreaElement>(null);
    const inputRef = useRef(input);
    inputRef.current = input;

    const slashCommands = useMemo<SlashCommandDef[]>(
      () => [
        {
          cmd: "/add",
          label: t("composer.slash.add.label"),
          desc: t("composer.slash.add.desc"),
          icon: <FolderPlus className="w-3.5 h-3.5 text-indigo-400" />,
          template: t("composer.slash.add.template"),
        },
        {
          cmd: "/config",
          label: t("composer.slash.config.label"),
          desc: t("composer.slash.config.desc"),
          icon: <SlidersHorizontal className="w-3.5 h-3.5 text-sky-300" />,
          template: t("composer.slash.config.template"),
          autoSend: true,
        },
        {
          cmd: "/status",
          label: t("composer.slash.status.label"),
          desc: t("composer.slash.status.desc"),
          icon: <ListChecks className="w-3.5 h-3.5 text-emerald-400" />,
          template: t("composer.slash.status.template"),
          autoSend: true,
        },
        {
          cmd: "/diff",
          label: locale === "en-US" ? "Open Latest Project Diff" : "直出项目最新 Diff",
          desc:
            locale === "en-US"
              ? "Instantly open working tree or latest commit side-by-side diff"
              : "毫秒级打开工作区改动或最新提交双栏 Diff",
          icon: <FileDiff className="w-3.5 h-3.5 text-indigo-300" />,
          template:
            locale === "en-US"
              ? "Open the latest code diff for project: "
              : "直接打开以下项目的最新代码 Diff：",
        },
        {
          cmd: "/guide",
          label: locale === "en-US" ? "Open Quickstart Guide" : "打开新手指引",
          desc:
            locale === "en-US"
              ? "Open the 60-second quickstart checklist & interactive tour"
              : "打开 60 秒交互式快速上手指南与界面导览",
          icon: <HelpCircle className="w-3.5 h-3.5 text-cyan-400" />,
          template: "",
          action: "open_onboarding",
        },
        {
          cmd: "/team",
          label:
            locale === "en-US"
              ? "Cross-CLI Agent Team"
              : "跨引擎协作小队",
          desc:
            locale === "en-US"
              ? "Spin up a multi-CLI / multi-repo team with shared board & @mention wake-up"
              : "拉起跨引擎/跨仓库小队（共享留言板 @互唤 · 异构写-审-修闭环）",
          icon: <Users className="w-3.5 h-3.5 text-emerald-400" />,
          template:
            locale === "en-US"
              ? "Create a cross-CLI agent team (create_team) for project @ with coder-codex implementing and reviewer-claude reviewing in the same worktree: "
              : "使用 create_team 组建跨引擎协作小队（coder-codex 负责实现，reviewer-claude 共享同一 worktree 只读审查，完成后用 team_post 互相 @交接），目标项目 @",
        },
        {
          cmd: "/swarm",
          label:
            locale === "en-US"
              ? "Native Multi-Agent Swarm"
              : "原生多 Agent 攻坚",
          desc:
            locale === "en-US"
              ? "Invoke engine-native team mode (agy /swarm, claude /batch, codex multi-agent)"
              : "透传引擎原生多 Agent 编排（agy /swarm · claude /batch · codex multi-agent）",
          icon: <Zap className="w-3.5 h-3.5 text-violet-400" />,
          template:
            locale === "en-US"
              ? "Use native multi-agent team mode (native_team: true) on project @"
              : "启用原生多 Agent 团队模式（native_team: true），针对项目 @",
        },
        {
          cmd: "/fix",
          label: t("composer.slash.fix.label"),
          desc: t("composer.slash.fix.desc"),
          icon: <Wrench className="w-3.5 h-3.5 text-amber-400" />,
          template: t("composer.slash.fix.template"),
        },
        {
          cmd: "/plan",
          label: t("composer.slash.plan.label"),
          desc: t("composer.slash.plan.desc"),
          icon: <Compass className="w-3.5 h-3.5 text-sky-400" />,
          template: t("composer.slash.plan.template"),
        },
        {
          cmd: "/review",
          label: t("composer.slash.review.label"),
          desc: t("composer.slash.review.desc"),
          icon: <SearchCode className="w-3.5 h-3.5 text-violet-400" />,
          template: t("composer.slash.review.template"),
        },
        {
          cmd: "/merge",
          label: t("composer.slash.merge.label"),
          desc: t("composer.slash.merge.desc"),
          icon: <GitMerge className="w-3.5 h-3.5 text-emerald-300" />,
          template: t("composer.slash.merge.template"),
        },
        {
          cmd: "/clean",
          label: t("composer.slash.clean.label"),
          desc: t("composer.slash.clean.desc"),
          icon: <Trash2 className="w-3.5 h-3.5 text-slate-400" />,
          template: t("composer.slash.clean.template"),
          autoSend: true,
        },
      ],
      [t, locale]
    );

    const focusComposer = useCallback(() => {
      requestAnimationFrame(() => {
        const ta = textareaRef.current;
        if (!ta) return;
        ta.focus();
        const len = ta.value.length;
        ta.setSelectionRange(len, len);
      });
    }, []);

    useEffect(() => {
      const ta = textareaRef.current;
      if (!ta) return;
      ta.style.height = "auto";
      ta.style.height = `${Math.min(168, Math.max(46, ta.scrollHeight))}px`;
    }, [input]);

    useEffect(() => {
      const onKey = (e: KeyboardEvent) => {
        if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
          e.preventDefault();
          focusComposer();
        }
      };
      window.addEventListener("keydown", onKey);
      return () => window.removeEventListener("keydown", onKey);
    }, [focusComposer]);

    useEffect(() => {
      if (prefillInput) {
        setInput(prefillInput);
        focusComposer();
        onClearPrefill?.();
      }
    }, [prefillInput, onClearPrefill, focusComposer]);

    const triggerMatch = useMemo(() => {
      if (paletteDismissedFor === input) return null;
      const slashMatch = input.match(/^\/([a-zA-Z0-9_-]*)$/);
      if (slashMatch) {
        return {
          mode: "slash" as const,
          query: slashMatch[1].toLowerCase(),
          start: 0,
        };
      }
      const mentionMatch = input.match(/(^|\s)@([^\s@]*)$/);
      if (mentionMatch) {
        const start = input.length - mentionMatch[2].length - 1;
        return {
          mode: "mention" as const,
          query: mentionMatch[2].toLowerCase(),
          start,
        };
      }
      return null;
    }, [input, paletteDismissedFor]);

    const paletteItems = useMemo<PaletteItem[]>(() => {
      if (!triggerMatch) return [];
      const q = triggerMatch.query;
      if (triggerMatch.mode === "slash") {
        return slashCommands.filter(
          (c) =>
            !q ||
            c.cmd.slice(1).includes(q) ||
            c.label.toLowerCase().includes(q) ||
            c.desc.toLowerCase().includes(q)
        ).map((cmd) => ({ kind: "slash", key: cmd.cmd, cmd }));
      }
      const items: PaletteItem[] = [];
      for (const p of projects) {
        if (
          !q ||
          p.name.toLowerCase().includes(q) ||
          p.description.toLowerCase().includes(q)
        ) {
          items.push({ kind: "project", key: `p:${p.id}`, project: p });
        }
      }
      for (const t of activeTasks.slice(0, 6)) {
        if (
          !q ||
          t.title.toLowerCase().includes(q) ||
          t.projectName.toLowerCase().includes(q)
        ) {
          items.push({ kind: "task", key: `t:${t.id}`, task: t });
        }
      }
      return items.slice(0, 10);
    }, [triggerMatch, slashCommands, projects, activeTasks]);

    useEffect(() => {
      setPaletteIdx(0);
    }, [triggerMatch?.mode, triggerMatch?.query]);

    const handleSubmit = useCallback(
      async (val?: string) => {
        const text = (val ?? inputRef.current).trim();
        if (text === "/guide" && onOpenOnboarding) {
          setInput("");
          setPaletteDismissedFor(null);
          onOpenOnboarding();
          return;
        }
        const attIds = attachments.map((a) => a.meta.id);
        if ((!text && attIds.length === 0) || isWorking) return;
        setInput("");
        setAttachments([]);
        setAttachError(null);
        setPaletteDismissedFor(null);
        onBeforeSendScroll();
        onSendingChange(true);
        try {
          await onSend(text, attIds);
        } finally {
          onSendingChange(false);
        }
      },
      [
        attachments,
        isWorking,
        onBeforeSendScroll,
        onSendingChange,
        onSend,
        onOpenOnboarding,
      ]
    );

    const handlePickImages = async () => {
      setUploadingImage(true);
      setAttachError(null);
      try {
        const { added, error } = await pickAndUploadImages(attachments.length);
        if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
        if (error) setAttachError(error);
      } finally {
        setUploadingImage(false);
      }
    };

    const handlePasteFiles = async (files: FileList) => {
      setUploadingImage(true);
      setAttachError(null);
      try {
        const { added, error } = await uploadImageFiles(
          files,
          attachments.length
        );
        if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
        if (error) setAttachError(error);
      } finally {
        setUploadingImage(false);
      }
    };

    // Unified Finder drop: folders auto-register via AI, images attach as screenshots!
    const handleDropPaths = useCallback(
      async (paths: string[]) => {
        setAttachError(null);
        try {
          const classified = await api.classifyDroppedPaths(paths);
          if (classified.directories.length > 0) {
            const dirList = classified.directories
              .map((d) => `\`${d}\``)
              .join(locale === "en-US" ? ", " : "、");
            const msg =
              locale === "en-US"
                ? `Connect the dropped local directories ${dirList} to my project list.`
                : `请把拖入的本地目录 ${dirList} 接入项目列表。`;
            if (!inputRef.current.trim() && !isWorking) {
              void handleSubmit(msg);
            } else {
              setInput((prev) => (prev ? `${prev}\n${msg}` : msg));
              focusComposer();
            }
          }
          if (classified.images.length > 0) {
            setUploadingImage(true);
            try {
              const { added, error } = await uploadImagePaths(
                classified.images,
                attachments.length
              );
              if (added.length > 0) {
                setAttachments((prev) => [...prev, ...added]);
              }
              if (error) setAttachError(error);
            } finally {
              setUploadingImage(false);
            }
          }
          if (
            classified.directories.length === 0 &&
            classified.images.length === 0
          ) {
            setAttachError(t("masterChat.dropUnsupported"));
          }
        } catch (e) {
          setAttachError(String(e));
        }
      },
      [attachments.length, focusComposer, handleSubmit, isWorking, locale, t]
    );

    useNativeImageDrop(nativeDropEnabled, handleDropPaths, onDragOverChange, true);

    const applyPaletteItem = (item: PaletteItem) => {
      if (!triggerMatch) return;
      if (item.kind === "slash") {
        if (item.cmd.action === "open_onboarding") {
          setInput("");
          setPaletteDismissedFor(null);
          onOpenOnboarding?.();
          return;
        }
        if (item.cmd.autoSend) {
          setInput("");
          void handleSubmit(item.cmd.template);
        } else {
          setInput(item.cmd.template);
          focusComposer();
        }
        return;
      }
      const prefix = input.slice(0, triggerMatch.start);
      if (item.kind === "project") {
        setInput(`${prefix}@${item.project.name} `);
      } else {
        setInput(
          `${prefix}[${item.task.projectName}] 任务「${item.task.title}」(${item.task.id.slice(0, 8)}) `
        );
      }
      focusComposer();
    };

    const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      if (e.nativeEvent.isComposing) return;

      if (paletteItems.length > 0) {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          setPaletteIdx((i) => (i + 1) % paletteItems.length);
          return;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          setPaletteIdx(
            (i) => (i - 1 + paletteItems.length) % paletteItems.length
          );
          return;
        }
        if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") {
          e.preventDefault();
          applyPaletteItem(paletteItems[paletteIdx] ?? paletteItems[0]);
          return;
        }
        if (e.key === "Escape") {
          e.preventDefault();
          setPaletteDismissedFor(input);
          return;
        }
      }

      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        void handleSubmit();
      }
    };

    const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
      if (e.clipboardData?.files && e.clipboardData.files.length > 0) {
        const hasImg = Array.from(e.clipboardData.files).some((f) =>
          f.type.startsWith("image/")
        );
        if (hasImg) {
          e.preventDefault();
          void handlePasteFiles(e.clipboardData.files);
        }
      }
    };

    const insertTrigger = (char: "@" | "/") => {
      setPaletteDismissedFor(null);
      if (char === "/") {
        setInput("/");
      } else {
        setInput((prev) =>
          !prev || /\s$/.test(prev) ? `${prev}@` : `${prev} @`
        );
      }
      focusComposer();
    };

    const canSend = Boolean(input.trim() || attachments.length > 0);

    return (
      <div className="px-4 pt-2.5 pb-3.5 border-t border-white/[0.06] bg-[#0a0d14] shrink-0">
        <div className="max-w-[880px] mx-auto w-full relative space-y-1.5">
          {/* Floating @ / Slash Palette */}
          {paletteItems.length > 0 && triggerMatch && (
            <div className="absolute bottom-full left-0 right-0 mb-2 z-20 rounded-xl bg-[#131826] border border-indigo-400/30 shadow-[0_14px_40px_rgba(0,0,0,0.65)] overflow-hidden">
              <div className="px-3 py-1.5 border-b border-white/[0.06] flex items-center justify-between text-[11px] text-slate-400">
                <span>
                  {triggerMatch.mode === "slash"
                    ? t("composer.paletteSlashHeader")
                    : t("composer.paletteMentionHeader")}
                </span>
                <span className="font-mono text-[10px] text-slate-500">
                  {t("composer.paletteKeyHint")}
                </span>
              </div>
              <div className="max-h-64 overflow-y-auto p-1">
                {paletteItems.map((item, idx) => {
                  const active = idx === paletteIdx;
                  if (item.kind === "slash") {
                    return (
                      <button
                        key={item.key}
                        type="button"
                        onMouseEnter={() => setPaletteIdx(idx)}
                        onMouseDown={(e) => {
                          e.preventDefault();
                          applyPaletteItem(item);
                        }}
                        className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
                          active
                            ? "bg-indigo-500/20 text-white"
                            : "text-slate-300 hover:bg-white/[0.05]"
                        }`}
                      >
                        <div className="flex items-center gap-2.5 min-w-0">
                          {item.cmd.icon}
                          <span className="font-mono text-[12px] font-semibold text-indigo-300 shrink-0">
                            {item.cmd.cmd}
                          </span>
                          <span className="text-[12.5px] font-medium truncate">
                            {item.cmd.label}
                          </span>
                        </div>
                        <span className="text-[11px] text-slate-400 truncate max-w-[46%]">
                          {item.cmd.desc}
                        </span>
                      </button>
                    );
                  }
                  if (item.kind === "project") {
                    return (
                      <button
                        key={item.key}
                        type="button"
                        onMouseEnter={() => setPaletteIdx(idx)}
                        onMouseDown={(e) => {
                          e.preventDefault();
                          applyPaletteItem(item);
                        }}
                        className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
                          active
                            ? "bg-indigo-500/20 text-white"
                            : "text-slate-300 hover:bg-white/[0.05]"
                        }`}
                      >
                        <div className="flex items-center gap-2 min-w-0">
                          <FolderGit2 className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
                          <span className="text-[12.5px] font-medium text-slate-100 shrink-0">
                            @{item.project.name}
                          </span>
                          {item.project.description && (
                            <span className="text-[11px] text-slate-400 truncate">
                              {item.project.description}
                            </span>
                          )}
                        </div>
                        <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-white/[0.06] text-slate-400 shrink-0">
                          {t("composer.badgeProject")}
                        </span>
                      </button>
                    );
                  }
                  return (
                    <button
                      key={item.key}
                      type="button"
                      onMouseEnter={() => setPaletteIdx(idx)}
                      onMouseDown={(e) => {
                        e.preventDefault();
                        applyPaletteItem(item);
                      }}
                      className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
                        active
                          ? "bg-indigo-500/20 text-white"
                          : "text-slate-300 hover:bg-white/[0.05]"
                      }`}
                    >
                      <div className="flex items-center gap-2 min-w-0">
                        <span
                          className={`w-2 h-2 rounded-full shrink-0 ${
                            item.task.status === "running"
                              ? "bg-sky-400"
                              : item.task.status === "waiting_input"
                              ? "bg-amber-400"
                              : item.task.status === "error"
                              ? "bg-rose-400"
                              : "bg-emerald-400"
                          }`}
                        />
                        <span className="text-[11px] text-indigo-300 shrink-0">
                          [{item.task.projectName}]
                        </span>
                        <span className="text-[12.5px] text-slate-200 truncate">
                          {item.task.title}
                        </span>
                      </div>
                      <span className="text-[10.5px] font-mono text-slate-500 shrink-0">
                        {t("composer.badgeTask")}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {attachError && (
            <p className="text-[11.5px] text-rose-300 px-1">{attachError}</p>
          )}

          {/* Contextual Next-Action Suggestions derived from Master's latest reply */}
          {!isWorking && !input.trim() && nextActions.length > 0 && (
            <div className="flex items-center gap-1.5 flex-wrap pb-1">
              <span className="inline-flex items-center gap-1 text-[11px] text-slate-500 mr-0.5 select-none">
                <Sparkles className="w-3 h-3 text-indigo-400/80" />
                {t("masterChat.nextActionsLabel")}
              </span>
              {nextActions.map((chip, idx) => (
                <button
                  key={`${chip.label}-${idx}`}
                  type="button"
                  title={
                    chip.send
                      ? t("masterChat.nextActionSendHint", {
                          prompt: chip.prompt,
                        })
                      : t("masterChat.nextActionFillHint", {
                          prompt: chip.prompt,
                        })
                  }
                  onClick={(e) => {
                    if (chip.send && !e.shiftKey) {
                      void handleSubmit(chip.prompt);
                    } else {
                      setInput(chip.prompt);
                      focusComposer();
                    }
                  }}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] text-indigo-200/95 bg-indigo-500/[0.09] hover:bg-indigo-500/[0.2] border border-indigo-400/25 hover:border-indigo-400/45 transition-colors cursor-pointer"
                >
                  <span>{chip.label}</span>
                  {chip.send && (
                    <ArrowUp className="w-3 h-3 opacity-60 rotate-45" />
                  )}
                </button>
              ))}
            </div>
          )}

          {/* Sleek Single-Entry Native Composer */}
          <div
            data-onboarding-target={ONBOARDING_TARGETS.COMPOSER_INPUT}
            className="rounded-2xl bg-[#131722] border border-white/[0.09] focus-within:border-indigo-500/55 focus-within:shadow-[0_0_0_3px_rgba(99,102,241,0.14)] transition-all overflow-hidden"
          >
            {attachments.length > 0 && (
              <div className="px-3 pt-2.5">
                <PendingAttachmentBar
                  items={attachments}
                  onRemove={(id) =>
                    setAttachments((prev) =>
                      prev.filter((x) => x.meta.id !== id)
                    )
                  }
                  onAddClick={handlePickImages}
                  uploading={uploadingImage}
                />
              </div>
            )}

            <textarea
              ref={textareaRef}
              rows={2}
              value={input}
              onChange={(e) => {
                const v = e.target.value;
                setInput(v);
                if (paletteDismissedFor !== null && v !== paletteDismissedFor) {
                  setPaletteDismissedFor(null);
                }
              }}
              onKeyDown={handleKeyDown}
              onPaste={handlePaste}
              placeholder={t("composer.placeholder")}
              className="w-full resize-none bg-transparent px-3.5 pt-3 pb-1.5 text-[13.5px] leading-[1.6] text-slate-100 placeholder:text-slate-500 focus:outline-none"
            />

            <div className="px-2.5 pb-2 pt-1 flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                <EngineConfigPopover
                  role="master"
                  providerId={masterProvider}
                  modelValue={masterModel}
                  providers={providers}
                  agyModels={models}
                  disabled={isWorking}
                  onChangeProvider={onChangeMasterProvider ?? (() => {})}
                  onChangeModel={onChangeMasterModel}
                />

                {onChangeDefaultWorkerProvider && (
                  <EngineConfigPopover
                    role="worker"
                    providerId={defaultWorkerProvider}
                    modelValue={workerModel}
                    modeValue={defaultWorkerMode}
                    providers={providers}
                    agyModels={models}
                    onChangeProvider={onChangeDefaultWorkerProvider}
                    onChangeModel={onChangeWorkerModel ?? (() => {})}
                    onChangeMode={onChangeWorkerMode}
                  />
                )}

                <button
                  type="button"
                  onClick={() => insertTrigger("@")}
                  disabled={isWorking || projects.length === 0}
                  title={t("composer.mentionProjectTitle")}
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                >
                  <AtSign className="w-3.5 h-3.5" />
                  <span className="hidden sm:inline">
                    {t("composer.mentionProject")}
                  </span>
                </button>

                <button
                  type="button"
                  onClick={() => insertTrigger("/")}
                  disabled={isWorking}
                  title={t("composer.slashMenuTitle")}
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                >
                  <Slash className="w-3.5 h-3.5" />
                  <span className="hidden sm:inline">
                    {t("composer.slashMenu")}
                  </span>
                </button>

                <button
                  type="button"
                  onClick={handlePickImages}
                  disabled={uploadingImage || isWorking}
                  title={t("composer.attachImageTitle")}
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                >
                  <ImagePlus className="w-3.5 h-3.5" />
                </button>

                {hasMessages && (
                  <ConfirmPopover
                    title={t("common.confirm.resetMasterTitle")}
                    description={t("common.confirm.resetMasterDesc")}
                    okText={t("common.confirm.resetMasterOk")}
                    cancelText={t("common.actions.cancel")}
                    onConfirm={onReset}
                    disabled={isWorking}
                  >
                    <button
                      type="button"
                      disabled={isWorking}
                      title={t("composer.newSessionTitle")}
                      className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11.5px] text-slate-500 hover:text-slate-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                    >
                      <RotateCcw className="w-3 h-3" />
                      <span className="hidden sm:inline">
                        {t("composer.newSession")}
                      </span>
                    </button>
                  </ConfirmPopover>
                )}
              </div>

              <div className="flex items-center gap-2 shrink-0">
                <span className="hidden md:inline text-[10.5px] text-slate-500 font-mono">
                  {t("composer.shortcutHint")}
                </span>
                {isWorking ? (
                  <button
                    type="button"
                    onClick={onCancelMaster}
                    title={t("composer.stopTurnTitle")}
                    className="w-8 h-8 rounded-full flex items-center justify-center bg-rose-500/20 text-rose-300 border border-rose-400/35 hover:bg-rose-500/30 transition-colors cursor-pointer"
                  >
                    <Square className="w-3 h-3 fill-current" />
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={() => void handleSubmit()}
                    disabled={!canSend}
                    title={t("composer.sendTitle")}
                    className="w-8 h-8 rounded-full flex items-center justify-center bg-indigo-500 hover:bg-indigo-400 text-white disabled:opacity-30 disabled:hover:bg-indigo-500 transition-colors cursor-pointer"
                  >
                    <ArrowUp className="w-4 h-4" />
                  </button>
                )}
              </div>
            </div>
          </div>
        </div>
      </div>
    );
  }
);

/* ============================================================================
 * Main Single-Canvas MasterChat Shell
 * ============================================================================ */
export const MasterChat: React.FC<MasterChatProps> = React.memo(
  ({
    messages,
    tasks,
    projects,
    busy,
    stream,
    trace,
    models,
    masterProvider = "agy",
    masterModel,
    providers = [],
    defaultWorkerProvider = "agy",
    workerModel = "",
    defaultWorkerMode = "turbo",
    widgetContext,
    nativeDropEnabled = true,
    onChangeMasterProvider,
    onChangeMasterModel,
    onChangeDefaultWorkerProvider,
    onChangeWorkerModel,
    onChangeWorkerMode,
    onSend,
    onCancelMaster,
    onReset,
    onInspectTask,
    onOpenTeamBoard,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    pendingApprovals = [],
    onResolveApproval,
    onQuickMerge,
    onArchiveTask,
    onQuoteTaskToMaster,
    prefillInput,
    onClearPrefill,
    onboardingSlot,
    onOpenOnboarding,
  }) => {
    const { t, locale } = useI18n();
    const [dragOver, setDragOver] = useState(false);
    const [sending, setSending] = useState(false);
    const [showScrollBottom, setShowScrollBottom] = useState(false);
    const [visibleCount, setVisibleCount] = useState(INITIAL_VISIBLE_MESSAGES);
    const [localPrefill, setLocalPrefill] = useState<string | undefined>(
      undefined
    );

    const scrollRef = useRef<HTMLDivElement>(null);
    const stickToBottomRef = useRef(true);

    const activeTasks = useMemo(
      () => tasks.filter((t) => t.status !== "archived"),
      [tasks]
    );
    const taskMap = useMemo(() => {
      const m = new Map<string, Task>();
      tasks.forEach((t) => m.set(t.id, t));
      return m;
    }, [tasks]);

    const nextActions = useMemo<NextActionChip[]>(() => {
      if (messages.length === 0) return [];
      const last = messages[messages.length - 1];
      if (last.role === "user") return [];
      const { actions } = parseMessageDirectives(last.content);
      if (actions.length > 0) return actions;
      return inferFallbackActions(last, taskMap, locale);
    }, [messages, taskMap, locale]);

    const hiddenCount = Math.max(0, messages.length - visibleCount);
    const visibleMessages = useMemo(
      () => (hiddenCount > 0 ? messages.slice(hiddenCount) : messages),
      [messages, hiddenCount]
    );

    const handleScroll = useCallback(() => {
      const el = scrollRef.current;
      if (!el) return;
      const dist = el.scrollHeight - el.scrollTop - el.clientHeight;
      const nearBottom = dist < 90;
      stickToBottomRef.current = nearBottom;
      setShowScrollBottom(
        !nearBottom && el.scrollHeight > el.clientHeight + 120
      );
    }, []);

    useEffect(() => {
      const el = scrollRef.current;
      if (!el || !stickToBottomRef.current) return;
      const raf = requestAnimationFrame(() => {
        el.scrollTop = el.scrollHeight;
      });
      return () => cancelAnimationFrame(raf);
    }, [messages.length, busy.busy, stream.text, trace.steps.length]);

    const scrollToBottom = useCallback(() => {
      const el = scrollRef.current;
      if (!el) return;
      stickToBottomRef.current = true;
      el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
      setShowScrollBottom(false);
    }, []);

    const handleBeforeSendScroll = useCallback(() => {
      stickToBottomRef.current = true;
    }, []);

    const handleQuickSend = useCallback(
      async (text: string) => {
        if (sending || busy.busy) return;
        stickToBottomRef.current = true;
        setSending(true);
        try {
          await onSend(text, []);
        } finally {
          setSending(false);
        }
      },
      [sending, busy.busy, onSend]
    );

    const handlePickFolderAndRegister = async () => {
      const dir = await api.pickDirectory();
      if (!dir) return;
      void handleQuickSend(
        locale === "en-US"
          ? `Connect local directory \`${dir}\` to my project list.`
          : `请把本地目录 \`${dir}\` 接入项目列表。`
      );
    };

    const starterPrompts = useMemo(() => {
      if (projects.length === 0) return [];
      const p0 = projects[0].name;
      const p1 = projects[1]?.name;
      return [
        {
          key: "p1",
          icon: <Compass className="w-4 h-4 text-sky-400" />,
          label: t("masterChat.starterReadonlyTitle", { project: p0 }),
          description: t("masterChat.starterReadonlyPrompt", { project: p0 }),
          autoSend: false,
        },
        {
          key: "p2",
          icon: <Zap className="w-4 h-4 text-amber-400" />,
          label: p1
            ? t("masterChat.starterParallelTitle", {
                projectA: p0,
                projectB: p1,
              })
            : t("masterChat.starterArchTitle", { project: p0 }),
          description: p1
            ? t("masterChat.starterParallelPrompt", {
                projectA: p0,
                projectB: p1,
              })
            : t("masterChat.starterArchPrompt", { project: p0 }),
          autoSend: false,
        },
        {
          key: "p3",
          icon: <SlidersHorizontal className="w-4 h-4 text-emerald-400" />,
          label: t("masterChat.starterOverviewTitle"),
          description: t("masterChat.starterOverviewPrompt"),
          autoSend: true,
        },
      ];
    }, [projects, t]);

    const isWorking = sending || busy.busy;
    const effectivePrefill = localPrefill ?? prefillInput;
    const clearEffectivePrefill = useCallback(() => {
      setLocalPrefill(undefined);
      onClearPrefill?.();
    }, [onClearPrefill]);

    return (
      <section
        onDragOver={(e) => {
          if (e.dataTransfer?.types?.includes("Files")) {
            e.preventDefault();
            setDragOver(true);
          }
        }}
        onDragLeave={(e) => {
          if (e.currentTarget === e.target) setDragOver(false);
        }}
        onDrop={(e) => {
          e.preventDefault();
          setDragOver(false);
        }}
        className="flex flex-col h-full min-h-0 bg-[#0b0e15] relative"
      >
        {dragOver && (
          <div className="absolute inset-0 z-30 bg-indigo-950/88 border-2 border-dashed border-indigo-400/70 flex flex-col items-center justify-center pointer-events-none gap-2">
            <div className="w-12 h-12 rounded-2xl bg-indigo-500/20 border border-indigo-400/40 flex items-center justify-center">
              <FolderPlus className="w-6 h-6 text-indigo-300" />
            </div>
            <p className="text-[14.5px] font-medium text-indigo-100">
              {t("masterChat.dropOverlayTitle")}
            </p>
            <p className="text-[12px] text-indigo-300/80">
              {t("masterChat.dropOverlayDesc")}
            </p>
          </div>
        )}

        {/* Centered Single-Canvas Message Stream */}
        <div
          ref={scrollRef}
          onScroll={handleScroll}
          data-onboarding-target={ONBOARDING_TARGETS.CHAT_CANVAS}
          className="flex-1 overflow-y-auto px-5 py-6 min-h-0 scroll-stable no-scroll-anchor"
        >
          <div className="max-w-[880px] mx-auto w-full space-y-5">
            {onboardingSlot}

            {messages.length === 0 ? (
              <div
                className={`${
                  onboardingSlot ? "py-3" : "min-h-[64vh] justify-center py-8"
                } flex flex-col max-w-xl mx-auto space-y-6`}
              >
                <div className="flex items-start gap-3.5">
                  <div className="w-11 h-11 rounded-2xl bg-gradient-to-br from-indigo-500 via-violet-500 to-sky-400 flex items-center justify-center shadow-[0_0_28px_rgba(99,102,241,0.35)] shrink-0">
                    <Sparkles className="w-5 h-5 text-white" />
                  </div>
                  <div>
                    <h2 className="text-[18px] font-semibold text-white">
                      {t("masterChat.welcomeTitle")}
                    </h2>
                    <p className="text-[13px] text-slate-400 mt-1 leading-relaxed">
                      {t("masterChat.welcomeDesc")}
                    </p>
                  </div>
                </div>

                {projects.length === 0 ? (
                  <div className="flex flex-wrap items-center gap-2.5">
                    <button
                      onClick={() =>
                        setLocalPrefill(t("composer.slash.add.template"))
                      }
                      className="inline-flex items-center gap-2 px-4 py-2.5 rounded-xl text-[13px] font-medium text-white bg-gradient-to-r from-indigo-500 to-violet-500 hover:from-indigo-400 hover:to-violet-400 shadow-[0_6px_24px_rgba(99,102,241,0.35)] transition-all cursor-pointer"
                    >
                      <Sparkles className="w-4 h-4" />
                      {t("masterChat.scanLocalReposBtn")}
                    </button>
                    <button
                      onClick={() => void handlePickFolderAndRegister()}
                      className="inline-flex items-center gap-2 px-4 py-2.5 rounded-xl text-[13px] font-medium text-slate-200 bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.09] transition-colors cursor-pointer"
                    >
                      <FolderPlus className="w-4 h-4 text-indigo-400" />
                      {t("masterChat.pickFolderBtn")}
                    </button>
                  </div>
                ) : (
                  <div className="space-y-2">
                    <p className="text-[11.5px] font-medium text-slate-500 px-1">
                      {t("masterChat.quickStartHint")}
                    </p>
                    {starterPrompts.map((p) => (
                      <button
                        key={p.key}
                        type="button"
                        onClick={() =>
                          p.autoSend
                            ? void handleQuickSend(p.description)
                            : setLocalPrefill(p.description)
                        }
                        className="w-full text-left flex items-start gap-3 p-3 rounded-xl bg-white/[0.03] hover:bg-white/[0.06] border border-white/[0.06] hover:border-indigo-400/30 transition-colors cursor-pointer"
                      >
                        <div className="mt-0.5 shrink-0">{p.icon}</div>
                        <div className="min-w-0">
                          <div className="text-[13px] font-medium text-slate-100">
                            {p.label}
                          </div>
                          <div className="text-[12px] text-slate-400 mt-0.5 line-clamp-1">
                            {p.description}
                          </div>
                        </div>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            ) : (
              <>
                {hiddenCount > 0 && (
                  <div className="flex justify-center pb-1">
                    <button
                      type="button"
                      onClick={() =>
                        setVisibleCount((c) => c + LOAD_MORE_STEP)
                      }
                      className="inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-[11.5px] text-slate-400 hover:text-indigo-200 bg-white/[0.04] hover:bg-indigo-500/15 border border-white/[0.07] transition-colors cursor-pointer"
                    >
                      <History className="w-3 h-3" />
                      {t("masterChat.loadEarlier", { count: hiddenCount })}
                    </button>
                  </div>
                )}

                {visibleMessages.map((msg) => (
                  <MasterMessageRow
                    key={msg.id}
                    msg={msg}
                    taskMap={taskMap}
                    widgetContext={widgetContext}
                    onInspectTask={onInspectTask}
                    onOpenTeamBoard={onOpenTeamBoard}
                    onStopTask={onStopTask}
                    onResumeTask={onResumeTask}
                    onQuickApprove={onQuickApprove}
                    onQuickMerge={onQuickMerge}
                    onArchiveTask={onArchiveTask}
                    onQuoteTaskToMaster={onQuoteTaskToMaster}
                  />
                ))}
              </>
            )}

            <MasterLiveSection
              isWorking={isWorking}
              busy={busy}
              stream={stream}
              trace={trace}
            />
          </div>
        </div>

        {/* Floating Scroll-to-Bottom Pill */}
        {showScrollBottom && (
          <button
            type="button"
            onClick={scrollToBottom}
            className="absolute bottom-[132px] right-6 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-[#181e30] text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-white transition-colors cursor-pointer"
          >
            <ArrowDown className="w-3 h-3" />
            {t("masterChat.latestMessages")}
          </button>
        )}

        {/* Real-time Interactive Worker Permission Approval Banner */}
        {onResolveApproval && pendingApprovals.length > 0 && (
          <ApprovalBanner
            approvals={pendingApprovals}
            onResolve={onResolveApproval}
            onInspectTask={onInspectTask}
          />
        )}

        {/* Isolated Zero-Lag Single-Entry Composer */}
        <MasterComposer
          projects={projects}
          activeTasks={activeTasks}
          models={models}
          masterProvider={masterProvider}
          masterModel={masterModel}
          providers={providers}
          defaultWorkerProvider={defaultWorkerProvider}
          workerModel={workerModel}
          defaultWorkerMode={defaultWorkerMode}
          hasMessages={messages.length > 0}
          isWorking={isWorking}
          nativeDropEnabled={nativeDropEnabled}
          nextActions={nextActions}
          prefillInput={effectivePrefill}
          onClearPrefill={clearEffectivePrefill}
          onChangeMasterProvider={onChangeMasterProvider}
          onChangeMasterModel={onChangeMasterModel}
          onChangeDefaultWorkerProvider={onChangeDefaultWorkerProvider}
          onChangeWorkerModel={onChangeWorkerModel}
          onChangeWorkerMode={onChangeWorkerMode}
          onSend={onSend}
          onCancelMaster={onCancelMaster}
          onReset={onReset}
          onSendingChange={setSending}
          onBeforeSendScroll={handleBeforeSendScroll}
          onDragOverChange={setDragOver}
          onOpenOnboarding={onOpenOnboarding}
        />
      </section>
    );
  }
);
