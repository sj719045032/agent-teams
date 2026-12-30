import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDown,
  Compass,
  FolderPlus,
  History,
  SlidersHorizontal,
  Sparkles,
  Zap,
} from "lucide-react";
import type {
  ApprovalDecisionAction,
  AutonomyLevel,
  MasterBusyEvent,
  MasterMessage,
  ModelInfo,
  PendingApproval,
  Project,
  ProviderBinaryStatus,
  Task,
} from "../types";
import { ApprovalBanner } from "./ApprovalBanner";
import { api } from "../lib/api";
import {
  selectActiveTeams,
  selectStandaloneTasks,
  useAppStore,
} from "../store/appStore";
import { isTaskUnarchived } from "../utils/status";
import { useI18n } from "../i18n";
import { ONBOARDING_TARGETS } from "./onboarding";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import {
  computeLatestEntityOwners,
  computeLatestSingletonOwners,
  type NextActionChip,
} from "./widgets/widgetDirectives";
import type { WidgetContext } from "./widgets/WidgetRegistry";
import {
  INITIAL_VISIBLE_MESSAGES,
  LOAD_MORE_STEP,
  resolveComposerNextActions,
} from "./masterChatUtils";
import { MasterLiveSection, MasterMessageRow } from "./MasterMessageRow";
import { BatonLogo } from "./BatonLogo";
import type { ComposerPrefill } from "./composer/mentionHelpers";
import type { ComposerQuote } from "./composer/messageQuote";
import { MasterComposer } from "./MasterComposer";
import { useStickyAutoScroll } from "../hooks/useStickyAutoScroll";

interface MasterChatProps {
  messages: MasterMessage[];
  tasks: Task[];
  projects: Project[];
  models: ModelInfo[];
  providers?: ProviderBinaryStatus[];
  defaultWorkerProvider?: string;
  workerModel?: string;
  defaultWorkerMode?: string;
  defaultAutonomyLevel?: AutonomyLevel;
  widgetContext: WidgetContext;
  nativeDropEnabled?: boolean;
  canEscCancelMaster?: boolean;
  onChangeDefaultWorkerProvider?: (provider: string) => void;
  onChangeWorkerModel?: (model: string) => void;
  onChangeWorkerMode?: (mode: string) => void;
  onChangeAutonomyLevel?: (level: AutonomyLevel) => void;
  onSend: (
    text: string,
    attachmentIds: string[],
    skillId?: string | null,
    quotedMessageId?: string | null,
    relatedTaskIds?: string[]
  ) => Promise<void>;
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
    answers?: Record<string, string[]>,
    overrides?: Record<string, unknown>
  ) => Promise<void>;
  onQuickMerge: (taskId: string) => void;
  onArchiveTask: (taskId: string, force?: boolean) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  prefillInput?: string | ComposerPrefill;
  onClearPrefill?: () => void;
  onboardingSlot?: React.ReactNode;
  onOpenOnboarding?: () => void;
  onOpenSettings?: () => void;
}

/* ============================================================================
 * Isolated Live Streaming Bridge (prevents root App & MasterChat token churn)
 * ============================================================================ */
const MasterLiveStreamSection = React.memo<{
  sending: boolean;
  onLiveUpdate: () => void;
}>(({ sending, onLiveUpdate }) => {
  const masterBusy = useAppStore((s) => s.masterBusy);
  const masterStatusText = useAppStore((s) => s.masterStatusText);
  const stream = useAppStore((s) => s.masterStream);
  const trace = useAppStore((s) => s.masterTrace);
  const busy = useMemo<MasterBusyEvent>(
    () => ({ busy: masterBusy, statusText: masterStatusText }),
    [masterBusy, masterStatusText]
  );

  useEffect(() => {
    onLiveUpdate();
  }, [masterBusy, stream.text, trace.steps.length, onLiveUpdate]);

  return (
    <MasterLiveSection
      isWorking={sending || masterBusy}
      busy={busy}
      stream={stream}
      trace={trace}
    />
  );
});

/* ============================================================================
 * Main Single-Canvas MasterChat Shell
 * ============================================================================ */
