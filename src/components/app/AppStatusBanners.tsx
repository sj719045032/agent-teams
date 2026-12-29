import React from "react";
import { AlertTriangle, Play, RotateCw, X } from "lucide-react";
import type { HealthStatus, StartupRecoveryState } from "../../types";
import { useI18n } from "../../i18n";

interface AppStatusBannersProps {
  startupRecovery: StartupRecoveryState | null;
  resumingInterrupted: boolean;
  onResumeInterruptedWork: () => Promise<void>;
  onDismissStartupRecovery: () => void;
  health: HealthStatus | null;
  healthDismissed: boolean;
  onOpenSettings: () => void;
  onDismissHealth: () => void;
}

export const AppStatusBanners: React.FC<AppStatusBannersProps> = ({
  startupRecovery,
  resumingInterrupted,
  onResumeInterruptedWork,
  onDismissStartupRecovery,
  health,
  healthDismissed,
  onOpenSettings,
  onDismissHealth,
}) => {
  const { t } = useI18n();

  const hasRecovery =
    startupRecovery &&
    (startupRecovery.standaloneTaskIds.length > 0 ||
      startupRecovery.teamIds.length > 0 ||
      (startupRecovery.workflowRunIds?.length ?? 0) > 0);

  const recoverySummary = hasRecovery
    ? (() => {
        const taskCount = startupRecovery.standaloneTaskIds.length;
        const teamCount = startupRecovery.teamIds.length;
        const wfCount = startupRecovery.workflowRunIds?.length ?? 0;
        if (wfCount === 0) {
          if (taskCount > 0 && teamCount > 0) {
            return t("common.recovery.bannerTasksAndTeams", {
              tasks: taskCount,
              teams: teamCount,
            });
          }
          if (taskCount > 0) {
            return t("common.recovery.bannerTasksOnly", { tasks: taskCount });
          }
          return t("common.recovery.bannerTeamsOnly", { teams: teamCount });
        }
        if (taskCount === 0 && teamCount === 0) {
          return t("common.recovery.bannerWorkflowsOnly", {
            workflows: wfCount,
          });
        }
        const parts: string[] = [];
        if (taskCount > 0) {
          parts.push(t("common.recovery.summaryTasks", { count: taskCount }));
        }
        if (teamCount > 0) {
          parts.push(t("common.recovery.summaryTeams", { count: teamCount }));
        }
        parts.push(t("common.recovery.summaryWorkflows", { count: wfCount }));
        return t("common.recovery.bannerMixedSummary", {
          summary: parts.join(" · "),
        });
      })()
    : null;

  return (
    <>
      {hasRecovery && recoverySummary && (
        <div className="px-4 py-2 bg-emerald-500/10 border-b border-emerald-400/25 flex items-center justify-between gap-3 text-[12px] text-emerald-100 shrink-0">
          <div className="flex items-center gap-2 min-w-0">
            <RotateCw className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
            <span className="truncate">{recoverySummary}</span>
          </div>
          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              disabled={resumingInterrupted}
              onClick={() => void onResumeInterruptedWork()}
              className="inline-flex items-center gap-1 px-2.5 py-0.5 rounded-md bg-emerald-500/25 hover:bg-emerald-500/35 border border-emerald-400/35 text-[11.5px] font-medium text-emerald-100 disabled:opacity-50 cursor-pointer transition-colors"
            >
              <Play className="w-2.5 h-2.5 fill-current" />
              <span>
                {resumingInterrupted
                  ? t("common.recovery.resumingBtn")
                  : t("common.recovery.resumeAllBtn")}
              </span>
            </button>
            <button
              type="button"
              onClick={onDismissStartupRecovery}
              className="px-2 py-0.5 rounded hover:bg-tint-strong text-[11px] text-slate-300 cursor-pointer"
              title={t("common.recovery.dismissBtn")}
            >
              {t("common.recovery.dismissBtn")}
            </button>
          </div>
        </div>
      )}

      {health && health.warnings.length > 0 && !healthDismissed && (
        <div className="px-4 py-2 bg-amber-500/12 border-b border-amber-400/25 flex items-center justify-between gap-3 text-[12px] text-amber-200 shrink-0">
          <div className="flex items-center gap-2 min-w-0">
            <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0" />
            <span className="truncate">{health.warnings.join(" · ")}</span>
          </div>
          <div className="flex items-center gap-2 shrink-0">
            <button
              onClick={onOpenSettings}
              className="px-2 py-0.5 rounded bg-amber-500/20 hover:bg-amber-500/30 text-[11px] font-medium cursor-pointer"
            >
              {t("common.health.goToSettings")}
            </button>
            <button
              onClick={onDismissHealth}
              className="p-0.5 rounded hover:bg-tint-strong cursor-pointer"
              title={t("common.health.dismiss")}
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      )}
    </>
  );
};
