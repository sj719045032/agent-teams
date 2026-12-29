import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  ArrowDown,
  ArrowLeft,
  CheckCircle2,
  Clock,
  Code2,
  CornerDownLeft,
  ExternalLink,
  FileDiff,
  FilePenLine,
  FileText,
  FolderOpen,
  GitBranch,
  GitMerge,
  GitPullRequest,
  Loader2,
  Lock,
  Maximize2,
  Minimize2,
  MoreHorizontal,
  Network,
  PanelRight,
  Paperclip,
  PauseCircle,
  Pencil,
  Play,
  RefreshCw,
  ScrollText,
  Send,
  ShieldCheck,
  Sparkles,
  Square,
  Terminal,
  Trash2,
  Upload,
  Users,
  X,
  XCircle,
  Zap,
} from "lucide-react";
import type {
  CreatePrResult,
  DiffResult,
  NativeMultiAgentSnapshot,
  ProviderBinaryStatus,
  QueuedTaskFollowup,
  Task,
  TaskEvent,
  TaskGitContext,
} from "../types";
import { api } from "../lib/api";
import {
  appStoreActions,
  formatTaskProjectLabel,
  isWorkspaceTask,
  useAppStore,
} from "../store/appStore";
import { formatDuration } from "../lib/format";
import { useI18n } from "../i18n";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
import { AgentTimeline } from "./AgentTimeline";
import { TaskChangesPanel } from "./TaskChangesPanel";
import { VerificationReceiptBadge } from "./VerificationReceiptBadge";
import { CreatePrPopover, UpdatePrPopover } from "./CreatePrPopover";
import { NativeSwarmPanel } from "./NativeSwarmPanel";
import { ConfirmPopover } from "./ConfirmPopover";
import { StepActivityText } from "./StepActivityText";
import { SlideDrawer } from "./SlideDrawer";
import { PendingAttachmentBar } from "./AttachmentStrip";
import { useImageAttachments } from "../hooks/useImageAttachments";
import { useStickyAutoScroll } from "../hooks/useStickyAutoScroll";
import {
  KNOWN_PROVIDERS,
  ProviderBadge,
  getProviderActiveButtonStyle,
  normalizeProviderId,
} from "./ProviderBadge";
import { RunLocationBadge, formatCompactWorkdir } from "./RunLocationBadge";

const EMPTY_QUEUED_FOLLOWUPS: QueuedTaskFollowup[] = [];

export type ArtifactTab = "summary" | "timeline" | "swarm" | "diff";

export type PlanFollowupTarget =
  | "plan"
  | "writable_in_place"
  | "writable_worktree";

export function resolveWritableUpgradeMode(
  defaultWorkerMode: string | null | undefined
): "accept-edits" | "auto" | "turbo" {
  const normalized = (defaultWorkerMode || "").trim().toLowerCase();
  if (normalized === "turbo") return "turbo";
  if (normalized === "auto") return "auto";
  return "accept-edits";
}

export function resolveLatestTaskOutput(
  liveStreamText: string,
  finalSummary: string | null | undefined,
  events: TaskEvent[]
): string {
  if (liveStreamText.trim()) return liveStreamText;
  for (let i = events.length - 1; i >= 0; i--) {
    const ev = events[i];
    if (
      (ev.eventType === "done" || ev.stepType === "agent_response") &&
      ev.content.trim()
    ) {
      return ev.content;
    }
  }
  return finalSummary?.trim() ? finalSummary : "";
}

/**
 * Isolated copy button subscribing to live task stream so token updates never
 * re-render the surrounding 1,900-line `TaskArtifactDrawer` shell.
 */
const TaskOutputCopyButton: React.FC<{
  taskId: string;
  finalSummary: string | null | undefined;
  events: TaskEvent[];
  label: string;
}> = React.memo(({ taskId, finalSummary, events, label }) => {
  const liveStreamText = useAppStore((s) => s.taskStreams[taskId] ?? "");
  const latestOutputText = useMemo(
    () => resolveLatestTaskOutput(liveStreamText, finalSummary, events),
    [liveStreamText, finalSummary, events]
  );
  if (!latestOutputText) return null;
  return <CopyButton text={latestOutputText} label={label} />;
});

/**
 * Isolated Summary tab panel subscribing to live task stream only while active.
 */
const TaskSummaryPanel: React.FC<{
  task: Task;
  events: TaskEvent[];
  isRunning: boolean;
  onSwitchToTimeline: () => void;
}> = React.memo(({ task, events, isRunning, onSwitchToTimeline }) => {
  const { t, formatRelativeTime } = useI18n();
  const liveStreamText = useAppStore((s) => s.taskStreams[task.id] ?? "");
  const latestOutputText = useMemo(
    () => resolveLatestTaskOutput(liveStreamText, task.finalSummary, events),
    [liveStreamText, task.finalSummary, events]
  );

  if (!latestOutputText) {
    return (
      <div className="h-full flex flex-col items-center justify-center text-center text-slate-500 py-16 space-y-2">
        {isRunning ? (
          <>
            <Loader2 className="w-5 h-5 animate-spin text-indigo-400" />
            <div className="text-[13px] text-slate-300 max-w-md px-4 flex justify-center">
              <StepActivityText
                text={task.latestStepText}
                kind={task.latestStepKind}
                fallback={t("artifactDrawer.runningNoSummary")}
              />
            </div>
            <button
              onClick={onSwitchToTimeline}
              className="text-[12px] text-indigo-300 hover:underline cursor-pointer"
            >
              {t("artifactDrawer.switchToTimeline")}
            </button>
          </>
        ) : (
          <p className="text-[13px]">{t("artifactDrawer.noSummary")}</p>
        )}
      </div>
    );
  }

  return (
    <div className="w-full max-w-[1160px] mx-auto">
      <div className="flex items-center justify-between mb-3 text-[11px] text-slate-500">
        <span className="inline-flex items-center gap-1.5">
          <Sparkles className="w-3.5 h-3.5 text-indigo-400" />
          {isRunning
            ? t("artifactDrawer.livePreview")
            : t("artifactDrawer.finalOutput")}
        </span>
        <span>
          {t("artifactDrawer.updatedAt", {
            time: formatRelativeTime(task.lastActivityAt),
          })}
        </span>
      </div>
      <div className="rounded-2xl border border-line-subtle bg-card p-5">
        <MarkdownBlock
          content={latestOutputText}
          isStreaming={Boolean(liveStreamText && isRunning)}
          baseDir={task.workdir}
        />
      </div>
    </div>
  );
});

