import { useCallback, useEffect, useRef } from "react";
import { api } from "../lib/api";
import { appStore } from "../store/appStore";
import type { Task, TaskCiState, WorkflowRun } from "../types";
import {
  createInitialSliceVersions,
  type ApprovalDelta,
  type BackendBridgeApi,
  type BackendBridgeController,
  type BackendBridgeDeps,
  type BackendBridgeOptions,
} from "./backend-bridge/bridgeTypes";
import { hydrateBackendState } from "./backend-bridge/bridgeHydrator";

export type {
  BackendBridgeApi,
  BackendBridgeController,
  BackendBridgeDeps,
  BackendBridgeOptions,
};

/**
 * Returns true only when a `task-updated` payload changes fields that can alter
 * the backend Needs Attention inbox (skipping high-frequency streaming step/token heartbeats).
 */
export function doesTaskUpdateAffectAttention(
  prev: Task | undefined,
  next: Task
): boolean {
  if (!prev) return true;
  return (
    prev.status !== next.status ||
    prev.title !== next.title ||
    (prev.teamId ?? null) !== (next.teamId ?? null) ||
    (prev.memberName ?? "") !== (next.memberName ?? "") ||
    prev.isolationType !== next.isolationType ||
    (prev.branchName ?? null) !== (next.branchName ?? null) ||
    (prev.baseBranch ?? null) !== (next.baseBranch ?? null) ||
    (prev.prUrl ?? null) !== (next.prUrl ?? null) ||
    prev.diffFilesCount !== next.diffFilesCount ||
    prev.diffAdditions !== next.diffAdditions ||
    prev.diffDeletions !== next.diffDeletions ||
    (prev.verifyRetriesUsed ?? 0) !== (next.verifyRetriesUsed ?? 0) ||
    (prev.finalSummary ?? null) !== (next.finalSummary ?? null)
  );
}

export const ATTENTION_REFRESH_DEBOUNCE_MS = 250;
export const WINDOW_FOCUS_NOTIFY_THROTTLE_MS = 15_000;

/**
 * Pure bridge controller decoupled from React lifecycle for deterministic testing.
 * Guarantees listener-first startup, monotonic epoch & per-slice dirty version
 * protection during hydration, and leak-free cancellation on mid-setup dispose.
 */
