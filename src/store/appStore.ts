import { useCallback, useRef, useSyncExternalStore } from "react";
import {
  DEFAULT_MASTER_CONTEXT_USAGE,
  DEFAULT_SETTINGS,
  MAX_TOASTS,
  createInitialAppState,
  type AppState,
  type AppStore,
  type AppStoreActions,
  type AppToast,
  type EqualityFn,
  type PreviewFileTarget,
  type PushToastInput,
  type StoreListener,
  type TaskArchivePreflightCacheMeta,
  type TaskArchivePreflightUpsertInput,
  type ToastType,
} from "./appStoreTypes";
import { createAppStore } from "./createAppStore";
import {
  BUILTIN_WORKSPACE_PROJECT_ID,
  createSelectorSnapshot,
  formatTaskProjectLabel,
  isBacklogItemOpen,
  isTeamRunning,
  isWorkspaceTask,
  resolveMessageEntities,
  selectActiveTeams,
  selectActiveWorkflowRuns,
  selectBacklogItems,
  selectContinuationsForTrigger,
  selectDisbandedTeams,
  selectFilteredTeams,
  selectLatestVerification,
  selectOpenBacklogItems,
  selectPrimaryActiveWorkflow,
  selectProjectActiveWorkMap,
  selectProjectActiveWorkflowMap,
  selectStandaloneTaskCounts,
  selectStandaloneTasks,
  selectTaskCiState,
  selectTaskVerifications,
  selectWorkflowRunById,
  selectWorkflowRuns,
  shallowEqual,
  summarizeWorkflowRunProgress,
  teamMatchesFilter,
  type ProjectActiveWorkSummary,
  type ProjectActiveWorkflowSummary,
  type WorkflowRunProgress,
} from "./appStoreSelectors";
import {
  AttentionApprovalKind,
  AttentionCategory,
  AttentionPrimaryAction,
  EMPTY_ATTENTION_COUNTS,
  EMPTY_ATTENTION_INBOX,
  computeAttentionCounts,
  isAttentionPendingApproval,
  isAttentionPermissionApproval,
  isAttentionQuestion,
  isAttentionReadyForDelivery,
  isAttentionVerificationExhausted,
  isAttentionWorkflowGate,
  selectAttentionBadgeCount,
  selectAttentionCounts,
  selectAttentionGroups,
  selectAttentionInbox,
  selectAttentionItems,
  selectAttentionItemsByCategory,
  selectHasUrgentAttention,
  type AttentionFilter,
  type GroupedAttentionItems,
} from "./attentionSelectors";

export {
  AttentionApprovalKind,
  AttentionCategory,
  AttentionPrimaryAction,
  BUILTIN_WORKSPACE_PROJECT_ID,
  DEFAULT_MASTER_CONTEXT_USAGE,
  DEFAULT_SETTINGS,
  EMPTY_ATTENTION_COUNTS,
  EMPTY_ATTENTION_INBOX,
  MAX_TOASTS,
  computeAttentionCounts,
  createAppStore,
  createInitialAppState,
  createSelectorSnapshot,
  formatTaskProjectLabel,
  isAttentionPendingApproval,
  isAttentionPermissionApproval,
  isAttentionQuestion,
  isAttentionReadyForDelivery,
  isAttentionVerificationExhausted,
  isAttentionWorkflowGate,
  isBacklogItemOpen,
  isTeamRunning,
  isWorkspaceTask,
  resolveMessageEntities,
  selectActiveTeams,
  selectActiveWorkflowRuns,
  selectAttentionBadgeCount,
  selectAttentionCounts,
  selectAttentionGroups,
  selectAttentionInbox,
  selectAttentionItems,
  selectAttentionItemsByCategory,
  selectBacklogItems,
  selectContinuationsForTrigger,
  selectDisbandedTeams,
  selectFilteredTeams,
  selectHasUrgentAttention,
  selectLatestVerification,
  selectOpenBacklogItems,
  selectPrimaryActiveWorkflow,
  selectProjectActiveWorkMap,
  selectProjectActiveWorkflowMap,
  selectStandaloneTaskCounts,
  selectStandaloneTasks,
  selectTaskCiState,
  selectTaskVerifications,
  selectWorkflowRunById,
  selectWorkflowRuns,
  shallowEqual,
  summarizeWorkflowRunProgress,
  teamMatchesFilter,
  type AppState,
  type AppStore,
  type AppStoreActions,
  type AppToast,
  type AttentionFilter,
  type EqualityFn,
  type GroupedAttentionItems,
  type PreviewFileTarget,
  type ProjectActiveWorkSummary,
  type ProjectActiveWorkflowSummary,
  type PushToastInput,
  type StoreListener,
  type TaskArchivePreflightCacheMeta,
  type TaskArchivePreflightUpsertInput,
  type ToastType,
  type WorkflowRunProgress,
};

