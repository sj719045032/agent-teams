import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  NativeMultiAgentSnapshot,
  QueuedTaskFollowup,
  TeamDetail,
  WorkspaceDeliverable,
} from "../../types";
import { api } from "../../lib/api";
import { appStoreActions, useAppStore } from "../../store/appStore";
import { getTaskStatusFlags, isTeamNotDisbanded } from "../../utils/status";
import { assessTeamDisbandSafety } from "../../utils/closureSafety";
import { useI18n } from "../../i18n";
import { useImageAttachments } from "../../hooks/useImageAttachments";
import { useStickyAutoScroll } from "../../hooks/useStickyAutoScroll";
import { useWorkspaceGitActions } from "./useWorkspaceGitActions";
import {
  type WorkDrawerTab,
  computeTabOnMemberSwitch,
  deriveDeliverablesFromTasks,
  resolveDefaultTeamMemberId,
  resolveDefaultTeamTab,
} from "./types";

const EMPTY_QUEUED_FOLLOWUPS: QueuedTaskFollowup[] = [];

export interface UseTeamWorkDrawerControllerParams {
  teams: TeamDetail[];
  teamId: string | null;
  initialMemberId?: string | null;
  initialTab?: WorkDrawerTab;
  navSeq?: number;
  inspectedMemberId?: string | null;
  onSelectMemberId?: (memberId: string | null) => void;
  onSelectTab?: (tab: WorkDrawerTab) => void;
  isTopLayer: boolean;
  pinned: boolean;
  nativeDropEnabled: boolean;
  onRefreshEvents?: (taskId: string) => void;
  onPostMessage: (
    teamId: string,
    content: string,
    attachmentIds?: string[]
  ) => Promise<void>;
  onChangeTaskProvider?: (
    taskId: string,
    provider: string
  ) => Promise<void> | void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
}

