import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import type { StartupRecoveryState } from "../types";
import { appStoreActions } from "../store/appStore";
import { useI18n } from "../i18n";

export function useStartupRecovery(
  showToast: (type: "info" | "success" | "error", text: string) => void
) {
  const { t } = useI18n();
  const tRef = useRef(t);
  tRef.current = t;

  const [startupRecovery, setStartupRecovery] =
    useState<StartupRecoveryState | null>(null);
  const [resumingInterrupted, setResumingInterrupted] = useState(false);

  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    api
      .getStartupRecovery()
      .then((state) => {
        if (active) setStartupRecovery(state);
      })
      .catch(() => {});

    api
      .onStartupRecoveryChanged((state) => {
        if (active) setStartupRecovery(state);
      })
      .then((un) => {
        if (active) unlisteners.push(un);
        else un();
      })
      .catch(() => {});

    api
      .onStartupRecoveryAutoResumed((res) => {
        if (!active) return;
        const count =
          res.resumedTasks + res.resumedTeams + (res.resumedWorkflows ?? 0);
        if (count > 0) {
          appStoreActions.pushToast({
            type: "success",
            text: tRef.current("common.recovery.autoResumedToast", { count }),
          });
        }
      })
      .then((un) => {
        if (active) unlisteners.push(un);
        else un();
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisteners.forEach((u) => u());
    };
  }, []);

  const handleResumeInterruptedWork = useCallback(async () => {
    if (resumingInterrupted) return;
    setResumingInterrupted(true);
    try {
      const res = await api.resumeInterruptedWork();
      setStartupRecovery(null);
      const count =
        res.resumedTasks + res.resumedTeams + (res.resumedWorkflows ?? 0);
      if (count > 0) {
        const [refreshedTeams, refreshedTasks, refreshedWorkflows] =
          await Promise.all([
            api.listTeams(),
            api.listTasks(true),
            api.listWorkflowRuns(null).catch(() => null),
          ]);
        appStoreActions.setTeams(refreshedTeams);
        appStoreActions.setTasks(refreshedTasks);
        if (refreshedWorkflows) {
          appStoreActions.setWorkflowRuns(refreshedWorkflows);
        }
        showToast(
          "success",
          tRef.current("common.recovery.resumedToast", { count })
        );
      }
    } catch (e) {
      showToast("error", String(e));
    } finally {
      setResumingInterrupted(false);
    }
  }, [resumingInterrupted, showToast]);

  const handleDismissStartupRecovery = useCallback(() => {
    setStartupRecovery(null);
    void api.dismissStartupRecovery().catch(() => {});
  }, []);

  return {
    startupRecovery,
    resumingInterrupted,
    handleResumeInterruptedWork,
    handleDismissStartupRecovery,
  };
}
