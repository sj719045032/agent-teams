import { useCallback, useEffect, useRef } from "react";
import { api } from "../lib/api";
import { appStore, type AppStore } from "../store/appStore";
import type {
  BacklogItem,
  PendingApproval,
  PendingContinuation,
  Task,
  TaskEvent,
  UiActionEvent,
  WorkflowRun,
} from "../types";

export interface BackendBridgeOptions {
  onSyncBackendLocale: (lang: string) => void;
  onTaskEvent: (ev: TaskEvent) => void;
  onUiAction: (evt: UiActionEvent) => void;
  onInitError: (error: unknown) => void;
}

export type BackendBridgeApi = Pick<
  typeof api,
  | "listProjects"
  | "listTasks"
  | "listMasterMessages"
  | "getMasterRuntimeState"
  | "getSettings"
  | "listAvailableModels"
  | "detectProviders"
  | "listSkills"
  | "checkHealth"
  | "listPendingApprovals"
  | "listTeams"
  | "onTasksUpdated"
  | "onTaskUpdated"
  | "onProjectsUpdated"
  | "onMasterMessagesUpdated"
  | "onMasterBusy"
  | "onMasterStream"
  | "onMasterTrace"
  | "onMasterContextUsage"
  | "onHealthUpdated"
  | "onSettingsUpdated"
  | "onTaskStream"
  | "onTaskQueuedFollowups"
  | "onApprovalRequested"
  | "onApprovalResolved"
  | "onTeamsUpdated"
  | "onSkillsChanged"
  | "onTaskEvent"
  | "onUiAction"
> &
  Partial<
    Pick<
      typeof api,
      | "listWorkflowRuns"
      | "onTaskVerificationUpdated"
      | "onWorkflowRunUpdated"
      | "listBacklogItems"
      | "listPendingContinuations"
      | "onBacklogUpdated"
      | "onContinuationsUpdated"
    >
  >;

export interface BackendBridgeDeps {
  api?: BackendBridgeApi;
  store?: AppStore;
}

export interface BackendBridgeController {
  start: () => Promise<void>;
  reloadAll: () => Promise<void>;
  dispose: () => void;
}

type ApprovalDelta =
  | { kind: "upsert"; approval: PendingApproval }
  | { kind: "remove"; approvalId: string };

function mergeTasksWithDeltas(
  snapshot: Task[],
  deltas: Map<string, Task>
): Task[] {
  if (deltas.size === 0) return snapshot;
  const seen = new Set<string>();
  const updatedSnapshot = snapshot.map((task) => {
    const newer = deltas.get(task.id);
    if (newer) {
      seen.add(task.id);
      return { ...task, ...newer };
    }
    return task;
  });
  const added: Task[] = [];
  for (const [id, task] of deltas) {
    if (!seen.has(id)) {
      added.push(task);
    }
  }
  return added.length > 0 ? [...added, ...updatedSnapshot] : updatedSnapshot;
}

function mergeApprovalsWithDeltas(
  snapshot: PendingApproval[],
  deltas: ApprovalDelta[]
): PendingApproval[] {
  if (deltas.length === 0) return snapshot;
  const byId = new Map<string, PendingApproval>();
  for (const item of snapshot) {
    byId.set(item.approvalId, item);
  }
  for (const delta of deltas) {
    if (delta.kind === "upsert") {
      byId.set(delta.approval.approvalId, delta.approval);
    } else {
      byId.delete(delta.approvalId);
    }
  }
  return Array.from(byId.values()).sort((a, b) => a.createdAt - b.createdAt);
}