interface TaskArtifactDrawerProps {
  task: Task;
  events: TaskEvent[];
  initialTab?: ArtifactTab;
  stacked?: boolean;
  pinned?: boolean;
  nativeDropEnabled?: boolean;
  onTogglePin?: () => void;
  providers?: ProviderBinaryStatus[];
  onClose: () => void;
  onBackToTeam?: () => void;
  onSwitchToTask?: (taskId: string, tab?: ArtifactTab) => void;
  onRefreshEvents: (taskId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onChangeTaskProvider?: (taskId: string, provider: string) => Promise<void> | void;
  onOpenTeamBoard?: (teamId: string) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onArchiveTask: (taskId: string) => void;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteToMaster: (task: Task, hint?: string) => void;
}

export const TaskArtifactDrawer: React.FC<TaskArtifactDrawerProps> = ({
  task,
  events,
  initialTab,
  stacked = false,
  pinned = false,
  nativeDropEnabled = true,
  onTogglePin,
  providers = [],
  onClose,
  onBackToTeam,
  onSwitchToTask,
  onRefreshEvents,
  onStopTask,
  onResumeTask,
  onChangeTaskProvider,
  onOpenTeamBoard,
  onQuickApprove,
  onQuickMerge,
  onArchiveTask,
  onUnarchiveTask,
  onDeleteTask,
  onQuoteToMaster,
}) => {
  const { t } = useI18n();
  const defaultWorkerMode = useAppStore((s) => s.settings.defaultWorkerMode);
  const teamPeerTasks = useAppStore((s) =>
    task.teamId
      ? s.teams.find((tm) => tm.team.id === task.teamId)?.members
      : undefined
  );
  const isPlanMode = (task.mode || "").trim().toLowerCase() === "plan";
  const targetWritableMode = useMemo(
    () => resolveWritableUpgradeMode(defaultWorkerMode),
    [defaultWorkerMode]
  );
  const targetWritableModeLabel = useMemo(() => {
    if (targetWritableMode === "turbo") return t("approval.modeTurbo");
    if (targetWritableMode === "auto") return t("approval.modeAuto");
    return t("approval.modeAcceptEdits");
  }, [targetWritableMode, t]);
  const isRunning = task.status === "running" || task.status === "queued";
  const isStandby = task.status === "standby";
  const isWaiting = task.status === "waiting_input";
  const isError = task.status === "error";
  const isDone = task.status === "done";
  const isStopped = task.status === "stopped";
  const isArchived = task.status === "archived";
  const hasDiff =
    task.diffFilesCount > 0 || task.diffAdditions > 0 || task.diffDeletions > 0;

  const [tab, setTab] = useState<ArtifactTab>(() => {
    if (initialTab) return initialTab;
    if (isRunning) return "timeline";
    return "summary";
  });
  const [expanded, setExpanded] = useState<boolean>(false);
  const [diff, setDiff] = useState<DiffResult | null>(null);
  const [diffLoading, setDiffLoading] = useState(false);
  const [nativeSwarm, setNativeSwarm] =
    useState<NativeMultiAgentSnapshot | null>(null);
  const [swarmLoading, setSwarmLoading] = useState(false);
  const [creatingPr, setCreatingPr] = useState(false);
  const [updatingPr, setUpdatingPr] = useState(false);
  const [prResult, setPrResult] = useState<CreatePrResult | null>(null);
  const [gitCtx, setGitCtx] = useState<TaskGitContext | null>(null);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [merging, setMerging] = useState(false);
  const [delivering, setDelivering] = useState(false);
  const [pushing, setPushing] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const [followupInput, setFollowupInput] = useState("");
  const [planFollowupTarget, setPlanFollowupTarget] =
    useState<PlanFollowupTarget>("plan");
  const [sendingFollowup, setSendingFollowup] = useState(false);
  const [steerKeyHeld, setSteerKeyHeld] = useState(false);
  const [steeringFollowupId, setSteeringFollowupId] = useState<string | null>(
    null
  );
  const [switchingProvider, setSwitchingProvider] = useState(false);
  const queuedFollowups = useAppStore(
    (s) => s.taskQueuedFollowups[task.id] ?? EMPTY_QUEUED_FOLLOWUPS
  );
  const [feedback, setFeedback] = useState<{
    type: "ok" | "err";
    text: string;
  } | null>(null);
  const [nowTs, setNowTs] = useState(() => Date.now());
  const drawerContainerRef = useRef<HTMLDivElement>(null);
  const {
    scrollContainerRef,
    contentContainerRef,
    handleScroll: handleContentScroll,
    showScrollToBottom,
    scrollToBottom,
    engageSticky,
  } = useStickyAutoScroll({
    resetKey: `${task.id}:${tab}`,
    enabled: tab === "timeline" || tab === "summary",
  });
  const moreMenuRef = useRef<HTMLDivElement>(null);
  const titleInputRef = useRef<HTMLInputElement>(null);
  const titleCommitGuardRef = useRef(false);
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState(task.title);
  const [savingTitle, setSavingTitle] = useState(false);
  const swarmReqSeqRef = useRef(0);
  const gitCtxReqSeqRef = useRef(0);
  const diffReqSeqRef = useRef(0);
  const prevTaskIdRef = useRef(task.id);

  const imageAttachments = useImageAttachments({
    disabled: isArchived || sendingFollowup,
    nativeDropEnabled: nativeDropEnabled && !isArchived,
    dropTargetRef: pinned ? drawerContainerRef : undefined,
    resetKey: task.id,
  });

  const loadNativeSwarm = useCallback(
    async (showSpinner = false) => {
      const reqSeq = ++swarmReqSeqRef.current;
      if (showSpinner) setSwarmLoading(true);
      try {
        const snap = await api.getTaskNativeSwarm(task.id);
        if (reqSeq !== swarmReqSeqRef.current) return;
        const valid = snap && snap.agents.length > 0 ? snap : null;
        setNativeSwarm(valid);
        if (!valid) {
          setTab((prev) => (prev === "swarm" ? "summary" : prev));
        }
      } catch {
        if (reqSeq !== swarmReqSeqRef.current) return;
        setNativeSwarm(null);
        setTab((prev) => (prev === "swarm" ? "summary" : prev));
      } finally {
        if (showSpinner && reqSeq === swarmReqSeqRef.current) {
          setSwarmLoading(false);
        }
      }
    },
    [task.id]
  );

  const loadGitContext = useCallback(async () => {
    const reqSeq = ++gitCtxReqSeqRef.current;
    try {
      const ctx = await api.getTaskGitContext(task.id);
      if (reqSeq !== gitCtxReqSeqRef.current) return;
      setGitCtx(ctx);
    } catch {
      if (reqSeq !== gitCtxReqSeqRef.current) return;
      setGitCtx(null);
    }
  }, [task.id]);

  const startTitleRename = useCallback(() => {
    setTitleDraft(task.title);
    titleCommitGuardRef.current = false;
    setEditingTitle(true);
    requestAnimationFrame(() => {
      const el = titleInputRef.current;
      if (!el) return;
      el.focus();
      el.select();
    });
  }, [task.title]);

  const cancelTitleRename = useCallback(() => {
    titleCommitGuardRef.current = true;
    setEditingTitle(false);
    setTitleDraft(task.title);
  }, [task.title]);

  const commitTitleRename = useCallback(async () => {
    if (titleCommitGuardRef.current || savingTitle) return;
    titleCommitGuardRef.current = true;
    const normalized = titleDraft.trim().replace(/\s+/g, " ");
    setEditingTitle(false);
    if (!normalized || normalized === task.title) {
      setTitleDraft(task.title);
      return;
    }
    setSavingTitle(true);
    try {
      await api.renameTask(task.id, normalized);
    } catch (e) {
      setTitleDraft(task.title);
      appStoreActions.pushToast({
        type: "error",
        text: String(e),
      });
    } finally {
      setSavingTitle(false);
    }
  }, [savingTitle, task.id, task.title, titleDraft]);

  useEffect(() => {
    if (prevTaskIdRef.current !== task.id) {
      prevTaskIdRef.current = task.id;
      diffReqSeqRef.current += 1;
      setEditingTitle(false);
      setTitleDraft(task.title);
      setDiff(null);
      setDiffLoading(false);
      setNativeSwarm(null);
      setPrResult(null);
      setGitCtx(null);
      setMoreMenuOpen(false);
      setFeedback(null);
      setFollowupInput("");
      setPlanFollowupTarget("plan");
    }
    void loadNativeSwarm(false);
    let active = true;
    void api
      .listQueuedTaskFollowups(task.id)
      .then((items) => {
        if (active) {
          appStoreActions.setTaskQueuedFollowups(task.id, items);
        }
      })
      .catch(() => {});
    void api
      .listTaskVerifications(task.id)
      .then((receipts) => {
        if (active) {
          appStoreActions.setTaskVerifications(task.id, receipts);
        }
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [task.id, loadNativeSwarm]);

  useEffect(() => {
    if (!isRunning || isArchived) {
      setSteerKeyHeld(false);
      return;
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey) {
        setSteerKeyHeld(true);
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (!e.metaKey && !e.ctrlKey) {
        setSteerKeyHeld(false);
      }
    };
    const onBlur = () => setSteerKeyHeld(false);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", onBlur);
    };
  }, [isRunning, isArchived]);

  useEffect(() => {
    if (!isPlanMode && planFollowupTarget !== "plan") {
      setPlanFollowupTarget("plan");
    }
  }, [isPlanMode, planFollowupTarget]);

  useEffect(() => {
    void loadGitContext();
  }, [loadGitContext, task.status, task.prUrl]);

  useEffect(() => {
    if (!moreMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      if (moreMenuRef.current?.contains(target)) return;
      if (target?.closest?.('[data-confirm-popover="true"]')) return;
      setMoreMenuOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        setMoreMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [moreMenuOpen]);

  useEffect(() => {
    if (!isRunning) return;
    const timer = setInterval(() => {
      void loadNativeSwarm(false);
    }, 2500);
    return () => clearInterval(timer);
  }, [isRunning, loadNativeSwarm]);

  useEffect(() => {
    if (!isRunning) return;
    const t = setInterval(() => setNowTs(Date.now()), 5000);
    return () => clearInterval(t);
  }, [isRunning]);

  const loadDiff = useCallback(async () => {
    const reqSeq = ++diffReqSeqRef.current;
    setDiffLoading(true);
    try {
      const res = await api.getTaskDiff(task.id);
      if (reqSeq !== diffReqSeqRef.current) return;
      setDiff(res);
    } catch {
      if (reqSeq !== diffReqSeqRef.current) return;
      setDiff(null);
    } finally {
      if (reqSeq === diffReqSeqRef.current) {
        setDiffLoading(false);
      }
    }
  }, [task.id]);

  useEffect(() => {
    if (tab === "diff") {
      void loadDiff();
    }
  }, [tab, loadDiff]);

  const elapsed = formatDuration(
    task.createdAt,
    isRunning ? nowTs : task.updatedAt ?? task.lastActivityAt
  );

  const handleSwitchTab = (next: ArtifactTab) => {
    setTab(next);
  };

  const effectiveBaseBranch =
    task.baseBranch || gitCtx?.defaultBaseBranch || "HEAD";
  const hasRemote = gitCtx ? gitCtx.hasRemote : true;
  const activePrUrl =
    prResult && !prResult.usedFallbackUrl
      ? prResult.prUrl
      : task.prUrl || null;
  const isPrMerged = gitCtx?.prState === "merged";

  const hasFeatureBranch = Boolean(
    task.branchName && task.branchName !== effectiveBaseBranch
  );
  const hasAnyChanges = hasDiff || (diff?.files?.length ?? 0) > 0;
  const canCreatePr =
    task.isolationType === "worktree" &&
    !isRunning &&
    hasFeatureBranch &&
    (hasAnyChanges || isDone);
  const canMerge =
    task.isolationType === "worktree" && !isRunning && hasAnyChanges;
  const canDirectPush =
    hasRemote &&
    !isRunning &&
    !isStandby &&
    !canCreatePr &&
    task.isolationType === "direct";
  const pushTargetBranch = task.branchName || effectiveBaseBranch;

  const handleDirectPush = async () => {
    setPushing(true);
    setFeedback(null);
    try {
      const res = await api.pushTaskBranch(task.id);
      setFeedback({ type: "ok", text: res.message });
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setPushing(false);
    }
  };

  const handleCreatePr = async (options: {
    title: string;
    draft: boolean;
    baseBranch: string;
  }) => {
    setCreatingPr(true);
    setFeedback(null);
    try {
      const res = await api.createTaskPr(task.id, {
        title: options.title,
        draft: options.draft,
        baseBranch:
          options.baseBranch && options.baseBranch !== "HEAD"
            ? options.baseBranch
            : undefined,
      });
      setPrResult(res);
      if (res.prUrl) {
        api.openExternalUrl(res.prUrl).catch(() => {});
      }
      void loadDiff();
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setCreatingPr(false);
    }
  };

  const handleUpdatePr = async (commitMessage?: string) => {
    setUpdatingPr(true);
    setFeedback(null);
    try {
      const res = await api.updateTaskPr(task.id, commitMessage);
      setFeedback({ type: "ok", text: res.message });
      void loadDiff();
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setUpdatingPr(false);
    }
  };

  const handleMerge = async () => {
    setMerging(true);
    setFeedback(null);
    try {
      await onQuickMerge(task.id);
      void loadDiff();
      void loadGitContext();
    } finally {
      setMerging(false);
    }
  };

  const handleAtomicMergeAndCleanup = async () => {
    if (delivering) return;
    setDelivering(true);
    setFeedback(null);
    try {
      const outcome = await api.deliverTask(
        task.id,
        "merge_and_cleanup",
        true
      );
      if (outcome.downgradedReason) {
        const msg = t("delivery.downgradedNotice", {
          reason: outcome.downgradedReason,
        });
        setFeedback({ type: "err", text: msg });
        appStoreActions.pushToast({ type: "info", text: msg });
      } else if (outcome.merged) {
        const msg = outcome.cleanedUp
          ? t("delivery.mergedAndCleanedToast")
          : t("delivery.mergedOnlyToast");
        setFeedback({ type: "ok", text: msg });
        appStoreActions.pushToast({ type: "success", text: msg });
      }
      void loadDiff();
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
      appStoreActions.pushToast({ type: "error", text: String(e) });
    } finally {
      setDelivering(false);
    }
  };

  const effectivePlanTarget: PlanFollowupTarget = isPlanMode
    ? planFollowupTarget
    : "plan";
  const isSteerMode = isRunning && steerKeyHeld;

  const handleSendFollowup = async (opts?: { steerNow?: boolean }) => {
    const text = followupInput.trim();
    const attIds = imageAttachments.attachmentIds;
    const allowEmptyForUpgrade = !isRunning && effectivePlanTarget !== "plan";
    if (
      (!text && attIds.length === 0 && !allowEmptyForUpgrade) ||
      isArchived ||
      sendingFollowup ||
      imageAttachments.uploading
    ) {
      return;
    }
    engageSticky();
    setSendingFollowup(true);
    setFeedback(null);
    try {
      if (isRunning && !opts?.steerNow) {
        const effectiveMessage = text || t("artifactDrawer.imageOnlyFallback");
        const updated = await api.queueTaskFollowup(
          task.id,
          effectiveMessage,
          attIds
        );
        appStoreActions.setTaskQueuedFollowups(task.id, updated);
        setFollowupInput("");
        imageAttachments.clearAttachments();
      } else if (isRunning && opts?.steerNow) {
        const effectiveMessage = text || t("artifactDrawer.imageOnlyFallback");
        await api.sendToTask(
          task.id,
          effectiveMessage,
          undefined,
          false,
          undefined,
          attIds
        );
        setFollowupInput("");
        imageAttachments.clearAttachments();
        if (tab === "diff") {
          setTab("timeline");
        }
        onRefreshEvents(task.id);
      } else if (effectivePlanTarget === "writable_worktree") {
        const effectiveMessage =
          text || t("artifactDrawer.planUpgrade.defaultWorktreePrompt");
        const created = await api.promoteTaskToWorktree(task.id, {
          instruction: effectiveMessage,
          overrideMode: targetWritableMode,
          attachmentIds: attIds,
        });
        setFollowupInput("");
        setPlanFollowupTarget("plan");
        imageAttachments.clearAttachments();
        appStoreActions.pushToast({
          type: "success",
          text: t("artifactDrawer.planUpgrade.worktreePromotedToast", {
            title: created.title,
          }),
        });
        if (onSwitchToTask) {
          onSwitchToTask(created.id, "timeline");
        } else {
          onRefreshEvents(task.id);
        }
      } else if (effectivePlanTarget === "writable_in_place") {
        const effectiveMessage =
          text || t("artifactDrawer.planUpgrade.defaultInPlacePrompt");
        await api.sendToTask(
          task.id,
          effectiveMessage,
          targetWritableMode,
          false,
          undefined,
          attIds
        );
        setFollowupInput("");
        setPlanFollowupTarget("plan");
        imageAttachments.clearAttachments();
        if (tab === "diff") {
          setTab("timeline");
        }
        onRefreshEvents(task.id);
      } else {
        const effectiveMessage = text || t("artifactDrawer.imageOnlyFallback");
        await api.sendToTask(
          task.id,
          effectiveMessage,
          undefined,
          false,
          undefined,
          attIds
        );
        setFollowupInput("");
        imageAttachments.clearAttachments();
        if (tab === "diff") {
          setTab("timeline");
        }
        onRefreshEvents(task.id);
      }
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setSendingFollowup(false);
    }
  };

  const handleCancelQueuedFollowup = async (followupId: string) => {
    try {
      const updated = await api.cancelQueuedTaskFollowup(task.id, followupId);
      appStoreActions.setTaskQueuedFollowups(task.id, updated);
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    }
  };

  const handleSteerQueuedNow = async (followupId: string) => {
    if (steeringFollowupId) return;
    setSteeringFollowupId(followupId);
    setFeedback(null);
    engageSticky();
    try {
      await api.sendQueuedTaskFollowupNow(task.id, followupId);
      if (tab === "diff") {
        setTab("timeline");
      }
      onRefreshEvents(task.id);
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setSteeringFollowupId(null);
    }
  };

  const handleCleanupWorktree = async () => {
    setCleaning(true);
    setFeedback(null);
    try {
      const msg = await api.cleanupTaskWorktree(task.id, true);
      setFeedback({ type: "ok", text: msg });
      void loadDiff();
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setCleaning(false);
    }
  };

  return (
    <SlideDrawer
      width={
        pinned
          ? stacked
            ? "44vw"
            : "46vw"
          : expanded
          ? "min(1280px, 94vw)"
          : stacked
          ? "min(680px, 52vw)"
          : "min(720px, 56vw)"
      }
      pinned={pinned}
      stacked={stacked}
      onClose={onClose}
      onEscape={(requestClose) => {
        if (editingTitle) {
          cancelTitleRename();
          return;
        }
        if (onBackToTeam && !stacked) {
          onBackToTeam();
        } else {
          requestClose();
        }
      }}
    >
      {({ requestClose }) => (
        <div
          ref={drawerContainerRef}
          {...imageAttachments.dropHandlers}
          className="relative flex flex-col flex-1 min-h-0"
        >
        {imageAttachments.draggingOver && (
          <div className="pointer-events-none absolute inset-2 z-30 rounded-2xl border-2 border-dashed border-indigo-400/75 bg-indigo-950/75 backdrop-blur-[2px] flex flex-col items-center justify-center gap-2 text-indigo-100">
            <Paperclip className="w-7 h-7 text-indigo-300" />
            <p className="text-[13px] font-medium">
              {t("artifactDrawer.dropImagesHint")}
            </p>
          </div>
        )}
        {/* Crisp 1-Row Header */}
        <div className="px-4 py-3 border-b border-line-subtle bg-card flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-2 min-w-0 flex-1 overflow-hidden">
            {(onBackToTeam || (task.teamId && onOpenTeamBoard)) && (
              <button
                type="button"
                onClick={() => {
                  if (stacked) {
                    requestClose();
                  } else if (onBackToTeam) {
                    onBackToTeam();
                  } else if (task.teamId && onOpenTeamBoard) {
                    onOpenTeamBoard(task.teamId);
                  }
                }}
                title={t("team.backToBoard")}
                className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] font-medium bg-violet-500/15 hover:bg-violet-500/28 border border-violet-400/30 text-violet-200 transition-colors cursor-pointer shrink-0"
              >
                <ArrowLeft className="w-3.5 h-3.5" />
                <span>{t("team.backToBoard")}</span>
              </button>
            )}
            {isRunning && (
              <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0" />
            )}
            {isWaiting && (
              <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0" />
            )}
            {isError && <XCircle className="w-4 h-4 text-rose-400 shrink-0" />}
            {isDone && (
              <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0" />
            )}
            {isStopped && (
              <PauseCircle className="w-4 h-4 text-slate-400 shrink-0" />
            )}
            {isArchived && (
              <Archive className="w-4 h-4 text-slate-500 shrink-0" />
            )}

            <span
              className={`px-1.5 py-0.5 rounded text-[11px] font-medium shrink-0 ${
                isWorkspaceTask(task)
                  ? "bg-teal-500/16 text-teal-300"
                  : "bg-indigo-500/18 text-indigo-300"
              }`}
            >
              {formatTaskProjectLabel(task, t("common.generalWorkspace"))}
            </span>

            {editingTitle ? (
              <input
                ref={titleInputRef}
                type="text"
                value={titleDraft}
                maxLength={120}
                disabled={savingTitle}
                placeholder={t("artifactDrawer.renameTitlePlaceholder")}
                onChange={(e) => setTitleDraft(e.target.value)}
                onBlur={() => void commitTitleRename()}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing) return;
                  if (e.key === "Enter") {
                    e.preventDefault();
                    e.stopPropagation();
                    void commitTitleRename();
                  } else if (e.key === "Escape") {
                    e.preventDefault();
                    e.stopPropagation();
                    cancelTitleRename();
                  }
                }}
                className="flex-1 min-w-0 px-2 py-0.5 rounded-md bg-field border border-indigo-400/55 text-[13.5px] font-semibold text-slate-100 placeholder:text-slate-500 focus:outline-none focus:ring-2 focus:ring-indigo-500/25"
              />
            ) : (
              <div
                className="group/title flex items-center gap-1.5 min-w-0 flex-1"
                onDoubleClick={startTitleRename}
              >
                <h3
                  className="text-[13.5px] font-semibold text-slate-100 truncate min-w-0 cursor-text"
                  title={`${task.title} · ${t("artifactDrawer.renameTitleHint")}`}
                >
                  {task.title}
                </h3>
                <button
                  type="button"
                  onClick={startTitleRename}
                  disabled={savingTitle}
                  title={t("artifactDrawer.renameTitleHint")}
                  className="p-1 rounded-md text-slate-500 hover:text-slate-200 hover:bg-tint opacity-0 group-hover/title:opacity-100 focus:opacity-100 transition-all cursor-pointer shrink-0 disabled:opacity-35"
                >
                  <Pencil className="w-3 h-3" />
                </button>
              </div>
            )}
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            <span className="text-[11px] text-slate-500 font-mono tabular-nums mr-1 shrink-0">
              {elapsed}
            </span>
            {onTogglePin && (
              <button
                type="button"
                onClick={onTogglePin}
                title={
                  pinned
                    ? t("artifactDrawer.unpinSplit")
                    : t("artifactDrawer.pinSplit")
                }
                className={`inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium border transition-colors cursor-pointer ${
                  pinned
                    ? "bg-indigo-500/22 text-indigo-100 border-indigo-400/40"
                    : "bg-tint text-slate-300 hover:text-slate-100 hover:bg-tint-strong border-line"
                }`}
              >
                <PanelRight className="w-3.5 h-3.5" />
                <span>
                  {pinned
                    ? t("artifactDrawer.pinnedShort")
                    : t("artifactDrawer.pinShort")}
                </span>
              </button>
            )}
            {!pinned && (
              <button
                onClick={() => setExpanded((v) => !v)}
                title={
                  expanded
                    ? t("artifactDrawer.restoreWidth")
                    : t("artifactDrawer.expandWidth")
                }
                className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
              >
                {expanded ? (
                  <Minimize2 className="w-3.5 h-3.5" />
                ) : (
                  <Maximize2 className="w-3.5 h-3.5" />
                )}
              </button>
            )}
            <button
              onClick={requestClose}
              title={t("common.actions.closeEsc")}
              className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Row 2: Engine / Team / Run Location Meta (Left) + Task & Git Actions (Right) */}
        <div className="px-4 py-2 border-b border-line-subtle bg-panel space-y-1.5 shrink-0">
          <div className="flex items-center justify-between gap-2 flex-wrap">
            <div className="flex items-center gap-2 min-w-0 flex-wrap">
            {(isError || isStopped) && onChangeTaskProvider ? (
              <div
                title={t("artifactDrawer.switchCliTitle")}
                className="inline-flex items-center p-0.5 rounded-lg bg-canvas border border-line shrink-0"
              >
                {(providers.length > 0
                  ? providers.map((p) => p.providerId)
                  : [...KNOWN_PROVIDERS]
                ).map((pid) => {
                  const cur = normalizeProviderId(task.provider);
                  const active = cur === pid;
                  const status = providers.find((x) => x.providerId === pid);
                  return (
                    <button
                      key={pid}
                      type="button"
                      disabled={switchingProvider}
                      title={
                        status && !status.installed
                          ? t("composer.workerCliNotInstalled", {
                              provider: pid,
                            })
                          : `${pid} CLI`
                      }
                      onClick={async () => {
                        if (active) return;
                        setSwitchingProvider(true);
                        try {
                          await onChangeTaskProvider(task.id, pid);
                        } finally {
                          setSwitchingProvider(false);
                        }
                      }}
                      className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] font-mono font-medium border transition-colors cursor-pointer disabled:opacity-50 ${
                        active
                          ? getProviderActiveButtonStyle(pid)
                          : "text-slate-400 hover:text-slate-200 border-transparent"
                      }`}
                    >
                      {status && (
                        <span
                          className={`w-1.5 h-1.5 rounded-full ${
                            status.installed
                              ? "bg-emerald-400"
                              : "bg-slate-600"
                          }`}
                        />
                      )}
                      <span>{pid}</span>
                    </button>
                  );
                })}
              </div>
            ) : (
              <ProviderBadge provider={task.provider} />
            )}

            {task.teamId && onOpenTeamBoard && (
              <button
                type="button"
                onClick={() => onOpenTeamBoard(task.teamId!)}
                className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-indigo-500/18 hover:bg-indigo-500/28 border border-indigo-400/30 text-indigo-200 text-[10.5px] font-medium cursor-pointer shrink-0"
              >
                <Users className="w-3 h-3" />
                <span>
                  {task.memberName
                    ? `@${task.memberName} · ${t("team.openBoard")}`
                    : t("team.openBoard")}
                </span>
              </button>
            )}

            <RunLocationBadge
              task={task}
              peerTasks={teamPeerTasks}
              branchMaxWidthClass="max-w-[200px]"
            />

            <VerificationReceiptBadge taskId={task.id} compact />
          </div>

          <div className="flex items-center gap-1.5 flex-wrap shrink-0">
            {isRunning && (
              <button
                onClick={() => onStopTask(task.id)}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-rose-300 bg-rose-500/12 hover:bg-rose-500/25 border border-rose-500/25 cursor-pointer"
              >
                <Square className="w-3 h-3 fill-current" />
                {t("common.actions.stop")}
              </button>
            )}

            {isWaiting && (
              <button
                onClick={() => onQuickApprove(task.id)}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-amber-100 bg-amber-500/25 hover:bg-amber-500/35 border border-amber-400/35 cursor-pointer"
              >
                <ShieldCheck className="w-3.5 h-3.5" />
                {t("common.actions.quickApprove")}
              </button>
            )}

            {isStandby ? (
              <span className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-violet-200 bg-violet-500/15 border border-violet-400/30 select-none">
                待命中
              </span>
            ) : (
              (isStopped || isError) && (
                <button
                  onClick={() => onResumeTask(task)}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-sky-100 bg-sky-500/20 hover:bg-sky-500/30 border border-sky-400/30 cursor-pointer"
                >
                  <Play className="w-3 h-3 fill-current" />
                  {isError ? t("common.actions.retry") : t("common.actions.resume")}
                </button>
              )
            )}

            {hasRemote && activePrUrl ? (
              <>
                <button
                  type="button"
                  onClick={() => void api.openExternalUrl(activePrUrl)}
                  title={t("artifactDrawer.pr.openInBrowser")}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 shadow-[0_2px_10px_rgba(99,102,241,0.3)] transition-colors cursor-pointer"
                >
                  <GitPullRequest className="w-3.5 h-3.5" />
                  <span>{t("artifactDrawer.pr.viewPr")}</span>
                  <ExternalLink className="w-3 h-3 opacity-85" />
                </button>

                {isPrMerged ? (
                  <>
                    <span className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-emerald-200 bg-emerald-500/15 border border-emerald-400/30 select-none">
                      <CheckCircle2 className="w-3 h-3 text-emerald-400" />
                      {t("artifactDrawer.pr.prMerged")}
                    </span>
                    {task.isolationType === "worktree" &&
                      !isRunning &&
                      !isArchived && (
                        <ConfirmPopover
                          title={t("common.confirm.cleanupWorktreeTitle")}
                          description={t("common.confirm.cleanupWorktreeDesc")}
                          okText={t("common.confirm.cleanupWorktreeOk")}
                          cancelText={t("common.actions.cancel")}
                          danger
                          disabled={cleaning}
                          onConfirm={handleCleanupWorktree}
                        >
                          <button
                            type="button"
                            disabled={cleaning}
                            className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-emerald-100 bg-emerald-600/85 hover:bg-emerald-500 disabled:opacity-40 transition-colors cursor-pointer"
                          >
                            {cleaning ? (
                              <Loader2 className="w-3 h-3 animate-spin" />
                            ) : (
                              <Archive className="w-3.5 h-3.5" />
                            )}
                            {t("artifactDrawer.pr.cleanAndArchive")}
                          </button>
                        </ConfirmPopover>
                      )}
                  </>
                ) : (
                  !isRunning &&
                  !isArchived && (
                    <UpdatePrPopover
                      branchName={task.branchName}
                      submitting={updatingPr}
                      onConfirm={handleUpdatePr}
                    >
                      <button
                        type="button"
                        disabled={updatingPr}
                        className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-sky-200 bg-tint hover:bg-sky-500/20 border border-sky-400/25 disabled:opacity-40 transition-colors cursor-pointer"
                      >
                        {updatingPr ? (
                          <Loader2 className="w-3 h-3 animate-spin" />
                        ) : (
                          <Upload className="w-3.5 h-3.5" />
                        )}
                        {t("artifactDrawer.pr.updatePrBtn")}
                      </button>
                    </UpdatePrPopover>
                  )
                )}
              </>
            ) : hasRemote && canCreatePr && task.branchName ? (
              <CreatePrPopover
                branchName={task.branchName}
                baseBranch={effectiveBaseBranch}
                targetBranches={gitCtx?.targetBranches}
                defaultTitle={task.title}
                submitting={creatingPr}
                onConfirm={handleCreatePr}
              >
                <button
                  disabled={creatingPr}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 shadow-[0_2px_10px_rgba(99,102,241,0.3)] transition-colors cursor-pointer"
                >
                  {creatingPr ? (
                    <Loader2 className="w-3 h-3 animate-spin" />
                  ) : (
                    <GitPullRequest className="w-3.5 h-3.5" />
                  )}
                  {t("artifactDrawer.pr.createBtn")}
                </button>
              </CreatePrPopover>
            ) : !hasRemote && canMerge ? (
              <ConfirmPopover
                title={t("artifactDrawer.git.mergeIntoBranch", {
                  branch: effectiveBaseBranch,
                })}
                okText={t("common.actions.confirm")}
                cancelText={t("common.actions.cancel")}
                disabled={merging}
                onConfirm={handleMerge}
              >
                <button
                  disabled={merging}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-white bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 shadow-[0_2px_10px_rgba(16,185,129,0.28)] transition-colors cursor-pointer"
                >
                  {merging ? (
                    <Loader2 className="w-3 h-3 animate-spin" />
                  ) : (
                    <GitMerge className="w-3.5 h-3.5" />
                  )}
                  {t("artifactDrawer.git.mergeIntoBranch", {
                    branch: effectiveBaseBranch,
                  })}
                </button>
              </ConfirmPopover>
            ) : null}

            {canDirectPush && (
              <ConfirmPopover
                title={t("artifactDrawer.push.confirmTitle")}
                description={t("artifactDrawer.push.confirmDesc", {
                  branch: pushTargetBranch,
                })}
                okText={t("artifactDrawer.push.confirmOk")}
                cancelText={t("common.actions.cancel")}
                onConfirm={handleDirectPush}
                disabled={pushing}
              >
                <button
                  disabled={pushing}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-sky-200 bg-tint hover:bg-sky-500/20 border border-sky-400/25 disabled:opacity-40 transition-colors cursor-pointer"
                >
                  {pushing ? (
                    <Loader2 className="w-3 h-3 animate-spin" />
                  ) : (
                    <Upload className="w-3.5 h-3.5" />
                  )}
                  {t("artifactDrawer.push.btn")}
                </button>
              </ConfirmPopover>
            )}

            <button
              onClick={() =>
                void api.openInIde(task.workdir).catch((err) => {
                  appStoreActions.pushToast({
                    type: "error",
                    text: String(err),
                  });
                })
              }
              title={t("artifactDrawer.openIdeTitle")}
              className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
            >
              <Code2 className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={() =>
                void api.openInTerminal(task.workdir).catch((err) => {
                  appStoreActions.pushToast({
                    type: "error",
                    text: String(err),
                  });
                })
              }
              title={t("artifactDrawer.openTerminalTitle")}
              className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
            >
              <Terminal className="w-3.5 h-3.5" />
            </button>
            {hasRemote && canMerge && !isPrMerged && (
              <div ref={moreMenuRef} className="relative">
                <button
                  type="button"
                  onClick={() => setMoreMenuOpen((v) => !v)}
                  title={t("artifactDrawer.git.moreActions")}
                  aria-label={t("artifactDrawer.git.moreActions")}
                  className={`p-1.5 rounded-lg transition-colors cursor-pointer ${
                    moreMenuOpen
                      ? "text-slate-100 bg-tint-strong"
                      : "text-slate-400 hover:text-slate-100 hover:bg-tint-strong"
                  }`}
                >
                  <MoreHorizontal className="w-3.5 h-3.5" />
                </button>
                {moreMenuOpen && (
                  <div className="absolute right-0 top-full mt-1.5 z-50 min-w-[196px] rounded-xl bg-elevated border border-line-strong shadow-[0_14px_38px_rgba(0,0,0,0.75)] p-1">
                    <ConfirmPopover
                      title={t("artifactDrawer.git.localMergeLabel", {
                        branch: effectiveBaseBranch,
                      })}
                      description={t("artifactDrawer.git.localMergeWarn", {
                        branch: effectiveBaseBranch,
                      })}
                      okText={t("common.actions.confirm")}
                      cancelText={t("common.actions.cancel")}
                      disabled={merging}
                      onConfirm={async () => {
                        setMoreMenuOpen(false);
                        await handleMerge();
                      }}
                    >
                      <button
                        type="button"
                        disabled={merging}
                        className="w-full flex items-center gap-2 px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-200 hover:text-emerald-200 hover:bg-tint-strong disabled:opacity-40 transition-colors cursor-pointer text-left"
                      >
                        {merging ? (
                          <Loader2 className="w-3.5 h-3.5 animate-spin shrink-0 text-emerald-400" />
                        ) : (
                          <GitMerge className="w-3.5 h-3.5 shrink-0 text-emerald-400" />
                        )}
                        <span className="truncate">
                          {t("artifactDrawer.git.localMergeLabel", {
                            branch: effectiveBaseBranch,
                          })}
                        </span>
                      </button>
                    </ConfirmPopover>
                  </div>
                )}
              </div>
            )}
          </div>
          </div>
          {task.workdir && (
            <div
              data-testid="drawer-header-workdir"
              className="flex items-center gap-1.5 min-w-0 text-[11px] text-slate-400"
            >
              <FolderOpen className="w-3 h-3 text-slate-500 shrink-0" />
              <span
                className="font-mono truncate min-w-0"
                title={task.workdir}
              >
                {formatCompactWorkdir(task.workdir)}
              </span>
              <CopyButton
                text={task.workdir}
                title={t("artifactDrawer.copyWorkdir")}
              />
            </div>
          )}
        </div>

        {/* Clean Tab Bar */}
        <div className="px-4 h-9 border-b border-line-subtle bg-chrome flex items-center justify-between gap-2 shrink-0">
          <div className="flex items-center gap-1">
            <button
              onClick={() => handleSwitchTab("summary")}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                tab === "summary"
                  ? "bg-indigo-500/20 text-indigo-200"
                  : "text-slate-400 hover:text-slate-200 hover:bg-tint"
              }`}
            >
              <FileText className="w-3.5 h-3.5" />
              {t("artifactDrawer.tabSummary")}
            </button>

            <button
              onClick={() => handleSwitchTab("timeline")}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                tab === "timeline"
                  ? "bg-indigo-500/20 text-indigo-200"
                  : "text-slate-400 hover:text-slate-200 hover:bg-tint"
              }`}
            >
              <ScrollText className="w-3.5 h-3.5" />
              {t("artifactDrawer.tabTimeline")}
              {events.length > 0 && (
                <span className="text-[10.5px] font-mono text-slate-500">
                  ({events.length})
                </span>
              )}
            </button>

            {nativeSwarm && nativeSwarm.agents.length > 0 && (
              <button
                onClick={() => handleSwitchTab("swarm")}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                  tab === "swarm"
                    ? "bg-indigo-500/20 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200 hover:bg-tint"
                }`}
              >
                <Network className="w-3.5 h-3.5" />
                {t("artifactDrawer.tabSwarm")}
                <span className="text-[10.5px] font-mono text-slate-500">
                  ({nativeSwarm.agents.length})
                </span>
              </button>
            )}

            <button
              onClick={() => handleSwitchTab("diff")}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                tab === "diff"
                  ? "bg-indigo-500/20 text-indigo-200"
                  : "text-slate-400 hover:text-slate-200 hover:bg-tint"
              }`}
            >
              <FileDiff className="w-3.5 h-3.5" />
              {t("artifactDrawer.tabDiff")}
              {hasDiff && (
                <span className="text-[10.5px] font-mono">
                  <span className="text-emerald-400">+{task.diffAdditions}</span>{" "}
                  <span className="text-rose-400">-{task.diffDeletions}</span>
                </span>
              )}
            </button>
          </div>

          <div className="flex items-center gap-2 text-[11px] text-slate-500">
            {tab === "diff" ? (
              <button
                onClick={() => {
                  void loadDiff();
                  void loadGitContext();
                }}
                disabled={diffLoading}
                className="inline-flex items-center gap-1 text-slate-400 hover:text-slate-200 cursor-pointer"
              >
                <RefreshCw
                  className={`w-3 h-3 ${diffLoading ? "animate-spin" : ""}`}
                />
                {t("artifactDrawer.refreshDiff")}
              </button>
            ) : tab === "swarm" ? null : (
              <TaskOutputCopyButton
                taskId={task.id}
                finalSummary={task.finalSummary}
                events={events}
                label={t("artifactDrawer.copyFullText")}
              />
            )}
          </div>
        </div>

        {/* Optional Status Feedback & Created PR Banner */}
        {(prResult || feedback || task.errorMessage || task.waitingReason) && (
          <div className="px-4 py-2 border-b border-line-subtle bg-card text-[12px] space-y-1.5 shrink-0">
            {prResult && (
              <div className="flex items-center justify-between gap-2 flex-wrap">
                <div className="flex items-center gap-2 min-w-0 flex-wrap">
                  <span
                    className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10.5px] font-medium border shrink-0 ${
                      prResult.usedFallbackUrl
                        ? "bg-indigo-500/15 text-indigo-200 border-indigo-400/30"
                        : "bg-emerald-500/15 text-emerald-300 border-emerald-400/30"
                    }`}
                  >
                    <GitPullRequest className="w-3 h-3" />
                    {prResult.usedFallbackUrl
                      ? t("artifactDrawer.pr.fallbackBadge")
                      : prResult.created
                      ? t("artifactDrawer.pr.createdBadge")
                      : t("artifactDrawer.pr.updatedBadge")}
                  </span>
                  {prResult.prUrl && (
                    <button
                      type="button"
                      onClick={() => void api.openExternalUrl(prResult.prUrl)}
                      title={t("artifactDrawer.pr.openInBrowser")}
                      className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11.5px] font-mono text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/28 border border-indigo-400/30 max-w-[340px] truncate transition-colors cursor-pointer"
                    >
                      <span className="truncate">{prResult.prUrl}</span>
                      <ExternalLink className="w-3 h-3 shrink-0" />
                    </button>
                  )}
                  {prResult.prUrl && (
                    <CopyButton
                      text={prResult.prUrl}
                      title={t("artifactDrawer.pr.copyUrl")}
                    />
                  )}
                  {prResult.message && (
                    <span className="text-[11.5px] text-slate-300">
                      {prResult.message}
                    </span>
                  )}
                </div>
                <button
                  type="button"
                  onClick={() => setPrResult(null)}
                  className="p-0.5 rounded text-slate-500 hover:text-slate-200 cursor-pointer shrink-0"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            )}
            {feedback && (
              <p
                className={
                  feedback.type === "ok" ? "text-emerald-300" : "text-rose-300"
                }
              >
                {feedback.text}
              </p>
            )}
            {isError && task.errorMessage && (
              <MarkdownBlock
                content={t("artifactDrawer.errorPrefix", {
                  message: task.errorMessage,
                })}
                density="quote"
                tone="inherit"
                baseDir={task.workdir}
                className="text-rose-300"
              />
            )}
            {isWaiting && task.waitingReason && (
              <MarkdownBlock
                content={t("artifactDrawer.waitingPrefix", {
                  reason: task.waitingReason,
                })}
                density="quote"
                tone="inherit"
                baseDir={task.workdir}
                className="text-amber-200"
              />
            )}
          </div>
        )}

        {/* Main Pure Read-Only Content Area */}
        {tab === "diff" ? (
          <TaskChangesPanel
            taskId={task.id}
            diff={diff}
            loading={diffLoading}
            workdir={task.workdir}
            baseBranch={effectiveBaseBranch}
            isolationType={task.isolationType}
          />
        ) : tab === "swarm" && nativeSwarm ? (
          <NativeSwarmPanel
            snapshot={nativeSwarm}
            loading={swarmLoading}
            onRefresh={() => void loadNativeSwarm(true)}
          />
        ) : tab === "timeline" ? (
          <div className="relative flex-1 min-h-0 flex flex-col">
            <div
              ref={scrollContainerRef}
              onScroll={handleContentScroll}
              className="flex-1 overflow-y-auto px-5 py-4 min-h-0 scroll-stable no-scroll-anchor"
            >
              <div ref={contentContainerRef}>
                <AgentTimeline task={task} events={events} nowTs={nowTs} />
              </div>
            </div>
            {showScrollToBottom && (
              <button
                type="button"
                onClick={() => scrollToBottom({ smooth: true })}
                className="absolute bottom-3 right-5 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-elevated text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-slate-100 transition-colors cursor-pointer"
              >
                <ArrowDown className="w-3 h-3" />
                {t("masterChat.latestMessages")}
              </button>
            )}
          </div>
        ) : (
          <div className="relative flex-1 min-h-0 flex flex-col">
            <div
              ref={scrollContainerRef}
              onScroll={handleContentScroll}
              className="flex-1 overflow-y-auto px-6 py-5 min-h-0 scroll-stable no-scroll-anchor"
            >
              <div ref={contentContainerRef}>
                <TaskSummaryPanel
                  task={task}
                  events={events}
                  isRunning={isRunning}
                  onSwitchToTimeline={() => handleSwitchTab("timeline")}
                />
              </div>
            </div>
            {showScrollToBottom && (
              <button
                type="button"
                onClick={() => scrollToBottom({ smooth: true })}
                className="absolute bottom-3 right-5 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-elevated text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-slate-100 transition-colors cursor-pointer"
              >
                <ArrowDown className="w-3 h-3" />
                {t("masterChat.latestMessages")}
              </button>
            )}
          </div>
        )}

        {/* Direct Worker Follow-up Input (zero Master-LLM roundtrip; queues safely while running) */}
        {!isArchived && (
          <div className="px-4 py-2.5 border-t border-line-subtle bg-panel shrink-0 space-y-2">
            {queuedFollowups.length > 0 && (
              <div
                data-testid="queued-followups-panel"
                className="rounded-xl border border-sky-400/25 bg-sky-500/[0.06] px-2.5 py-2 space-y-1.5"
              >
                <div className="flex items-center justify-between gap-2 text-[11px]">
                  <span className="inline-flex items-center gap-1.5 font-medium text-sky-300">
                    <Clock className="w-3 h-3 shrink-0" />
                    <span>
                      {t("artifactDrawer.queuedHeader", {
                        count: queuedFollowups.length,
                      })}
                    </span>
                  </span>
                  {isRunning && (
                    <span className="text-[10.5px] text-slate-400 truncate">
                      {t("artifactDrawer.queuedAutoHint")}
                    </span>
                  )}
                </div>
                <div className="space-y-1 max-h-28 overflow-y-auto">
                  {queuedFollowups.map((item) => (
                    <div
                      key={item.id}
                      data-testid="queued-followup-item"
                      className="flex items-center justify-between gap-2 rounded-lg bg-card/85 border border-line-subtle px-2 py-1 text-[11.5px]"
                    >
                      <div className="min-w-0 flex-1 flex items-center gap-1.5">
                        <span className="truncate text-slate-200" title={item.message}>
                          {item.message}
                        </span>
                        {item.attachmentIds.length > 0 && (
                          <span className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded bg-tint text-[10px] text-slate-400 shrink-0">
                            <Paperclip className="w-2.5 h-2.5" />
                            {t("artifactDrawer.queuedAttachmentsCount", {
                              count: item.attachmentIds.length,
                            })}
                          </span>
                        )}
                      </div>
                      <div className="flex items-center gap-1 shrink-0">
                        <button
                          type="button"
                          disabled={steeringFollowupId !== null}
                          onClick={() => void handleSteerQueuedNow(item.id)}
                          title={
                            isRunning
                              ? t("artifactDrawer.queuedSteerNowTitle")
                              : t("artifactDrawer.queuedSendNow")
                          }
                          className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] font-medium text-amber-200 bg-amber-500/15 hover:bg-amber-500/25 border border-amber-400/30 disabled:opacity-40 transition-colors cursor-pointer"
                        >
                          {steeringFollowupId === item.id ? (
                            <Loader2 className="w-2.5 h-2.5 animate-spin" />
                          ) : (
                            <Zap className="w-2.5 h-2.5" />
                          )}
                          <span>
                            {isRunning
                              ? t("artifactDrawer.queuedSteerNow")
                              : t("artifactDrawer.queuedSendNow")}
                          </span>
                        </button>
                        <button
                          type="button"
                          disabled={steeringFollowupId === item.id}
                          onClick={() => void handleCancelQueuedFollowup(item.id)}
                          title={t("artifactDrawer.queuedCancelTitle")}
                          aria-label={t("artifactDrawer.queuedCancelTitle")}
                          className="p-0.5 rounded text-slate-400 hover:text-rose-300 hover:bg-rose-500/15 transition-colors cursor-pointer"
                        >
                          <X className="w-3 h-3" />
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            )}
            {isPlanMode && !isRunning && (
              <div className="flex items-center justify-between gap-2 flex-wrap">
                <div
                  role="radiogroup"
                  aria-label={t("artifactDrawer.planUpgrade.modePlan")}
                  className="inline-flex items-center p-0.5 rounded-lg bg-canvas border border-line gap-0.5"
                >
                  <button
                    type="button"
                    role="radio"
                    aria-checked={effectivePlanTarget === "plan"}
                    disabled={isRunning || sendingFollowup}
                    onClick={() => setPlanFollowupTarget("plan")}
                    title={t("artifactDrawer.planUpgrade.planHint")}
                    className={`inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium border transition-colors cursor-pointer disabled:opacity-45 ${
                      effectivePlanTarget === "plan"
                        ? "bg-sky-500/20 text-sky-200 border-sky-400/35"
                        : "text-slate-400 hover:text-slate-200 border-transparent"
                    }`}
                  >
                    <Lock className="w-3 h-3" />
                    <span>{t("artifactDrawer.planUpgrade.modePlan")}</span>
                  </button>

                  <button
                    type="button"
                    role="radio"
                    aria-checked={effectivePlanTarget === "writable_in_place"}
                    disabled={isRunning || sendingFollowup}
                    onClick={() => setPlanFollowupTarget("writable_in_place")}
                    title={t("artifactDrawer.planUpgrade.inPlaceHint")}
                    className={`inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium border transition-colors cursor-pointer disabled:opacity-45 ${
                      effectivePlanTarget === "writable_in_place"
                        ? "bg-emerald-500/20 text-emerald-200 border-emerald-400/40"
                        : "text-slate-400 hover:text-emerald-200 border-transparent"
                    }`}
                  >
                    <FilePenLine className="w-3 h-3" />
                    <span>
                      {t("artifactDrawer.planUpgrade.modeWritable", {
                        mode: targetWritableModeLabel,
                      })}
                    </span>
                  </button>

                  <button
                    type="button"
                    role="radio"
                    aria-checked={effectivePlanTarget === "writable_worktree"}
                    disabled={isRunning || sendingFollowup}
                    onClick={() => setPlanFollowupTarget("writable_worktree")}
                    title={t("artifactDrawer.planUpgrade.worktreeHint")}
                    className={`inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium border transition-colors cursor-pointer disabled:opacity-45 ${
                      effectivePlanTarget === "writable_worktree"
                        ? "bg-violet-500/22 text-violet-200 border-violet-400/40"
                        : "text-slate-400 hover:text-violet-200 border-transparent"
                    }`}
                  >
                    <GitBranch className="w-3 h-3" />
                    <span>{t("artifactDrawer.planUpgrade.modeWorktree")}</span>
                  </button>
                </div>

                <span className="text-[11px] text-slate-400 truncate">
                  {effectivePlanTarget === "writable_in_place"
                    ? t("artifactDrawer.planUpgrade.inPlaceHint")
                    : effectivePlanTarget === "writable_worktree"
                    ? t("artifactDrawer.planUpgrade.worktreeHint")
                    : t("artifactDrawer.planUpgrade.planHint")}
                </span>
              </div>
            )}
            {imageAttachments.error && (
              <p className="text-[11.5px] text-rose-300 px-1">
                {imageAttachments.error}
              </p>
            )}
            <div
              className={`rounded-xl bg-canvas border overflow-hidden transition-colors ${
                isSteerMode
                  ? "border-amber-400/55 focus-within:border-amber-400/80"
                  : effectivePlanTarget === "writable_in_place"
                  ? "border-emerald-400/35 focus-within:border-emerald-400/65"
                  : effectivePlanTarget === "writable_worktree"
                  ? "border-violet-400/35 focus-within:border-violet-400/65"
                  : "border-line focus-within:border-indigo-400/55"
              }`}
            >
              {(imageAttachments.attachments.length > 0 ||
                imageAttachments.uploading) && (
                <PendingAttachmentBar
                  items={imageAttachments.attachments}
                  onRemove={imageAttachments.removeAttachment}
                  onAddClick={
                    imageAttachments.canAddMore
                      ? imageAttachments.pickImages
                      : undefined
                  }
                  uploading={imageAttachments.uploading}
                />
              )}
              <div className="flex items-end gap-2 p-1.5">
                <button
                  type="button"
                  onClick={() => void imageAttachments.pickImages()}
                  disabled={
                    sendingFollowup ||
                    imageAttachments.uploading ||
                    !imageAttachments.canAddMore
                  }
                  title={t("composer.attachImageTitle")}
                  aria-label={t("composer.attachImageTitle")}
                  className="p-2 rounded-lg text-slate-400 hover:text-indigo-200 hover:bg-tint disabled:opacity-35 transition-colors cursor-pointer shrink-0"
                >
                  <Paperclip className="w-4 h-4" />
                </button>
                <textarea
                  rows={1}
                  value={followupInput}
                  disabled={sendingFollowup}
                  onChange={(e) => setFollowupInput(e.target.value)}
                  onPaste={imageAttachments.handlePaste}
                  onKeyDown={(e) => {
                    if (e.nativeEvent.isComposing) return;
                    if (e.key === "Enter" && !e.shiftKey) {
                      e.preventDefault();
                      void handleSendFollowup({
                        steerNow: isRunning && (e.metaKey || e.ctrlKey),
                      });
                    }
                  }}
                  placeholder={
                    isRunning
                      ? t("artifactDrawer.directChatRunningPlaceholder")
                      : effectivePlanTarget === "writable_in_place"
                      ? t("artifactDrawer.planUpgrade.inPlacePlaceholder")
                      : effectivePlanTarget === "writable_worktree"
                      ? t("artifactDrawer.planUpgrade.worktreePlaceholder")
                      : t("artifactDrawer.directChatPlaceholder")
                  }
                  className="flex-1 resize-none max-h-24 bg-transparent px-1.5 py-1.5 text-[12.5px] leading-[1.45] text-slate-100 placeholder:text-slate-500 focus:outline-none disabled:opacity-50"
                />
                <button
                  type="button"
                  onClick={(e) =>
                    void handleSendFollowup({
                      steerNow:
                        isRunning && (steerKeyHeld || e.metaKey || e.ctrlKey),
                    })
                  }
                  title={
                    isRunning
                      ? isSteerMode
                        ? t("artifactDrawer.queuedSteerNowTitle")
                        : t("artifactDrawer.directChatQueueTitle")
                      : undefined
                  }
                  disabled={
                    sendingFollowup ||
                    imageAttachments.uploading ||
                    ((isRunning || effectivePlanTarget === "plan") &&
                      !followupInput.trim() &&
                      imageAttachments.attachments.length === 0)
                  }
                  className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-white disabled:opacity-35 transition-colors cursor-pointer shrink-0 ${
                    isSteerMode
                      ? "bg-amber-600 hover:bg-amber-500"
                      : isRunning
                      ? "bg-sky-600 hover:bg-sky-500"
                      : effectivePlanTarget === "writable_in_place"
                      ? "bg-emerald-600 hover:bg-emerald-500"
                      : effectivePlanTarget === "writable_worktree"
                      ? "bg-violet-600 hover:bg-violet-500"
                      : "bg-indigo-600 hover:bg-indigo-500"
                  }`}
                >
                  {sendingFollowup ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  ) : isSteerMode ? (
                    <Zap className="w-3.5 h-3.5" />
                  ) : isRunning ? (
                    <Clock className="w-3.5 h-3.5" />
                  ) : effectivePlanTarget === "writable_worktree" ? (
                    <GitBranch className="w-3.5 h-3.5" />
                  ) : effectivePlanTarget === "writable_in_place" ? (
                    <FilePenLine className="w-3.5 h-3.5" />
                  ) : (
                    <Send className="w-3.5 h-3.5" />
                  )}
                  <span>
                    {isSteerMode
                      ? t("artifactDrawer.directChatSteer")
                      : isRunning
                      ? t("artifactDrawer.directChatQueue")
                      : effectivePlanTarget === "writable_in_place"
                      ? t("artifactDrawer.planUpgrade.sendInPlace")
                      : effectivePlanTarget === "writable_worktree"
                      ? t("artifactDrawer.planUpgrade.sendWorktree")
                      : t("artifactDrawer.directChatSend")}
                  </span>
                </button>
              </div>
            </div>
          </div>
        )}

        {/* Slim Utility Footer */}
        <div className="px-4 h-11 border-t border-line-subtle bg-field flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-2 min-w-0">
            <span
              className="text-[11px] font-mono text-slate-500 truncate max-w-[260px]"
              title={task.workdir}
            >
              {task.workdir}
            </span>
            <CopyButton
              text={task.workdir}
              title={t("artifactDrawer.copyWorkdir")}
            />
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            {canMerge && !isArchived && (
              <ConfirmPopover
                title={t("delivery.mergeAndCleanupTitle")}
                description={t("delivery.mergeAndCleanupDesc")}
                okText={t("delivery.mergeAndCleanupBtn")}
                cancelText={t("common.actions.cancel")}
                disabled={delivering}
                onConfirm={handleAtomicMergeAndCleanup}
              >
                <button
                  type="button"
                  data-testid="atomic-merge-cleanup-btn"
                  disabled={delivering}
                  className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-white bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 shadow-[0_2px_10px_rgba(16,185,129,0.25)] transition-colors cursor-pointer"
                >
                  {delivering ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  ) : (
                    <GitMerge className="w-3.5 h-3.5" />
                  )}
                  <span>
                    {delivering
                      ? t("delivery.deliveringBtn")
                      : t("delivery.mergeAndCleanupBtn")}
                  </span>
                </button>
              </ConfirmPopover>
            )}

            {task.isolationType === "worktree" && !isRunning && (
              <ConfirmPopover
                title={t("common.confirm.cleanupWorktreeTitle")}
                description={t("common.confirm.cleanupWorktreeDesc")}
                okText={t("common.confirm.cleanupWorktreeOk")}
                cancelText={t("common.actions.cancel")}
                danger
                onConfirm={handleCleanupWorktree}
              >
                <button
                  disabled={cleaning}
                  className="px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-400 hover:text-amber-200 hover:bg-tint cursor-pointer"
                >
                  {t("common.actions.cleanupWorktree")}
                </button>
              </ConfirmPopover>
            )}

            {isArchived ? (
              <button
                onClick={() => onUnarchiveTask(task.id)}
                className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-300 hover:bg-tint cursor-pointer"
              >
                <ArchiveRestore className="w-3.5 h-3.5" />
                {t("common.actions.unarchive")}
              </button>
            ) : !isRunning ? (
              <button
                onClick={() => {
                  onArchiveTask(task.id);
                  onClose();
                }}
                className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-100 hover:bg-tint cursor-pointer"
              >
                <Archive className="w-3.5 h-3.5" />
                {t("common.actions.archive")}
              </button>
            ) : null}

            <ConfirmPopover
              title={t("common.confirm.deleteTaskTitle")}
              description={t("common.confirm.deleteTaskDesc")}
              okText={t("common.actions.delete")}
              cancelText={t("common.actions.cancel")}
              danger
              onConfirm={() => {
                onDeleteTask(task.id);
                onClose();
              }}
            >
              <button
                title={t("artifactDrawer.deleteTaskTitle")}
                className="p-1.5 rounded-lg text-slate-500 hover:text-rose-300 hover:bg-rose-500/10 cursor-pointer"
              >
                <Trash2 className="w-3.5 h-3.5" />
              </button>
            </ConfirmPopover>

            <button
              onClick={() => {
                onQuoteToMaster(
                  task,
                  tab === "diff"
                    ? t("artifactDrawer.quoteDiffHint")
                    : undefined
                );
                onClose();
              }}
              className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/14 hover:bg-indigo-500/24 border border-indigo-400/25 transition-colors cursor-pointer"
            >
              <CornerDownLeft className="w-3.5 h-3.5" />
              {t("artifactDrawer.quoteToMaster")}
            </button>
          </div>
        </div>
        </div>
      )}
    </SlideDrawer>
  );
};
