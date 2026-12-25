import { useCallback, useEffect } from "react";
import { api } from "../lib/api";
import { appStore, appStoreActions } from "../store/appStore";
import type { TaskEvent, UiActionEvent } from "../types";

export interface BackendBridgeOptions {
  onSyncBackendLocale: (lang: string) => void;
  onTaskEvent: (ev: TaskEvent) => void;
  onUiAction: (evt: UiActionEvent) => void;
  onInitError: (error: unknown) => void;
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
  const reloadAll = useCallback(async () => {
    try {
      const [p, tList, m, s] = await Promise.all([
        api.listProjects(),
        api.listTasks(true),
        api.listMasterMessages(),
        api.getSettings(),
      ]);
      appStoreActions.setProjects(p);
      appStoreActions.setTasks(tList);
      appStoreActions.setMasterMessages(m);
      appStoreActions.setSettings(s);
      if (s.language) {
        onSyncBackendLocale(s.language);
      }
      api
        .listAvailableModels(false)
        .then(appStoreActions.setAvailableModels)
        .catch(() => {});
      api
        .detectProviders()
        .then(appStoreActions.setProviders)
        .catch(() => {});
      api.checkHealth().then(appStoreActions.setHealth).catch(() => {});
      api
        .listPendingApprovals()
        .then(appStoreActions.setPendingApprovals)
        .catch(() => {});
      api.listTeams().then(appStoreActions.setTeams).catch(() => {});
    } catch (e) {
      onInitError(e);
    }
  }, [onSyncBackendLocale, onInitError]);

  useEffect(() => {
    void reloadAll();

    let cancelled = false;
    const unsubs: Array<() => void> = [];
    const register = (p: Promise<() => void>) => {
      p.then((u) => {
        if (cancelled) {
          u();
        } else {
          unsubs.push(u);
        }
      });
    };

    register(api.onTasksUpdated(appStoreActions.setTasks));
    register(api.onTaskUpdated(appStoreActions.upsertTask));
    register(api.onProjectsUpdated(appStoreActions.setProjects));
    register(
      api.onMasterMessagesUpdated((msgs) => {
        appStoreActions.setMasterMessages(msgs);
        const cur = appStore.getState();
        if (cur.masterStream.active) {
          appStoreActions.setMasterStream({
            active: false,
            role: "assistant",
            text: "",
          });
        }
        if (cur.masterTrace.active) {
          appStoreActions.setMasterTrace({ active: false, steps: [] });
        }
      })
    );
    register(api.onMasterBusy(appStoreActions.setMasterBusy));
    register(api.onMasterStream(appStoreActions.setMasterStream));
    register(api.onMasterTrace(appStoreActions.setMasterTrace));
    register(api.onHealthUpdated(appStoreActions.setHealth));
    register(
      api.onSettingsUpdated((s) => {
        appStoreActions.setSettings(s);
        if (s.language) {
          onSyncBackendLocale(s.language);
        }
      })
    );
    register(api.onTaskStream(appStoreActions.setTaskStream));
    register(api.onApprovalRequested(appStoreActions.upsertPendingApproval));
    register(
      api.onApprovalResolved((evt) => {
        appStoreActions.removePendingApproval(evt.approvalId);
      })
    );
    register(api.onTeamsUpdated(appStoreActions.setTeams));
    register(api.onTaskEvent(onTaskEvent));
    register(api.onUiAction(onUiAction));

    return () => {
      cancelled = true;
      unsubs.forEach((u) => u());
    };
  }, [reloadAll, onSyncBackendLocale, onTaskEvent, onUiAction]);

  return { reloadAll };
}