export function createBackendBridge(
  options: BackendBridgeOptions,
  deps: BackendBridgeDeps = {}
): BackendBridgeController {
  const bridgeApi = deps.api ?? api;
  const store = deps.store ?? appStore;
  const attentionDebounceMs = Math.max(
    0,
    deps.attentionRefreshDebounceMs ?? ATTENTION_REFRESH_DEBOUNCE_MS
  );
  const focusThrottleMs = Math.max(
    0,
    deps.windowFocusThrottleMs ?? WINDOW_FOCUS_NOTIFY_THROTTLE_MS
  );

  let cancelled = false;
  let syncEpoch = 0;
  let skillsReqSeq = 0;
  let attentionReqSeq = 0;
  let attentionRefreshTimer: ReturnType<typeof setTimeout> | null = null;
  let lastFocusNotifiedAt = 0;
  let removeFocusListener: (() => void) | null = null;
  const unsubs: Array<() => void> = [];
  const sliceVersions = createInitialSliceVersions();

  const fetchAttentionInboxGuarded = () => {
    if (!bridgeApi.getAttentionInbox || cancelled) return;
    const reqSeq = ++attentionReqSeq;
    const attentionVersion = sliceVersions.attentionInbox;
    bridgeApi
      .getAttentionInbox()
      .then((snapshot) => {
        if (
          !cancelled &&
          reqSeq === attentionReqSeq &&
          sliceVersions.attentionInbox === attentionVersion
        ) {
          store.setAttentionInbox(snapshot);
        }
      })
      .catch(() => {});
  };

  const scheduleAttentionRefresh = () => {
    if (!bridgeApi.getAttentionInbox || cancelled) {
      return;
    }
    if (attentionRefreshTimer !== null) {
      clearTimeout(attentionRefreshTimer);
      attentionRefreshTimer = null;
    }
    attentionRefreshTimer = setTimeout(() => {
      attentionRefreshTimer = null;
      fetchAttentionInboxGuarded();
    }, attentionDebounceMs);
  };

  const fetchSkillsGuarded = () => {
    const reqSeq = ++skillsReqSeq;
    const skillsVersion = sliceVersions.skills;
    bridgeApi
      .listSkills()
      .then((skills) => {
        if (
          !cancelled &&
          reqSeq === skillsReqSeq &&
          sliceVersions.skills === skillsVersion
        ) {
          store.setSkills(skills);
        }
      })
      .catch(() => {});
  };

  const activeTaskTrackers = new Set<Map<string, Task>>();
  const activeApprovalTrackers = new Set<ApprovalDelta[]>();
  const activeWorkflowTrackers = new Set<Map<string, WorkflowRun>>();
  const activeCiStateTrackers = new Set<Map<string, TaskCiState | null>>();

  const reloadAll = async () => {
    if (cancelled) return;
    const epoch = ++syncEpoch;
    await hydrateBackendState({
      bridgeApi,
      store,
      options,
      sliceVersions,
      isCurrentEpoch: () => !cancelled && epoch === syncEpoch,
      isCancelled: () => cancelled,
      fetchSkillsGuarded,
      fetchAttentionInboxGuarded,
      activeTaskTrackers,
      activeApprovalTrackers,
      activeWorkflowTrackers,
      activeCiStateTrackers,
    });
  };

  const attach = async (p: Promise<() => void>) => {
    const unsub = await p;
    if (cancelled) {
      unsub();
      return;
    }
    unsubs.push(unsub);
  };

  const start = async () => {
    try {
      await Promise.all([
        attach(
          bridgeApi.onTasksUpdated((tasks) => {
            if (cancelled) return;
            sliceVersions.tasks += 1;
            for (const tracker of activeTaskTrackers) tracker.clear();
            store.setTasks(tasks);
            scheduleAttentionRefresh();
          })
        ),
        attach(
          bridgeApi.onTaskUpdated((task) => {
            if (cancelled) return;
            const prevTask = store
              .getState()
              .tasks.find((existing) => existing.id === task.id);
            for (const tracker of activeTaskTrackers) {
              tracker.set(task.id, task);
            }
            store.upsertTask(task);
            if (doesTaskUpdateAffectAttention(prevTask, task)) {
              scheduleAttentionRefresh();
            }
          })
        ),
        attach(
          bridgeApi.onProjectsUpdated((projects) => {
            if (cancelled) return;
            sliceVersions.projects += 1;
            store.setProjects(projects);
            scheduleAttentionRefresh();
          })
        ),
        attach(
          bridgeApi.onMasterMessagesUpdated((msgs) => {
            if (cancelled) return;
            sliceVersions.masterMessages += 1;
            store.setMasterMessages(msgs);
            const latestRole =
              msgs.length > 0 ? msgs[msgs.length - 1].role : null;
            if (latestRole !== "user") {
              const cur = store.getState();
              if (cur.masterStream.active) {
                sliceVersions.masterStream += 1;
                store.setMasterStream({
                  active: false,
                  role: "assistant",
                  text: "",
                });
              }
              if (cur.masterTrace.active) {
                sliceVersions.masterTrace += 1;
                store.setMasterTrace({ active: false, steps: [] });
              }
            }
          })
        ),
        attach(
          bridgeApi.onMasterBusy((evt) => {
            if (cancelled) return;
            sliceVersions.masterBusy += 1;
            store.setMasterBusy(evt);
          })
        ),
        attach(
          bridgeApi.onMasterStream((evt) => {
            if (cancelled) return;
            sliceVersions.masterStream += 1;
            store.setMasterStream(evt);
          })
        ),
        attach(
          bridgeApi.onMasterTrace((evt) => {
            if (cancelled) return;
            sliceVersions.masterTrace += 1;
            store.setMasterTrace(evt);
          })
        ),
        attach(
          bridgeApi.onMasterContextUsage((usage) => {
            if (cancelled) return;
            sliceVersions.masterContextUsage += 1;
            store.setMasterContextUsage(usage);
          })
        ),
        attach(
          bridgeApi.onHealthUpdated((health) => {
            if (cancelled) return;
            sliceVersions.health += 1;
            store.setHealth(health);
          })
        ),
        attach(
          bridgeApi.onSettingsUpdated((settings) => {
            if (cancelled) return;
            sliceVersions.settings += 1;
            const prevLang = store.getState().settings.language;
            store.setSettings(settings);
            scheduleAttentionRefresh();
            if (settings.language) {
              options.onSyncBackendLocale(settings.language);
              if (settings.language !== prevLang) {
                fetchSkillsGuarded();
              }
            }
          })
        ),
        attach(
          bridgeApi.onTaskStream((evt) => {
            if (cancelled) return;
            store.setTaskStream(evt);
          })
        ),
        attach(
          bridgeApi.onTaskQueuedFollowups((evt) => {
            if (cancelled) return;
            store.setTaskQueuedFollowups(evt.taskId, evt.items);
          })
        ),
        attach(
          bridgeApi.onApprovalRequested((approval) => {
            if (cancelled) return;
            for (const tracker of activeApprovalTrackers) {
              tracker.push({ kind: "upsert", approval });
            }
            store.upsertPendingApproval(approval);
            scheduleAttentionRefresh();
          })
        ),
        attach(
          bridgeApi.onApprovalResolved((evt) => {
            if (cancelled) return;
            for (const tracker of activeApprovalTrackers) {
              tracker.push({ kind: "remove", approvalId: evt.approvalId });
            }
            store.removePendingApproval(evt.approvalId);
            store.removeAttentionItem(`approval:${evt.approvalId}`);
            scheduleAttentionRefresh();
          })
        ),
        ...(bridgeApi.onAttentionInboxUpdated
          ? [
              attach(
                bridgeApi.onAttentionInboxUpdated((snapshot) => {
                  if (cancelled) return;
                  attentionReqSeq += 1;
                  sliceVersions.attentionInbox += 1;
                  store.setAttentionInbox(snapshot);
                })
              ),
            ]
          : []),
        attach(
          bridgeApi.onTeamsUpdated((teams) => {
            if (cancelled) return;
            sliceVersions.teams += 1;
            store.setTeams(teams);
            scheduleAttentionRefresh();
          })
        ),
        attach(
          bridgeApi.onSkillsChanged((skills) => {
            if (cancelled) return;
            skillsReqSeq += 1;
            sliceVersions.skills += 1;
            store.setSkills(skills);
          })
        ),
        ...(bridgeApi.onTaskVerificationUpdated
          ? [
              attach(
                bridgeApi.onTaskVerificationUpdated((evt) => {
                  if (cancelled || !evt?.receipt) return;
                  store.upsertVerificationReceipt({
                    ...evt.receipt,
                    taskId: evt.receipt.taskId || evt.taskId,
                  });
                  scheduleAttentionRefresh();
                })
              ),
            ]
          : []),
        ...(bridgeApi.onTaskCiUpdated
          ? [
              attach(
                bridgeApi.onTaskCiUpdated((evt) => {
                  if (cancelled || !evt?.taskId) return;
                  if (evt.ciState === null) {
                    for (const tracker of activeCiStateTrackers) {
                      tracker.set(evt.taskId, null);
                    }
                    store.removeTaskCiState(evt.taskId);
                    return;
                  }
                  const normalized: TaskCiState = {
                    ...evt.ciState,
                    taskId: evt.ciState.taskId || evt.taskId,
                  };
                  for (const tracker of activeCiStateTrackers) {
                    tracker.set(normalized.taskId, normalized);
                  }
                  store.upsertTaskCiState(normalized);
                })
              ),
            ]
          : []),
        ...(bridgeApi.onWorkflowRunUpdated
          ? [
              attach(
                bridgeApi.onWorkflowRunUpdated((evt) => {
                  if (cancelled || !evt?.workflowRun) return;
                  for (const tracker of activeWorkflowTrackers) {
                    tracker.set(evt.workflowRun.id, evt.workflowRun);
                  }
                  store.upsertWorkflowRun(evt.workflowRun);
                })
              ),
            ]
          : []),
        ...(bridgeApi.onBacklogUpdated
          ? [
              attach(
                bridgeApi.onBacklogUpdated((items) => {
                  if (cancelled) return;
                  sliceVersions.backlogItems += 1;
                  store.setBacklogItems(items);
                })
              ),
            ]
          : []),
        ...(bridgeApi.onContinuationsUpdated
          ? [
              attach(
                bridgeApi.onContinuationsUpdated((items) => {
                  if (cancelled) return;
                  sliceVersions.pendingContinuations += 1;
                  store.setPendingContinuations(items);
                })
              ),
            ]
          : []),
        attach(
          bridgeApi.onTaskEvent((ev) => {
            if (cancelled) return;
            options.onTaskEvent(ev);
          })
        ),
        attach(
          bridgeApi.onUiAction((evt) => {
            if (cancelled) return;
            options.onUiAction(evt);
          })
        ),
      ]);
    } catch (e) {
      if (!cancelled) options.onInitError(e);
      return;
    }

    if (cancelled) return;
    if (
      typeof window !== "undefined" &&
      typeof window.addEventListener === "function" &&
      bridgeApi.notifyWindowFocused &&
      !removeFocusListener
    ) {
      const onWindowFocus = () => {
        if (cancelled) return;
        const now = Date.now();
        if (now - lastFocusNotifiedAt < focusThrottleMs) {
          return;
        }
        lastFocusNotifiedAt = now;
        void bridgeApi.notifyWindowFocused?.().catch(() => {});
      };
      window.addEventListener("focus", onWindowFocus);
      removeFocusListener = () => {
        window.removeEventListener("focus", onWindowFocus);
      };
    }
    await reloadAll();
  };

  const dispose = () => {
    cancelled = true;
    syncEpoch += 1;
    skillsReqSeq += 1;
    attentionReqSeq += 1;
    if (attentionRefreshTimer !== null) {
      clearTimeout(attentionRefreshTimer);
      attentionRefreshTimer = null;
    }
    if (removeFocusListener) {
      removeFocusListener();
      removeFocusListener = null;
    }
    activeTaskTrackers.clear();
    activeApprovalTrackers.clear();
    activeWorkflowTrackers.clear();
    activeCiStateTrackers.clear();
    const toUnsub = unsubs.splice(0, unsubs.length);
    for (const u of toUnsub) u();
  };

  return { start, reloadAll, dispose };
}

