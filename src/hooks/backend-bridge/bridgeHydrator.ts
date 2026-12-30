import type { AppStore } from "../../store/appStore";
import type {
  BacklogItem,
  PendingContinuation,
  Task,
  TaskCiState,
  WorkflowRun,
} from "../../types";
import {
  mergeApprovalsWithDeltas,
  mergeTaskCiStatesWithDeltas,
  mergeTasksWithDeltas,
  mergeWorkflowRunsWithDeltas,
  type ApprovalDelta,
  type BackendBridgeApi,
  type BackendBridgeOptions,
  type BridgeSliceVersions,
} from "./bridgeTypes";

export interface HydrateBackendParams {
  bridgeApi: BackendBridgeApi;
  store: AppStore;
  options: BackendBridgeOptions;
  sliceVersions: BridgeSliceVersions;
  isCurrentEpoch: () => boolean;
  isCancelled: () => boolean;
  fetchSkillsGuarded: () => void;
  fetchAttentionInboxGuarded: () => void;
  activeTaskTrackers: Set<Map<string, Task>>;
  activeApprovalTrackers: Set<ApprovalDelta[]>;
  activeWorkflowTrackers: Set<Map<string, WorkflowRun>>;
  activeCiStateTrackers: Set<Map<string, TaskCiState | null>>;
}

export async function hydrateBackendState({
  bridgeApi,
  store,
  options,
  sliceVersions,
  isCurrentEpoch,
  isCancelled,
  fetchSkillsGuarded,
  fetchAttentionInboxGuarded,
  activeTaskTrackers,
  activeApprovalTrackers,
  activeWorkflowTrackers,
  activeCiStateTrackers,
}: HydrateBackendParams): Promise<void> {
  const captured = { ...sliceVersions };
  const taskDeltas = new Map<string, Task>();
  const approvalDeltas: ApprovalDelta[] = [];
  const workflowDeltas = new Map<string, WorkflowRun>();
  const ciStateDeltas = new Map<string, TaskCiState | null>();
  activeTaskTrackers.add(taskDeltas);
  activeApprovalTrackers.add(approvalDeltas);
  activeWorkflowTrackers.add(workflowDeltas);
  activeCiStateTrackers.add(ciStateDeltas);

  bridgeApi
    .listAvailableModels(false)
    .then((models) => {
      if (isCurrentEpoch()) store.setAvailableModels(models);
    })
    .catch(() => {});

  bridgeApi
    .detectProviders()
    .then((providers) => {
      if (isCurrentEpoch()) store.setProviders(providers);
    })
    .catch(() => {});

  fetchSkillsGuarded();
  fetchAttentionInboxGuarded();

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

  if (bridgeApi.listTaskCiStates) {
    bridgeApi
      .listTaskCiStates()
      .then((states) => {
        if (isCurrentEpoch()) {
          store.setTaskCiStates(
            mergeTaskCiStatesWithDeltas(states, ciStateDeltas)
          );
        }
      })
      .catch(() => {})
      .finally(() => {
        activeCiStateTrackers.delete(ciStateDeltas);
      });
  } else {
    activeCiStateTrackers.delete(ciStateDeltas);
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
    if (!isCancelled()) {
      options.onInitError(e);
    }
  } finally {
    activeTaskTrackers.delete(taskDeltas);
  }
}
