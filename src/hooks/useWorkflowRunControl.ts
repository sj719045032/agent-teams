import { useCallback, useRef, useState } from "react";
import type { WorkflowRun } from "../types";
import { api } from "../lib/api";
import { trackUiAction, type UiActionSurface } from "../lib/uiActionTracker";
import { appStoreActions } from "../store/appStore";
import { useI18n } from "../i18n";

export type WorkflowControlAction = "pause" | "resume" | "cancel";

/**
 * Shared pause/resume/cancel controller for `WorkflowRun` across
 * `TopBarWorkflowsPopover` and `WorkflowWidget` (`AGENTS.md` §1.9).
 *
 * Tracks in-flight requests per `run.id` (with a synchronous ref guard against
 * rapid double-clicks) so concurrent actions on different workflows never
 * silently block one another.
 */
export function useWorkflowRunControl(telemetrySurface: UiActionSurface) {
  const { t } = useI18n();
  const busyRunIdsRef = useRef<Set<string>>(new Set());
  const [busyRunIds, setBusyRunIds] = useState<ReadonlySet<string>>(
    () => new Set()
  );

  const isRunBusy = useCallback(
    (runId: string) => busyRunIds.has(runId),
    [busyRunIds]
  );

  const handleControl = useCallback(
    async (run: WorkflowRun, action: WorkflowControlAction) => {
      if (busyRunIdsRef.current.has(run.id)) return;
      trackUiAction(`workflow.${action}`, telemetrySurface);
      busyRunIdsRef.current.add(run.id);
      setBusyRunIds(new Set(busyRunIdsRef.current));
      try {
        const updated =
          action === "pause"
            ? await api.pauseWorkflowRun(run.id)
            : action === "resume"
            ? await api.resumeWorkflowRun(run.id)
            : await api.cancelWorkflowRun(run.id);
        appStoreActions.upsertWorkflowRun(updated);
        appStoreActions.pushToast({
          type: action === "cancel" ? "info" : "success",
          text:
            action === "pause"
              ? t("widgets.workflow.pausedToast")
              : action === "resume"
              ? t("widgets.workflow.resumedToast")
              : t("widgets.workflow.cancelledToast"),
        });
      } catch (err) {
        appStoreActions.pushToast({ type: "error", text: String(err) });
      } finally {
        busyRunIdsRef.current.delete(run.id);
        setBusyRunIds(new Set(busyRunIdsRef.current));
      }
    },
    [t, telemetrySurface]
  );

  return {
    busyRunIds,
    isRunBusy,
    handleControl,
  };
}