/**
 * Single real-time bridge between backend events (Tauri / future native host)
 * and `appStore`. Keeps `App.tsx` purely focused on layout and ephemeral UI state.
 */
export function useBackendBridge({
  onSyncBackendLocale,
  onTaskEvent,
  onUiAction,
  onInitError,
}: BackendBridgeOptions) {
  const callbacksRef = useRef<BackendBridgeOptions>({
    onSyncBackendLocale,
    onTaskEvent,
    onUiAction,
    onInitError,
  });
  callbacksRef.current = {
    onSyncBackendLocale,
    onTaskEvent,
    onUiAction,
    onInitError,
  };

  const controllerRef = useRef<BackendBridgeController | null>(null);

  useEffect(() => {
    const bridge = createBackendBridge({
      onSyncBackendLocale: (lang) =>
        callbacksRef.current.onSyncBackendLocale(lang),
      onTaskEvent: (ev) => callbacksRef.current.onTaskEvent(ev),
      onUiAction: (evt) => callbacksRef.current.onUiAction(evt),
      onInitError: (err) => callbacksRef.current.onInitError(err),
    });
    controllerRef.current = bridge;
    void bridge.start();

    return () => {
      bridge.dispose();
      if (controllerRef.current === bridge) {
        controllerRef.current = null;
      }
    };
  }, []);

  const reloadAll = useCallback(async () => {
    await controllerRef.current?.reloadAll();
  }, []);

  return { reloadAll };
}
