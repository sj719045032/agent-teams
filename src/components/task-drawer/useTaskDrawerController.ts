import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type {
  NativeMultiAgentSnapshot,
  QueuedTaskFollowup,
  Task,
} from "../../types";
import { api } from "../../lib/api";
import { getTaskStatusFlags } from "../../utils/status";
import { taskHasCodeDiff, taskTracksCodeDiff } from "../../utils/closureSafety";
import { appStoreActions, useAppStore } from "../../store/appStore";
import { formatDuration } from "../../lib/format";
import { useI18n } from "../../i18n";
import { useImageAttachments } from "../../hooks/useImageAttachments";
import { useStickyAutoScroll } from "../../hooks/useStickyAutoScroll";
import {
  type ArtifactTab,
  resetScrollContainerToTop,
  shouldEnableTaskDrawerStickyAutoScroll,
} from "./taskDrawerUtils";
import { useTaskGitActions } from "./useTaskGitActions";

const EMPTY_QUEUED_FOLLOWUPS: QueuedTaskFollowup[] = [];
const useIsomorphicLayoutEffect =
  typeof window !== "undefined" ? useLayoutEffect : useEffect;

interface UseTaskDrawerControllerParams {
  task: Task;
  initialTab?: ArtifactTab;
  pinned: boolean;
  nativeDropEnabled: boolean;
  onRefreshEvents: (taskId: string) => void;
  onChangeTaskProvider?: (taskId: string, provider: string) => Promise<void> | void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
}