function mergeWorkflowRunsWithDeltas(
  snapshot: WorkflowRun[],
  deltas: Map<string, WorkflowRun>
): WorkflowRun[] {
  if (deltas.size === 0) {
    return snapshot.slice().sort((a, b) => b.updatedAt - a.updatedAt);
  }
  const byId = new Map<string, WorkflowRun>();
  for (const run of snapshot) {
    byId.set(run.id, run);
  }
  for (const [id, run] of deltas) {
    byId.set(id, run);
  }
  return Array.from(byId.values()).sort((a, b) => b.updatedAt - a.updatedAt);
}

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

  let cancelled = false;
  let syncEpoch = 0;
  let skillsReqSeq = 0;
  const unsubs: Array<() => void> = [];

  const sliceVersions = {
    projects: 0,
    tasks: 0,
    masterMessages: 0,
    masterBusy: 0,
    masterStream: 0,
    masterTrace: 0,
    masterContextUsage: 0,
    settings: 0,
    health: 0,
    teams: 0,
    skills: 0,
    backlogItems: 0,
    pendingContinuations: 0,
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

  const reloadAll = async () => {
    if (cancelled) return;

    const epoch = ++syncEpoch;
    const captured = { ...sliceVersions };
    const taskDeltas = new Map<string, Task>();
    const approvalDeltas: ApprovalDelta[] = [];
    const workflowDeltas = new Map<string, WorkflowRun>();
    activeTaskTrackers.add(taskDeltas);
    activeApprovalTrackers.add(approvalDeltas);
    activeWorkflowTrackers.add(workflowDeltas);

    const isCurrentEpoch = () => !cancelled && epoch === syncEpoch;

    // Kick off secondary background hydrations with the same epoch & slice guards
    bridgeApi
      .listAvailableModels(false)
      .then((models) => {
        if (isCurrentEpoch()) {
          store.setAvailableModels(models);
        }
      })
      .catch(() => {});

    bridgeApi
      .detectProviders()
      .then((providers) => {
        if (isCurrentEpoch()) {
          store.setProviders(providers);
        }
      })
      .catch(() => {});

    fetchSkillsGuarded();

    bridgeApi
      .checkHealth()
      .then((health) => {
        if (isCurrentEpoch() && sliceVersions.health === captured.health) {
          store.setHealth(health);
        }
      })
      .catch(() => {});

    bridgeApi
      .listPendingApprovals()
      .then((approvals) => {
        if (isCurrentEpoch()) {
          store.setPendingApprovals(
            mergeApprovalsWithDeltas(approvals, approvalDeltas)
          );
        }
      })
      .catch(() => {})
      .finally(() => {
        activeApprovalTrackers.delete(approvalDeltas);
      });

    bridgeApi
      .listTeams()
      .then((teams) => {
        if (isCurrentEpoch() && sliceVersions.teams === captured.teams) {
          store.setTeams(teams);
        }
      })
      .catch(() => {});

    if (bridgeApi.listWorkflowRuns) {
      bridgeApi
        .listWorkflowRuns(null)
        .catch(() => [] as WorkflowRun[])
        .then((runs) => {
          if (isCurrentEpoch()) {
            store.setWorkflowRuns(
              mergeWorkflowRunsWithDeltas(runs, workflowDeltas)
            );
          }
        })
        .catch(() => {})
        .finally(() => {
          activeWorkflowTrackers.delete(workflowDeltas);
        });
    } else {
      activeWorkflowTrackers.delete(workflowDeltas);
    }

    if (bridgeApi.listBacklogItems) {
      bridgeApi
        .listBacklogItems(null, true)
        .catch(() => [] as BacklogItem[])
        .then((items) => {
          if (
            isCurrentEpoch() &&
            sliceVersions.backlogItems === captured.backlogItems
          ) {
            store.setBacklogItems(items);
          }
        })
        .catch(() => {});
    }

    if (bridgeApi.listPendingContinuations) {
      bridgeApi
        .listPendingContinuations()
        .catch(() => [] as PendingContinuation[])
        .then((items) => {
          if (
            isCurrentEpoch() &&
            sliceVersions.pendingContinuations === captured.pendingContinuations
          ) {
            store.setPendingContinuations(items);
          }
        })
        .catch(() => {});
    }

    bridgeApi
      .getMasterRuntimeState()
      .then((runtime) => {
        if (!isCurrentEpoch()) return;
        if (sliceVersions.masterBusy === captured.masterBusy) {
          store.setMasterBusy({
            busy: runtime.busy,
            statusText: runtime.statusText,
          });
        }
        if (sliceVersions.masterStream === captured.masterStream) {
          store.setMasterStream(runtime.stream);
        }
        if (sliceVersions.masterTrace === captured.masterTrace) {
          store.setMasterTrace(runtime.trace);
        }
        if (
          runtime.contextUsage &&
          sliceVersions.masterContextUsage === captured.masterContextUsage
        ) {
          store.setMasterContextUsage(runtime.contextUsage);
        }
      })
      .catch(() => {});

    try {
      const [projects, tasks, masterMessages, settings] = await Promise.all([
        bridgeApi.listProjects(),
        bridgeApi.listTasks(true),
        bridgeApi.listMasterMessages(),
        bridgeApi.getSettings(),
      ]);

      if (!isCurrentEpoch()) return;

      if (sliceVersions.projects === captured.projects) {
        store.setProjects(projects);
      }
      if (sliceVersions.tasks === captured.tasks) {
        store.setTasks(mergeTasksWithDeltas(tasks, taskDeltas));
      }
      if (sliceVersions.masterMessages === captured.masterMessages) {
        store.setMasterMessages(masterMessages);
      }
      if (sliceVersions.settings === captured.settings) {
        store.setSettings(settings);
        if (settings.language) {
          options.onSyncBackendLocale(settings.language);
        }
      }
    } catch (e) {
      if (!cancelled) {
        options.onInitError(e);
      }
    } finally {
      activeTaskTrackers.delete(taskDeltas);
    }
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
            for (const tracker of activeTaskTrackers) {
              tracker.clear();
            }
            store.setTasks(tasks);
          })
        ),
        attach(
          bridgeApi.onTaskUpdated((task) => {
            if (cancelled) return;
            for (const tracker of activeTaskTrackers) {
              tracker.set(task.id, task);
            }
            store.upsertTask(task);
          })
        ),
        attach(
          bridgeApi.onProjectsUpdated((projects) => {
            if (cancelled) return;
            sliceVersions.projects += 1;
            store.setProjects(projects);
          })
        ),
        attach(
          bridgeApi.onMasterMessagesUpdated((msgs) => {
            if (cancelled) return;
            sliceVersions.masterMessages += 1;
            store.setMasterMessages(msgs);
            const latestRole = msgs.length > 0 ? msgs[msgs.length - 1].role : null;
            // Clear live stream/trace once an assistant/system reply lands (or chat resets),
            // without wiping an active stream when a user message is appended.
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
          })
        ),
        attach(
          bridgeApi.onApprovalResolved((evt) => {
            if (cancelled) return;
            for (const tracker of activeApprovalTrackers) {
              tracker.push({ kind: "remove", approvalId: evt.approvalId });
            }
            store.removePendingApproval(evt.approvalId);
          })
        ),
        attach(
          bridgeApi.onTeamsUpdated((teams) => {
            if (cancelled) return;
            sliceVersions.teams += 1;
            store.setTeams(teams);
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
      if (!cancelled) {
        options.onInitError(e);
      }
      return;
    }

    if (cancelled) return;
    await reloadAll();
  };

  const dispose = () => {
    cancelled = true;
    syncEpoch += 1;
    skillsReqSeq += 1;
    activeTaskTrackers.clear();
    activeApprovalTrackers.clear();
    activeWorkflowTrackers.clear();
    const toUnsub = unsubs.splice(0, unsubs.length);
    for (const u of toUnsub) {
      u();
    }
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
      onSyncBackendLocale: (lang) => callbacksRef.current.onSyncBackendLocale(lang),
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