export function useTeamWorkDrawerController({
  teams,
  teamId,
  initialMemberId = null,
  initialTab,
  navSeq,
  inspectedMemberId,
  onSelectMemberId,
  onSelectTab,
  isTopLayer,
  pinned,
  nativeDropEnabled,
  onRefreshEvents,
  onPostMessage,
  onChangeTaskProvider,
  onQuickMerge,
}: UseTeamWorkDrawerControllerParams) {
  const { t } = useI18n();
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const pendingContinuations = useAppStore((s) => s.pendingContinuations);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);

  const [expanded, setExpanded] = useState(false);
  const [remoteDetail, setRemoteDetail] = useState<TeamDetail | null>(null);
  const [loadingRemote, setLoadingRemote] = useState(false);
  const [remoteFailedTeamId, setRemoteFailedTeamId] = useState<string | null>(
    null
  );
  const [remoteDeliverables, setRemoteDeliverables] = useState<
    WorkspaceDeliverable[] | null
  >(null);
  const [focusedWorkspaceKey, setFocusedWorkspaceKey] = useState<string | null>(
    null
  );

  const [internalMemberId, setInternalMemberId] = useState<string | null>(
    initialMemberId
  );
  const activeMemberId =
    inspectedMemberId !== undefined ? inspectedMemberId : internalMemberId;

  const setActiveMemberId = useCallback(
    (nextId: string | null) => {
      setInternalMemberId(nextId);
      onSelectMemberId?.(nextId);
    },
    [onSelectMemberId]
  );

  const teamInStore = useMemo(() => {
    if (!teamId) return null;
    return teams.find((x) => x.team.id === teamId) ?? null;
  }, [teams, teamId]);

  useEffect(() => {
    if (!teamId || teamInStore) {
      setLoadingRemote(false);
      setRemoteFailedTeamId(null);
      return;
    }
    let cancelled = false;
    setLoadingRemote(true);
    setRemoteFailedTeamId(null);
    api
      .getTeamDetail(teamId)
      .then((detail) => {
        if (!cancelled) {
          setRemoteDetail(detail);
          setRemoteFailedTeamId(null);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setRemoteDetail((prev) => (prev?.team.id === teamId ? null : prev));
          setRemoteFailedTeamId(teamId);
        }
      })
      .finally(() => {
        if (!cancelled) setLoadingRemote(false);
      });
    return () => {
      cancelled = true;
    };
  }, [teamId, teamInStore]);

  const current = useMemo(() => {
    if (teamId) {
      if (teamInStore) return teamInStore;
      if (remoteDetail?.team.id === teamId) return remoteDetail;
      return null;
    }
    return teams[0] ?? null;
  }, [teams, teamId, teamInStore, remoteDetail]);

  const resolvedTeamId = current?.team.id ?? null;

  const [tab, setLocalTab] = useState<WorkDrawerTab>(() =>
    resolveDefaultTeamTab(current, initialTab, initialMemberId)
  );

  const setTab = useCallback(
    (next: WorkDrawerTab) => {
      setLocalTab(next);
      onSelectTab?.(next);
    },
    [onSelectTab]
  );

  // ONLY sync local `tab` & `internalMemberId` when an explicit external navigation occurs
  // (`teamId` changes or `navSeq` increments), NEVER when the user switches members or tabs
  // internally (fixes P1-3 tab hijack regression).
  const lastNavKeyRef = useRef<string>(`${teamId ?? ""}::${navSeq ?? 0}`);
  useEffect(() => {
    const nextNavKey = `${teamId ?? ""}::${navSeq ?? 0}`;
    if (nextNavKey === lastNavKeyRef.current) return;
    lastNavKeyRef.current = nextNavKey;
    setInternalMemberId(initialMemberId);
    setLocalTab(resolveDefaultTeamTab(current, initialTab, initialMemberId));
  }, [teamId, navSeq, initialTab, initialMemberId, current]);

  // Sequence-guarded deliverables fetching (fixes P2-6 out-of-order response overwrite).
  const deliverablesReqSeqRef = useRef(0);
  const loadDeliverables = useCallback(() => {
    if (!resolvedTeamId) return;
    const reqSeq = ++deliverablesReqSeqRef.current;
    api
      .getTeamWorkspaces(resolvedTeamId)
      .then((list) => {
        if (reqSeq !== deliverablesReqSeqRef.current) return;
        setRemoteDeliverables(list);
      })
      .catch(() => {});
  }, [resolvedTeamId]);

  const membersFingerprint = useMemo(
    () =>
      (current?.members ?? [])
        .map(
          (m) =>
            `${m.id}:${m.status}:${m.prUrl ?? ""}:${m.diffFilesCount}:${m.diffAdditions}:${m.diffDeletions}:${m.isolationType}`
        )
        .join("|"),
    [current?.members]
  );

  useEffect(() => {
    deliverablesReqSeqRef.current += 1;
    setRemoteDeliverables(null);
    return () => {
      deliverablesReqSeqRef.current += 1;
    };
  }, [resolvedTeamId]);

  useEffect(() => {
    if (!resolvedTeamId) return;
    loadDeliverables();
  }, [resolvedTeamId, membersFingerprint, loadDeliverables]);

  const fallbackDeliverables = useMemo(
    () => deriveDeliverablesFromTasks(current?.members ?? []),
    [current?.members]
  );
  const deliverables = useMemo(() => {
    if (remoteDeliverables && remoteDeliverables.length > 0) {
      return remoteDeliverables;
    }
    return fallbackDeliverables;
  }, [remoteDeliverables, fallbackDeliverables]);

  const isMultiWorkspace = deliverables.length > 1;
  const singleDeliverable = deliverables.length === 1 ? deliverables[0] : null;

  const activeMember = useMemo(() => {
    if (!current || current.members.length === 0) return null;
    if (activeMemberId) {
      return (
        current.members.find((m) => m.id === activeMemberId) ??
        current.members[0]
      );
    }
    return null;
  }, [current, activeMemberId]);

  // Shared default-member policy aligned with `App.tsx` (fixes P2-5).
  const timelineMember = useMemo(() => {
    if (activeMember) return activeMember;
    if (!current || current.members.length === 0) return null;
    const defaultId = resolveDefaultTeamMemberId(current.members);
    return (
      (defaultId
        ? current.members.find((m) => m.id === defaultId)
        : undefined) ?? current.members[0]
    );
  }, [activeMember, current]);

  // When viewing timeline (including for historical `remoteDetail` not in store), ensure the
  // parent event loader tracks and refreshes `timelineMember.id` (fixes P2-5).
  useEffect(() => {
    if (tab !== "timeline" || !timelineMember) return;
    if (!activeMemberId) {
      setActiveMemberId(timelineMember.id);
    }
    onRefreshEvents?.(timelineMember.id);
  }, [tab, timelineMember?.id, activeMemberId, setActiveMemberId, onRefreshEvents]);

  const [feedback, setFeedback] = useState<{
    type: "ok" | "err";
    text: string;
  } | null>(null);

  const singleGit = useWorkspaceGitActions({
    deliverable: singleDeliverable,
    activeDiffTab: tab === "diff" && !isMultiWorkspace,
    onQuickMerge,
    onRefreshDeliverables: loadDeliverables,
    setFeedback,
  });

  useEffect(() => {
    if (!singleDeliverable) return;
    const ownerId = singleDeliverable.ownerTaskId;
    api
      .listTaskVerifications(ownerId)
      .then((receipts) => appStoreActions.setTaskVerifications(ownerId, receipts))
      .catch(() => {});
  }, [singleDeliverable?.ownerTaskId]);

  // Board composer state
  const [boardInput, setBoardInput] = useState("");
  const [sendingBoard, setSendingBoard] = useState(false);
  const drawerContainerRef = useRef<HTMLDivElement>(null);
  const boardInputRef = useRef<HTMLInputElement>(null);

  const canPostBoard = Boolean(current && isTeamNotDisbanded(current));
  const boardAttachments = useImageAttachments({
    disabled: sendingBoard || !canPostBoard,
    nativeDropEnabled:
      nativeDropEnabled && isTopLayer && canPostBoard && tab === "board",
    dropTargetRef: pinned ? drawerContainerRef : undefined,
    resetKey: resolvedTeamId,
  });

  const {
    scrollContainerRef: boardScrollRef,
    contentContainerRef: boardContentRef,
    handleScroll: handleBoardScroll,
    showScrollToBottom: showBoardScrollToBottom,
    scrollToBottom: scrollBoardToBottom,
    engageSticky: engageBoardSticky,
  } = useStickyAutoScroll({
    resetKey: `${resolvedTeamId ?? ""}:${tab === "board"}`,
    enabled: Boolean(current) && tab === "board",
  });

  // Member timeline & followup state
  const [switchingProvider, setSwitchingProvider] = useState(false);
  const [nativeSwarm, setNativeSwarm] =
    useState<NativeMultiAgentSnapshot | null>(null);
  const [swarmLoading, setSwarmLoading] = useState(false);
  const [followupInput, setFollowupInput] = useState("");
  const [sendingFollowup, setSendingFollowup] = useState(false);
  const [steerKeyHeld, setSteerKeyHeld] = useState(false);
  const [steeringFollowupId, setSteeringFollowupId] = useState<string | null>(
    null
  );
  const [nowTs, setNowTs] = useState(() => Date.now());

  const timelineMemberFlags = timelineMember
    ? getTaskStatusFlags(timelineMember)
    : null;
  const queuedFollowups = useAppStore((s) =>
    timelineMember
      ? s.taskQueuedFollowups[timelineMember.id] ?? EMPTY_QUEUED_FOLLOWUPS
      : EMPTY_QUEUED_FOLLOWUPS
  );
  const memberAttachments = useImageAttachments({
    disabled:
      !timelineMember ||
      Boolean(timelineMemberFlags?.isArchived) ||
      sendingFollowup,
    nativeDropEnabled:
      nativeDropEnabled &&
      isTopLayer &&
      tab === "timeline" &&
      Boolean(timelineMember) &&
      !timelineMemberFlags?.isArchived,
    dropTargetRef: pinned ? drawerContainerRef : undefined,
    resetKey: timelineMember?.id ?? null,
  });

  const {
    scrollContainerRef: timelineScrollRef,
    contentContainerRef: timelineContentRef,
    handleScroll: handleTimelineScroll,
    showScrollToBottom: showTimelineScrollToBottom,
    scrollToBottom: scrollTimelineToBottom,
    engageSticky: engageTimelineSticky,
  } = useStickyAutoScroll({
    resetKey: `${timelineMember?.id ?? ""}:${tab}`,
    enabled: tab === "timeline" && Boolean(timelineMember),
  });

  useEffect(() => {
    if (!timelineMember) {
      setNativeSwarm(null);
      return;
    }
    let active = true;
    api
      .getTaskNativeSwarm(timelineMember.id)
      .then((snap) => {
        if (!active) return;
        setNativeSwarm(snap && snap.agents.length > 0 ? snap : null);
      })
      .catch(() => {
        if (active) setNativeSwarm(null);
      });
    api
      .listQueuedTaskFollowups(timelineMember.id)
      .then((items) => {
        if (active) {
          appStoreActions.setTaskQueuedFollowups(timelineMember.id, items);
        }
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [timelineMember?.id]);

  useEffect(() => {
    if (!timelineMemberFlags?.isRunning) return;
    const timer = setInterval(() => setNowTs(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [timelineMemberFlags?.isRunning]);

  useEffect(() => {
    if (!timelineMemberFlags?.isRunning || timelineMemberFlags.isArchived) {
      setSteerKeyHeld(false);
      return;
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey) setSteerKeyHeld(true);
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (!e.metaKey && !e.ctrlKey) setSteerKeyHeld(false);
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [timelineMemberFlags?.isRunning, timelineMemberFlags?.isArchived]);

  const currentDisbandPreflight = useMemo(
    () =>
      current
        ? assessTeamDisbandSafety(current, {
            workflowRuns,
            pendingContinuations,
            pendingApprovals,
          })
        : null,
    [current, workflowRuns, pendingContinuations, pendingApprovals]
  );

  const handleBoardSubmit = async (e?: React.FormEvent) => {
    e?.preventDefault();
    const text = boardInput.trim();
    const attIds = boardAttachments.attachmentIds;
    if (
      !current ||
      sendingBoard ||
      boardAttachments.uploading ||
      (!text && attIds.length === 0)
    ) {
      return;
    }
    engageBoardSticky();
    setSendingBoard(true);
    try {
      const effectiveText = text || t("team.imageOnlyFallback");
      await onPostMessage(current.team.id, effectiveText, attIds);
      setBoardInput("");
      boardAttachments.clearAttachments();
    } catch {
      // Caller surfaces toast
    } finally {
      setSendingBoard(false);
    }
  };

  const handleSendFollowup = async (opts?: { steerNow?: boolean }) => {
    const steerNow = Boolean(opts?.steerNow);
    if (!timelineMember || sendingFollowup || memberAttachments.uploading) {
      return;
    }
    const text = followupInput.trim();
    const attIds = memberAttachments.attachmentIds;
    if (!text && attIds.length === 0) return;
    const effectiveText = text || t("artifactDrawer.imageOnlyFallback");
    setSendingFollowup(true);
    engageTimelineSticky();
    try {
      if (timelineMemberFlags?.isRunning && !steerNow) {
        const items = await api.queueTaskFollowup(
          timelineMember.id,
          effectiveText,
          attIds
        );
        appStoreActions.setTaskQueuedFollowups(timelineMember.id, items);
      } else {
        await api.sendToTask(
          timelineMember.id,
          effectiveText,
          undefined,
          false,
          undefined,
          attIds
        );
        onRefreshEvents?.(timelineMember.id);
      }
      setFollowupInput("");
      memberAttachments.clearAttachments();
    } catch (e) {
      appStoreActions.pushToast({ type: "error", text: String(e) });
    } finally {
      setSendingFollowup(false);
    }
  };

  const handleSteerQueuedNow = async (followupId: string) => {
    if (!timelineMember) return;
    setSteeringFollowupId(followupId);
    try {
      await api.sendQueuedTaskFollowupNow(timelineMember.id, followupId);
      const items = await api.listQueuedTaskFollowups(timelineMember.id);
      appStoreActions.setTaskQueuedFollowups(timelineMember.id, items);
      onRefreshEvents?.(timelineMember.id);
    } catch (e) {
      appStoreActions.pushToast({ type: "error", text: String(e) });
    } finally {
      setSteeringFollowupId(null);
    }
  };

  const handleCancelQueuedFollowup = async (followupId: string) => {
    if (!timelineMember) return;
    try {
      const items = await api.cancelQueuedTaskFollowup(
        timelineMember.id,
        followupId
      );
      appStoreActions.setTaskQueuedFollowups(timelineMember.id, items);
    } catch (e) {
      appStoreActions.pushToast({ type: "error", text: String(e) });
    }
  };

  const insertMention = (memberName: string) => {
    const tag = `@${memberName} `;
    setTab("board");
    setBoardInput((prev) =>
      prev.includes(tag) ? prev : prev ? `${prev.trimEnd()} ${tag}` : tag
    );
    requestAnimationFrame(() => boardInputRef.current?.focus());
  };

  const handleSelectMember = (memberId: string | null) => {
    setActiveMemberId(memberId);
    const nextTab = computeTabOnMemberSwitch(tab, memberId);
    if (nextTab !== tab) {
      setTab(nextTab);
    }
    if (memberId) {
      onRefreshEvents?.(memberId);
    }
  };

  const handleInspectMemberTimeline = (memberId: string) => {
    setActiveMemberId(memberId);
    setTab("timeline");
    onRefreshEvents?.(memberId);
  };

  const handleFocusWorkspace = (workspaceKey: string) => {
    setFocusedWorkspaceKey(workspaceKey);
    setTab("diff");
  };

  const handleChangeMemberProvider = async (
    memberTaskId: string,
    providerId: string
  ) => {
    if (!onChangeTaskProvider || switchingProvider) return;
    setSwitchingProvider(true);
    try {
      await onChangeTaskProvider(memberTaskId, providerId);
    } finally {
      setSwitchingProvider(false);
    }
  };

  const handleRefreshNativeSwarm = () => {
    if (!timelineMember) return;
    setSwarmLoading(true);
    api
      .getTaskNativeSwarm(timelineMember.id)
      .then((snap) =>
        setNativeSwarm(snap && snap.agents.length > 0 ? snap : null)
      )
      .finally(() => setSwarmLoading(false));
  };

  const totalDiffStats = useMemo(() => {
    let add = 0;
    let del = 0;
    for (const d of deliverables) {
      add += d.diffAdditions;
      del += d.diffDeletions;
    }
    if (
      !isMultiWorkspace &&
      singleGit.diff &&
      (singleGit.diff.files.length > 0 ||
        singleGit.diff.totalAdditions > 0 ||
        singleGit.diff.totalDeletions > 0)
    ) {
      add = singleGit.diff.totalAdditions;
      del = singleGit.diff.totalDeletions;
    }
    return { add, del, hasAny: add > 0 || del > 0 };
  }, [deliverables, isMultiWorkspace, singleGit.diff]);

  const showBoardComposer =
    Boolean(current) &&
    canPostBoard &&
    (tab === "board" || (tab === "summary" && !activeMember));
  const showMemberFollowupComposer =
    Boolean(timelineMember) &&
    !timelineMemberFlags?.isArchived &&
    (tab === "timeline" || tab === "swarm");

  return {
    current,
    teamInStore,
    loadingRemote,
    remoteFailedTeamId,
    expanded,
    toggleExpanded: () => setExpanded((v) => !v),
    tab,
    setTab,
    activeMemberId,
    activeMember,
    timelineMember,
    timelineMemberFlags,
    deliverables,
    isMultiWorkspace,
    singleDeliverable,
    focusedWorkspaceKey,
    setFocusedWorkspaceKey,
    loadDeliverables,
    singleGit,
    feedback,
    currentDisbandPreflight,
    totalDiffStats,
    drawerContainerRef,
    boardInput,
    setBoardInput,
    sendingBoard,
    boardInputRef,
    canPostBoard,
    boardAttachments,
    boardScrollRef,
    boardContentRef,
    handleBoardScroll,
    showBoardScrollToBottom,
    scrollBoardToBottom,
    handleBoardSubmit,
    switchingProvider,
    nativeSwarm,
    swarmLoading,
    handleRefreshNativeSwarm,
    followupInput,
    setFollowupInput,
    sendingFollowup,
    steerKeyHeld,
    steeringFollowupId,
    queuedFollowups,
    memberAttachments,
    timelineScrollRef,
    timelineContentRef,
    handleTimelineScroll,
    showTimelineScrollToBottom,
    scrollTimelineToBottom,
    nowTs,
    showBoardComposer,
    showMemberFollowupComposer,
    insertMention,
    handleSelectMember,
    handleInspectMemberTimeline,
    handleFocusWorkspace,
    handleChangeMemberProvider,
    handleSendFollowup,
    handleSteerQueuedNow,
    handleCancelQueuedFollowup,
  };
}