export const appStore: AppStore = createAppStore();

export const appStoreActions: AppStoreActions = {
  setProjects: appStore.setProjects,
  setTasks: appStore.setTasks,
  upsertTask: appStore.upsertTask,
  patchTask: appStore.patchTask,
  removeTask: appStore.removeTask,
  setTeams: appStore.setTeams,
  setWorkflowRuns: appStore.setWorkflowRuns,
  upsertWorkflowRun: appStore.upsertWorkflowRun,
  removeWorkflowRun: appStore.removeWorkflowRun,
  setBacklogItems: appStore.setBacklogItems,
  upsertBacklogItem: appStore.upsertBacklogItem,
  removeBacklogItem: appStore.removeBacklogItem,
  setPendingContinuations: appStore.setPendingContinuations,
  setTaskVerifications: appStore.setTaskVerifications,
  upsertVerificationReceipt: appStore.upsertVerificationReceipt,
  setTaskCiStates: appStore.setTaskCiStates,
  upsertTaskCiState: appStore.upsertTaskCiState,
  removeTaskCiState: appStore.removeTaskCiState,
  upsertTaskArchivePreflights: appStore.upsertTaskArchivePreflights,
  removeTaskArchivePreflight: appStore.removeTaskArchivePreflight,
  setPendingApprovals: appStore.setPendingApprovals,
  upsertPendingApproval: appStore.upsertPendingApproval,
  removePendingApproval: appStore.removePendingApproval,
  setAttentionInbox: appStore.setAttentionInbox,
  removeAttentionItem: appStore.removeAttentionItem,
  setMasterMessages: appStore.setMasterMessages,
  appendMasterMessage: appStore.appendMasterMessage,
  setSettings: appStore.setSettings,
  patchSettings: appStore.patchSettings,
  setHealth: appStore.setHealth,
  setAvailableModels: appStore.setAvailableModels,
  setProviders: appStore.setProviders,
  setSkills: appStore.setSkills,
  setMasterBusy: appStore.setMasterBusy,
  setMasterStream: appStore.setMasterStream,
  setMasterTrace: appStore.setMasterTrace,
  setMasterContextUsage: appStore.setMasterContextUsage,
  setTaskStream: appStore.setTaskStream,
  setTaskQueuedFollowups: appStore.setTaskQueuedFollowups,
  pushToast: appStore.pushToast,
  dismissToast: appStore.dismissToast,
  clearToasts: appStore.clearToasts,
  setPreviewFile: appStore.setPreviewFile,
  resetStore: appStore.resetStore,
};

/**
 * Fine-grained React 19 store selector hook backed by native useSyncExternalStore.
 * Uses shallow equality caching by default to prevent redundant re-renders.
 */
export function useAppStore(): AppState;
export function useAppStore<T>(
  selector: (state: AppState) => T,
  isEqual?: EqualityFn<T>
): T;
export function useAppStore<T = AppState>(
  selector?: (state: AppState) => T,
  isEqual: EqualityFn<T> = shallowEqual
): T {
  const selectorRef = useRef(selector);
  selectorRef.current = selector;

  const isEqualRef = useRef(isEqual);
  isEqualRef.current = isEqual;

  const cacheRef = useRef<{
    hasValue: boolean;
    state?: AppState;
    selector?: (state: AppState) => T;
    value?: T;
  }>({ hasValue: false });

  const getSnapshot = useCallback((): T => {
    const currentState = appStore.getState();
    const sel = selectorRef.current;
    if (!sel) {
      return currentState as unknown as T;
    }

    const cache = cacheRef.current;
    if (
      cache.hasValue &&
      Object.is(cache.state, currentState) &&
      Object.is(cache.selector, sel)
    ) {
      return cache.value as T;
    }

    const nextValue = sel(currentState);
    cache.state = currentState;
    cache.selector = sel;
    if (cache.hasValue && isEqualRef.current(cache.value as T, nextValue)) {
      return cache.value as T;
    }

    cache.hasValue = true;
    cache.value = nextValue;
    return nextValue;
  }, []);

  return useSyncExternalStore(appStore.subscribe, getSnapshot, getSnapshot);
}
