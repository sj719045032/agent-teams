import React from "react";
import { PauseCircle, ShieldAlert, Workflow } from "lucide-react";
import { useI18n } from "../i18n";
import type { ProjectActiveWorkflowSummary } from "../store/appStore";
import {
  isWorkflowRunAwaitingGate,
  isWorkflowRunPaused,
} from "../utils/status";
import {
  getWorkflowRunStatusKey,
  getWorkflowStepKindKey,
} from "../utils/workflowDisplay";

interface ProjectWorkflowBadgeProps {
  summary?: ProjectActiveWorkflowSummary | null;
}

/**
 * Single source of truth for per-project active workflow progress across
 * `TopBarProjectsPopover` and `ProjectsWidget` (`AGENTS.md` §1.9).
 */
export const ProjectWorkflowBadge: React.FC<ProjectWorkflowBadgeProps> = ({
  summary,
}) => {
  const { t } = useI18n();
  if (!summary) return null;

  const { run, currentStepNumber, totalSteps, currentStep, activeWorkflowCount } =
    summary;
  const progressText =
    totalSteps > 0 ? `${currentStepNumber}/${totalSteps}` : "";
  const stepLabel = currentStep
    ? currentStep.name.trim() || t(getWorkflowStepKindKey(currentStep.kind))
    : run.goal;
  const statusLabel = t(getWorkflowRunStatusKey(run.status));
  const extraCount = Math.max(0, activeWorkflowCount - 1);

  const tooltip =
    extraCount > 0
      ? t("topBar.projects.activeWorkflowTooltipMulti", {
          status: statusLabel,
          progress: progressText || "0/0",
          step: stepLabel,
          goal: run.goal,
          extra: extraCount,
        })
      : t("topBar.projects.activeWorkflowTooltip", {
          status: statusLabel,
          progress: progressText || "0/0",
          step: stepLabel,
          goal: run.goal,
        });

  const awaitingGate = isWorkflowRunAwaitingGate(run);
  const paused = isWorkflowRunPaused(run);

  const pillTone = awaitingGate
    ? "bg-amber-500/14 text-amber-200 border-amber-400/30"
    : paused
    ? "bg-amber-500/10 text-amber-300/90 border-amber-400/20"
    : "bg-indigo-500/12 text-indigo-200 border-indigo-400/25";

  return (
    <div
      data-testid={`project-workflow-badge-${run.projectId}`}
      data-workflow-run-id={run.id}
      data-workflow-status={run.status}
      data-workflow-progress={progressText}
      data-workflow-count={activeWorkflowCount}
      title={tooltip}
      className={`mt-1.5 inline-flex items-center gap-1.5 max-w-full px-2 py-0.5 rounded-md text-[11px] leading-tight border ${pillTone}`}
    >
      {awaitingGate ? (
        <ShieldAlert className="w-3 h-3 text-amber-300 shrink-0" />
      ) : paused ? (
        <PauseCircle className="w-3 h-3 text-amber-300/85 shrink-0" />
      ) : (
        <Workflow className="w-3 h-3 text-indigo-300 shrink-0" />
      )}
      {progressText && (
        <span className="font-mono font-medium tabular-nums shrink-0">
          {progressText}
        </span>
      )}
      {stepLabel && (
        <>
          {progressText && <span className="opacity-45 shrink-0">·</span>}
          <span className="truncate">{stepLabel}</span>
        </>
      )}
      {extraCount > 0 && (
        <span className="text-[10px] font-mono tabular-nums opacity-75 shrink-0">
          +{extraCount}
        </span>
      )}
    </div>
  );
};