export const MasterChat: React.FC<MasterChatProps> = React.memo(
  ({
    messages,
    tasks,
    projects,
    models,
    providers = [],
    defaultWorkerProvider = "agy",
    workerModel = "",
    defaultWorkerMode = "turbo",
    defaultAutonomyLevel = "milestone",
    widgetContext,
    nativeDropEnabled = true,
    canEscCancelMaster = true,
    onChangeDefaultWorkerProvider,
    onChangeWorkerModel,
    onChangeWorkerMode,
    onChangeAutonomyLevel,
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
    onOpenSettings,
  }) => {
    const { t, locale } = useI18n();
    const masterBusy = useAppStore((s) => s.masterBusy);
    const [dragOver, setDragOver] = useState(false);
    const [sending, setSending] = useState(false);
    const [visibleCount, setVisibleCount] = useState(INITIAL_VISIBLE_MESSAGES);
    const [localPrefill, setLocalPrefill] = useState<string | undefined>(
      undefined
    );
    const [quotedMessage, setQuotedMessage] = useState<ComposerQuote | null>(
      null
    );
    const [highlightedMsgId, setHighlightedMsgId] = useState<string | null>(
      null
    );
    const highlightTimerRef = useRef<number | null>(null);
    const messagesRef = useRef(messages);
    messagesRef.current = messages;
    const clearQuotedMessage = useCallback(() => {
      setQuotedMessage(null);
    }, []);

    const quickSendingRef = useRef(false);
    const {
      scrollContainerRef,
      contentContainerRef,
      scrollElRef,
      handleScroll,
      showScrollToBottom,
      scrollToBottom,
      engageSticky,
      disengageSticky,
      scheduleStickToBottom,
    } = useStickyAutoScroll();

    const activeTasks = useMemo(
      () => selectStandaloneTasks(tasks).filter(isTaskUnarchived),
      [tasks]
    );
    const taskMap = useMemo(() => {
      const m = new Map<string, Task>();
      tasks.forEach((t) => m.set(t.id, t));
      return m;
    }, [tasks]);

    const teams = useAppStore((s) => s.teams);
    const skills = useAppStore((s) => s.skills);
    const activeTeams = useMemo(() => selectActiveTeams(teams), [teams]);
    const teamMap = useMemo(() => {
      const m = new Map<string, (typeof teams)[number]>();
      teams.forEach((d) => m.set(d.team.id, d));
      return m;
    }, [teams]);

    const nextActions = useMemo<NextActionChip[]>(
      () => resolveComposerNextActions(messages, taskMap, teams, locale),
      [messages, taskMap, teams, locale]
    );

    const hiddenCount = Math.max(0, messages.length - visibleCount);
    const visibleMessages = useMemo(
      () => (hiddenCount > 0 ? messages.slice(hiddenCount) : messages),
      [messages, hiddenCount]
    );

    const latestSingletonOwners = useMemo(
      () => computeLatestSingletonOwners(messages, taskMap, teamMap),
      [messages, taskMap, teamMap]
    );

    const latestEntityOwners = useMemo(
      () => computeLatestEntityOwners(messages, taskMap, teamMap),
      [messages, taskMap, teamMap]
    );

    useEffect(() => {
      return () => {
        if (highlightTimerRef.current !== null) {
          window.clearTimeout(highlightTimerRef.current);
        }
      };
    }, []);

    const handleJumpToMessage = useCallback(
      (msgId: string) => {
        const all = messagesRef.current;
        const msgIndex = all.findIndex((m) => m.id === msgId);
        if (msgIndex === -1) return;

        const scrollAndPulse = () => {
          const container = scrollElRef.current;
          if (!container) return;
          const escaped =
            typeof CSS !== "undefined" && typeof CSS.escape === "function"
              ? CSS.escape(msgId)
              : msgId.replace(/["\\]/g, "\\$&");
          const target = container.querySelector<HTMLElement>(
            `[data-msg-id="${escaped}"]`
          );
          if (!target) return;
          disengageSticky();
          target.scrollIntoView({ behavior: "smooth", block: "center" });
          setHighlightedMsgId(msgId);
          if (highlightTimerRef.current !== null) {
            window.clearTimeout(highlightTimerRef.current);
          }
          highlightTimerRef.current = window.setTimeout(() => {
            setHighlightedMsgId((cur) => (cur === msgId ? null : cur));
            highlightTimerRef.current = null;
          }, 1500);
        };

        const requiredVisible = all.length - msgIndex + 4;
        if (requiredVisible > visibleCount) {
          setVisibleCount(requiredVisible);
          requestAnimationFrame(() => {
            requestAnimationFrame(scrollAndPulse);
          });
        } else {
          scrollAndPulse();
        }
      },
      [disengageSticky, scrollElRef, visibleCount]
    );

    useEffect(() => {
      scheduleStickToBottom();
    }, [messages.length, masterBusy, scheduleStickToBottom]);

    const handleQuickSend = useCallback(
      async (text: string) => {
        if (sending || masterBusy || quickSendingRef.current) return;
        quickSendingRef.current = true;
        engageSticky();
        setSending(true);
        try {
          await onSend(text, []);
        } finally {
          quickSendingRef.current = false;
          setSending(false);
        }
      },
      [sending, masterBusy, onSend, engageSticky]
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

    const isWorking = sending || masterBusy;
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
        className="flex flex-col h-full min-h-0 bg-chrome bg-[radial-gradient(ellipse_70%_38%_at_50%_0%,rgba(99,102,241,0.048),transparent_72%)] relative"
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
          ref={scrollContainerRef}
          onScroll={handleScroll}
          data-onboarding-target={ONBOARDING_TARGETS.CHAT_CANVAS}
          className="flex-1 overflow-y-auto px-5 py-6 min-h-0 scroll-stable no-scroll-anchor"
        >
          <div
            ref={contentContainerRef}
            className="max-w-[960px] xl:max-w-[1120px] 2xl:max-w-[1280px] mx-auto w-full space-y-5"
          >
            {onboardingSlot}

            {messages.length === 0 ? (
              <div
                className={`${
                  onboardingSlot ? "py-3" : "min-h-[64vh] justify-center py-8"
                } flex flex-col max-w-xl mx-auto space-y-6`}
              >
                <div className="flex items-start gap-3.5">
                  <BatonLogo className="w-11 h-11 shrink-0 drop-shadow-[0_4px_20px_rgba(99,102,241,0.35)]" />
                  <div>
                    <h2 className="text-[18px] font-semibold text-slate-100">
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
                        setLocalPrefill(t("composer.scanReposTemplate"))
                      }
                      className="inline-flex items-center gap-2 px-4 py-2.5 rounded-xl text-[13px] font-medium text-white bg-gradient-to-r from-indigo-500 to-violet-500 hover:from-indigo-400 hover:to-violet-400 shadow-[0_6px_24px_rgba(99,102,241,0.35)] transition-all cursor-pointer"
                    >
                      <Sparkles className="w-4 h-4" />
                      {t("masterChat.scanLocalReposBtn")}
                    </button>
                    <button
                      onClick={() => void handlePickFolderAndRegister()}
                      className="inline-flex items-center gap-2 px-4 py-2.5 rounded-xl text-[13px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer"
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
                        className="w-full text-left flex items-start gap-3 p-3 rounded-xl bg-tint-subtle hover:bg-tint border border-line-subtle hover:border-indigo-400/30 transition-colors cursor-pointer"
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
                      className="inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-[11.5px] text-slate-400 hover:text-indigo-200 bg-tint hover:bg-indigo-500/15 border border-line-subtle transition-colors cursor-pointer"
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
                    projects={projects}
                    allTasks={tasks}
                    allTeams={teams}
                    skills={skills}
                    taskMap={taskMap}
                    teamMap={teamMap}
                    widgetContext={widgetContext}
                    latestSingletonOwners={latestSingletonOwners}
                    latestEntityOwners={latestEntityOwners}
                    highlighted={highlightedMsgId === msg.id}
                    onJumpToMessage={handleJumpToMessage}
                    onInspectTask={onInspectTask}
                    onOpenTeamBoard={onOpenTeamBoard}
                    onStopTask={onStopTask}
                    onResumeTask={onResumeTask}
                    onQuickApprove={onQuickApprove}
                    onQuickMerge={onQuickMerge}
                    onArchiveTask={onArchiveTask}
                    onQuoteTaskToMaster={onQuoteTaskToMaster}
                    onQuoteMessage={setQuotedMessage}
                  />
                ))}
              </>
            )}

            <MasterLiveStreamSection
              sending={sending}
              onLiveUpdate={scheduleStickToBottom}
            />
          </div>
        </div>

        {/* Floating Scroll-to-Bottom Pill */}
        {showScrollToBottom && (
          <button
            type="button"
            onClick={() => scrollToBottom({ smooth: true })}
            className="absolute bottom-[132px] right-6 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-elevated text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-slate-100 transition-colors cursor-pointer"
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
          activeTeams={activeTeams}
          activeTasks={activeTasks}
          models={models}
          providers={providers}
          defaultWorkerProvider={defaultWorkerProvider}
          workerModel={workerModel}
          defaultWorkerMode={defaultWorkerMode}
          defaultAutonomyLevel={defaultAutonomyLevel}
          hasMessages={messages.length > 0}
          isWorking={isWorking}
          nativeDropEnabled={nativeDropEnabled}
          canEscCancelMaster={canEscCancelMaster}
          nextActions={nextActions}
          prefillInput={effectivePrefill}
          onClearPrefill={clearEffectivePrefill}
          quotedMessage={quotedMessage}
          onClearQuote={clearQuotedMessage}
          onJumpToMessage={handleJumpToMessage}
          onChangeDefaultWorkerProvider={onChangeDefaultWorkerProvider}
          onChangeWorkerModel={onChangeWorkerModel}
          onChangeWorkerMode={onChangeWorkerMode}
          onChangeAutonomyLevel={onChangeAutonomyLevel}
          onSend={onSend}
          onCancelMaster={onCancelMaster}
          onReset={onReset}
          onSendingChange={setSending}
          onBeforeSendScroll={engageSticky}
          onDragOverChange={setDragOver}
          onOpenOnboarding={onOpenOnboarding}
          onOpenSettings={onOpenSettings}
        />
      </section>
    );
  }
);