export function useTaskDrawerController({
  task,
  initialTab,
  pinned,
  nativeDropEnabled,
  onRefreshEvents,
  onChangeTaskProvider,
  onQuickMerge,
}: UseTaskDrawerControllerParams) {
  const { t } = useI18n();
  const teamPeerTasks = useAppStore((s) =>
    task.teamId
      ? s.teams.find((tm) => tm.team.id === task.teamId)?.members
      : undefined
  );
  const { isRunning, isStandby, isDone, isArchived } = getTaskStatusFlags(task);
  const tracksCodeDiff = taskTracksCodeDiff(task);
  const hasDiff = tracksCodeDiff && taskHasCodeDiff(task);

  const [tab, setTab] = useState<ArtifactTab>(() => {
    if (initialTab) return initialTab;
    if (isRunning) return "timeline";
    return "summary";
  });
  const switchToTimeline = useCallback(() => setTab("timeline"), []);
  const [expanded, setExpanded] = useState<boolean>(false);
  const [nativeSwarm, setNativeSwarm] =
    useState<NativeMultiAgentSnapshot | null>(null);
  const [swarmLoading, setSwarmLoading] = useState(false);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [followupInput, setFollowupInput] = useState("");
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
  const summaryScrollContainerRef = useRef<HTMLDivElement>(null);
  const timelineAutoScrollEnabled = shouldEnableTaskDrawerStickyAutoScroll(tab);
  const {
    scrollContainerRef,
    contentContainerRef,
    handleScroll: handleContentScroll,
    showScrollToBottom,
    scrollToBottom,
    engageSticky,
  } = useStickyAutoScroll({
    resetKey: `${task.id}:${tab}`,
    enabled: timelineAutoScrollEnabled,
  });

  // Always start the Summary ("产出结论") tab at the top on open, tab switch, or task switch.
  useIsomorphicLayoutEffect(() => {
    if (tab !== "summary") return;
    resetScrollContainerToTop(summaryScrollContainerRef.current);
  }, [tab, task.id]);
  const moreMenuRef = useRef<HTMLDivElement>(null);
  const titleInputRef = useRef<HTMLInputElement>(null);
  const titleCommitGuardRef = useRef(false);
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState(task.title);
  const [savingTitle, setSavingTitle] = useState(false);
  const swarmReqSeqRef = useRef(0);
  const prevTaskIdRef = useRef(task.id);

  const imageAttachments = useImageAttachments({
    disabled: isArchived || sendingFollowup,
    nativeDropEnabled: nativeDropEnabled && !isArchived,
    dropTargetRef: pinned ? drawerContainerRef : undefined,
    resetKey: task.id,
  });

  const git = useTaskGitActions({
    task,
    isRunning,
    isStandby,
    isDone,
    hasDiff,
    activeDiffTab: tab === "diff",
    onQuickMerge,
    setFeedback,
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
      appStoreActions.pushToast({ type: "error", text: String(e) });
    } finally {
      setSavingTitle(false);
    }
  }, [savingTitle, task.id, task.title, titleDraft]);

  useEffect(() => {
    if (prevTaskIdRef.current !== task.id) {
      prevTaskIdRef.current = task.id;
      setEditingTitle(false);
      setTitleDraft(task.title);
      setNativeSwarm(null);
      setMoreMenuOpen(false);
      setFeedback(null);
      setFollowupInput("");
    }
    void loadNativeSwarm(false);
    let active = true;
    void api
      .listQueuedTaskFollowups(task.id)
      .then((items) => {
        if (active) appStoreActions.setTaskQueuedFollowups(task.id, items);
      })
      .catch(() => {});
    void api
      .listTaskVerifications(task.id)
      .then((receipts) => {
        if (active) appStoreActions.setTaskVerifications(task.id, receipts);
      })
      .catch(() => {});
    if (task.prUrl && !isArchived && task.isolationType !== "worktree_cleaned") {
      void api
        .getTaskCiState(task.id)
        .then((ciState) => {
          if (!active) return;
          if (ciState) appStoreActions.upsertTaskCiState(ciState);
          else appStoreActions.removeTaskCiState(task.id);
        })
        .catch(() => {});
    }
    return () => {
      active = false;
    };
  }, [task.id, task.prUrl, task.isolationType, isArchived, loadNativeSwarm]);

  useEffect(() => {
    if (!isRunning || isArchived) {
      setSteerKeyHeld(false);
      return;
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey) setSteerKeyHeld(true);
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (!e.metaKey && !e.ctrlKey) setSteerKeyHeld(false);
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
    const timer = setInterval(() => setNowTs(Date.now()), 5000);
    return () => clearInterval(timer);
  }, [isRunning]);

  const elapsed = formatDuration(
    task.createdAt,
    isRunning ? nowTs : task.updatedAt ?? task.lastActivityAt
  );

  const handleChangeProvider = onChangeTaskProvider
    ? async (providerId: string) => {
        setSwitchingProvider(true);
        try {
          await onChangeTaskProvider(task.id, providerId);
        } finally {
          setSwitchingProvider(false);
        }
      }
    : undefined;

  const isSteerMode = isRunning && steerKeyHeld;

  const handleSendFollowup = async (opts?: { steerNow?: boolean }) => {
    const text = followupInput.trim();
    const attIds = imageAttachments.attachmentIds;
    if (
      (!text && attIds.length === 0) ||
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
      const effectiveMessage = text || t("artifactDrawer.imageOnlyFallback");
      if (isRunning && !opts?.steerNow) {
        const updated = await api.queueTaskFollowup(
          task.id,
          effectiveMessage,
          attIds
        );
        appStoreActions.setTaskQueuedFollowups(task.id, updated);
        setFollowupInput("");
        imageAttachments.clearAttachments();
      } else {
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
        if (tab === "diff") setTab("timeline");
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
      if (tab === "diff") setTab("timeline");
      onRefreshEvents(task.id);
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setSteeringFollowupId(null);
    }
  };

  return {
    ...git,
    teamPeerTasks,
    isRunning,
    isArchived,
    hasDiff,
    tab,
    setTab,
    switchToTimeline,
    expanded,
    toggleExpanded: () => setExpanded((v) => !v),
    nativeSwarm,
    swarmLoading,
    moreMenuOpen,
    toggleMoreMenu: () => setMoreMenuOpen((v) => !v),
    closeMoreMenu: () => setMoreMenuOpen(false),
    followupInput,
    setFollowupInput,
    sendingFollowup,
    steerKeyHeld,
    isSteerMode,
    steeringFollowupId,
    switchingProvider,
    queuedFollowups,
    feedback,
    nowTs,
    elapsed,
    drawerContainerRef,
    summaryScrollContainerRef,
    scrollContainerRef,
    contentContainerRef,
    handleContentScroll,
    showScrollToBottom,
    scrollToBottom,
    moreMenuRef,
    titleInputRef,
    editingTitle,
    titleDraft,
    setTitleDraft,
    savingTitle,
    imageAttachments,
    loadNativeSwarm,
    startTitleRename,
    cancelTitleRename,
    commitTitleRename,
    handleChangeProvider,
    handleSendFollowup,
    handleCancelQueuedFollowup,
    handleSteerQueuedNow,
  };
}
