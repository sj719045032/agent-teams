import React, { useMemo, useState } from "react";
import {
  ArrowRight,
  ArrowUpRight,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Circle,
  FolderGit2,
  GitBranch,
  Layers,
  Loader2,
  Pause,
  Play,
  ShieldAlert,
  Square,
  XCircle,
} from "lucide-react";
import type { WorkflowRun, WorkflowStep } from "../types";
import type { WorkflowRunProjectsSummary } from "../store/appStore";
import { summarizeWorkflowRunProgress } from "../store/appStore";
import {
  WorkflowRunStatus,
  WorkflowStepStatus,
  isWorkflowRunActive,
  isWorkflowRunAwaitingGate,
  isWorkflowRunPaused,
  isWorkflowRunTerminal,
} from "../utils/status";
import {
  dispatchWorkflowStepNavigation,
  getWorkflowRunStatusKey,
  getWorkflowStepKindKey,
  resolveWorkflowStepTarget,
  type WorkflowStepNavigationTarget,
  type WorkflowStepTargetLookup,
} from "../utils/workflowDisplay";
import { useI18n } from "../i18n";
import { getAutonomyLevelLabelKey } from "./settings/AutonomySettingsSection";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import type { WorkflowControlAction } from "../hooks/useWorkflowRunControl";

const POPOVER_COLLAPSE_STEPS_THRESHOLD = 6;

function getRunCardTone(run: WorkflowRun): string {
  if (isWorkflowRunAwaitingGate(run)) {
    return "bg-amber-500/[0.07] border-amber-400/35";
  }
  if (isWorkflowRunActive(run)) {
    return "bg-sky-500/[0.04] border-sky-400/25";
  }
  if (isWorkflowRunPaused(run)) {
    return "bg-amber-500/[0.04] border-amber-400/25";
  }
  return "bg-tint-subtle border-line-subtle";
}

function getRunStatusStyle(status: WorkflowRunStatus): string {
  switch (status) {
    case WorkflowRunStatus.Running:
    case WorkflowRunStatus.Verifying:
    case WorkflowRunStatus.Delivering:
      return "bg-sky-500/15 text-sky-200 border-sky-400/30";
    case WorkflowRunStatus.AwaitingGate:
      return "bg-amber-500/18 text-amber-200 border-amber-400/35";
    case WorkflowRunStatus.Paused:
      return "bg-amber-500/12 text-amber-300 border-amber-400/25";
    case WorkflowRunStatus.Completed:
      return "bg-emerald-500/15 text-emerald-300 border-emerald-400/30";
    case WorkflowRunStatus.Cancelled:
      return "bg-tint text-slate-400 border-line-subtle";
  }
}

function getSegmentBarStyle(status: WorkflowStepStatus): string {
  switch (status) {
    case WorkflowStepStatus.Passed:
      return "bg-emerald-400/80";
    case WorkflowStepStatus.Running:
      return "bg-sky-400 status-pulse";
    case WorkflowStepStatus.AwaitingGate:
      return "bg-amber-400";
    case WorkflowStepStatus.Failed:
      return "bg-rose-400";
    case WorkflowStepStatus.Skipped:
    case WorkflowStepStatus.Cancelled:
      return "bg-slate-600/50";
    default:
      return "bg-line-strong";
  }
}

function getStepChipStyle(step: WorkflowStep): string {
  switch (step.status) {
    case WorkflowStepStatus.Passed:
      return "bg-emerald-500/14 text-emerald-200 border-emerald-400/30";
    case WorkflowStepStatus.Running:
      return "bg-sky-500/16 text-sky-100 border-sky-400/40";
    case WorkflowStepStatus.AwaitingGate:
      return "bg-amber-500/18 text-amber-100 border-amber-400/40";
    case WorkflowStepStatus.Failed:
      return "bg-rose-500/15 text-rose-200 border-rose-400/35";
    case WorkflowStepStatus.Skipped:
    case WorkflowStepStatus.Cancelled:
      return "bg-tint-subtle text-slate-500 border-line-subtle line-through";
    default:
      return "bg-tint-subtle text-slate-400 border-line-subtle";
  }
}

const StepStatusIcon: React.FC<{ status: WorkflowStepStatus }> = ({
  status,
}) => {
  switch (status) {
    case WorkflowStepStatus.Passed:
      return <CheckCircle2 className="w-3 h-3 text-emerald-400 shrink-0" />;
    case WorkflowStepStatus.Running:
      return <Loader2 className="w-3 h-3 text-sky-400 animate-spin shrink-0" />;
    case WorkflowStepStatus.AwaitingGate:
      return <ShieldAlert className="w-3 h-3 text-amber-400 shrink-0" />;
    case WorkflowStepStatus.Failed:
      return <XCircle className="w-3 h-3 text-rose-400 shrink-0" />;
    default:
      return <Circle className="w-3 h-3 text-slate-500 shrink-0" />;
  }
};

export interface WorkflowRunCardProps {
  run: WorkflowRun;
  projectSummary: WorkflowRunProjectsSummary;
  stepTargetLookup?: WorkflowStepTargetLookup;
  density?: "popover" | "inline";
  defaultStepsExpanded?: boolean;
  busy?: boolean;
  onControl: (
    run: WorkflowRun,
    action: WorkflowControlAction
  ) => void | Promise<void>;
  onInspectTask?: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId: string) => void;
}

/**
 * Single source of truth for rendering a `WorkflowRun` across
 * `TopBarWorkflowsPopover` (`density="popover"`) and `WorkflowWidget` (`density="inline"`).
 * (`AGENTS.md` §1.9)
 */
export const WorkflowRunCard: React.FC<WorkflowRunCardProps> = React.memo(
  ({
    run,
    projectSummary,
    stepTargetLookup,
    density = "inline",
    defaultStepsExpanded = false,
    busy = false,
    onControl,
    onInspectTask,
    onOpenTeamBoard,
  }) => {
    const { t, formatRelativeTime } = useI18n();
    const [stepsExpanded, setStepsExpanded] = useState(defaultStepsExpanded);

    const sortedSteps = useMemo(
      () => [...run.steps].sort((a, b) => a.stepIndex - b.stepIndex),
      [run.steps]
    );
    const progress = useMemo(() => summarizeWorkflowRunProgress(run), [run]);

    const isTerminal = isWorkflowRunTerminal(run);
    const canPause = isWorkflowRunActive(run);
    const canResume = isWorkflowRunPaused(run);

    const shouldCollapsePopoverSteps =
      density === "popover" &&
      sortedSteps.length > POPOVER_COLLAPSE_STEPS_THRESHOLD;
    const showAllStepChips = !shouldCollapsePopoverSteps || stepsExpanded;

    const currentStepLabel = progress.currentStep
      ? progress.currentStep.name.trim() ||
        t(getWorkflowStepKindKey(progress.currentStep.kind))
      : null;

    const getStepTarget = (
      step: WorkflowStep
    ): WorkflowStepNavigationTarget | null =>
      resolveWorkflowStepTarget(step, {
        hasTeamHandler: Boolean(onOpenTeamBoard),
        hasTaskHandler: Boolean(onInspectTask),
        lookup: stepTargetLookup,
      });

    const getStepTooltip = (
      target: WorkflowStepNavigationTarget | null
    ): string | undefined => {
      if (!target) return undefined;
      const base =
        target.kind === "team"
          ? t("widgets.workflow.openLinkedTeam")
          : t("widgets.workflow.openLinkedTask");
      return target.title ? `${base} · ${target.title}` : base;
    };

    const handleStepClick = (target: WorkflowStepNavigationTarget | null) => {
      dispatchWorkflowStepNavigation(target, {
        onInspectTask,
        onOpenTeamBoard,
      });
    };

    const currentStepTarget = progress.currentStep
      ? getStepTarget(progress.currentStep)
      : null;
    const currentStepTooltip = getStepTooltip(currentStepTarget);

    return (
      <div
        data-testid={`workflow-run-${run.id}`}
        data-workflow-status={run.status}
        data-workflow-cross-project={projectSummary.isCrossProject ? "true" : "false"}
        className={`rounded-xl border px-3 py-2.5 space-y-2 transition-colors ${getRunCardTone(
          run
        )}`}
      >
        {/* Row 1: Status + Goal + Progress / Timestamp */}
        <div className="flex items-start justify-between gap-2">
          <div className="flex items-start gap-1.5 min-w-0 flex-1">
            <span
              className={`mt-0.5 inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] font-medium border shrink-0 ${getRunStatusStyle(
                run.status
              )}`}
            >
              {t(getWorkflowRunStatusKey(run.status))}
            </span>
            <span className="text-[12.5px] font-medium text-slate-100 leading-snug break-words">
              {run.goal}
            </span>
          </div>

          <div className="flex items-center gap-1.5 shrink-0 pt-0.5">
            {progress.totalSteps > 0 && (
              <span
                data-testid={`workflow-progress-${run.id}`}
                className="px-1.5 py-0.5 rounded bg-tint border border-line-subtle text-[10.5px] font-mono text-slate-300 tabular-nums"
              >
                {progress.currentStepNumber}/{progress.totalSteps}
              </span>
            )}
            {density === "popover" && (
              <span className="text-[10.5px] text-slate-500 tabular-nums">
                {formatRelativeTime(run.updatedAt)}
              </span>
            )}
          </div>
        </div>

        {/* Row 2: Project Scope (single / cross-repo / workspace) + Autonomy + Hops + Controls */}
        <div className="flex items-center justify-between gap-2 flex-wrap">
          <div className="flex items-center gap-1.5 min-w-0 flex-wrap text-[10.5px]">
            {projectSummary.isCrossProject && (
              <span
                data-testid={`workflow-cross-project-${run.id}`}
                className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-violet-500/15 text-violet-200 border border-violet-400/30 font-medium shrink-0"
              >
                <Layers className="w-2.5 h-2.5 shrink-0" />
                <span>{t("topBar.workflows.crossProjectBadge")}</span>
              </span>
            )}
            {projectSummary.labels.map((label) => (
              <span
                key={label}
                className={`inline-flex items-center gap-1 px-1.5 py-0.2 rounded border shrink-0 ${
                  projectSummary.isGeneralWorkspace
                    ? "bg-teal-500/12 text-teal-200 border-teal-400/25"
                    : "bg-indigo-500/12 text-indigo-200 border-indigo-400/25"
                }`}
              >
                <FolderGit2 className="w-2.5 h-2.5 opacity-80 shrink-0" />
                <span className="max-w-[140px] truncate">{label}</span>
              </span>
            ))}
            <span className="px-1.5 py-0.2 rounded bg-tint border border-line-subtle text-[10px] text-slate-400 shrink-0">
              {t(getAutonomyLevelLabelKey(run.autonomyLevel))}
            </span>
            <span className="text-[10.5px] font-mono text-slate-500 tabular-nums shrink-0">
              {t("widgets.workflow.hopsLabel", {
                used: run.hopsUsed,
                max: run.maxHops,
              })}
            </span>
          </div>

          {!isTerminal && (
            <div className="flex items-center gap-1 shrink-0">
              {canPause && (
                <button
                  type="button"
                  disabled={busy}
                  data-testid={`workflow-pause-${run.id}`}
                  onClick={() => void onControl(run, "pause")}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-amber-200 bg-amber-500/12 hover:bg-amber-500/22 border border-amber-400/25 disabled:opacity-45 cursor-pointer transition-colors"
                >
                  <Pause className="w-3 h-3" />
                  <span>{t("widgets.workflow.pauseBtn")}</span>
                </button>
              )}
              {canResume && (
                <button
                  type="button"
                  disabled={busy}
                  data-testid={`workflow-resume-${run.id}`}
                  onClick={() => void onControl(run, "resume")}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-emerald-200 bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/30 disabled:opacity-45 cursor-pointer transition-colors"
                >
                  <Play className="w-3 h-3 fill-current" />
                  <span>{t("widgets.workflow.resumeBtn")}</span>
                </button>
              )}
              <button
                type="button"
                disabled={busy}
                data-testid={`workflow-cancel-${run.id}`}
                onClick={() => void onControl(run, "cancel")}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-rose-200 bg-rose-500/12 hover:bg-rose-500/22 border border-rose-400/25 disabled:opacity-45 cursor-pointer transition-colors"
              >
                <Square className="w-2.5 h-2.5 fill-current" />
                <span>{t("widgets.workflow.cancelBtn")}</span>
              </button>
            </div>
          )}
        </div>

        {/* Row 3: Compact Segmented Progress Bar */}
        {sortedSteps.length > 0 && (
          <div
            data-testid={`workflow-segments-${run.id}`}
            className="flex items-center gap-1 h-1.5"
            aria-label={t("topBar.workflows.stepProgress", {
              current: progress.currentStepNumber,
              total: progress.totalSteps,
            })}
          >
            {sortedSteps.map((step) => (
              <span
                key={step.id}
                data-step-status={step.status}
                className={`h-full flex-1 rounded-full transition-colors ${getSegmentBarStyle(
                  step.status
                )}`}
              />
            ))}
          </div>
        )}

        {/* Row 4: Popover Current-Step Spotlight (for long >6-step workflows) */}
        {shouldCollapsePopoverSteps && progress.currentStep && currentStepLabel && (
          <div className="flex items-center justify-between gap-2 pt-0.5">
            <button
              type="button"
              data-testid={`workflow-current-step-${run.id}`}
              data-step-clickable={currentStepTarget ? "true" : "false"}
              data-step-link-kind={currentStepTarget?.kind ?? "none"}
              disabled={!currentStepTarget}
              title={currentStepTooltip}
              aria-label={
                currentStepTooltip
                  ? `${currentStepLabel} — ${currentStepTooltip}`
                  : undefined
              }
              onClick={() => handleStepClick(currentStepTarget)}
              className={`group inline-flex items-center gap-1.5 px-2 py-1 rounded-lg text-[11px] font-medium border min-w-0 max-w-full transition-all ${getStepChipStyle(
                progress.currentStep
              )} ${
                currentStepTarget
                  ? "cursor-pointer hover:brightness-115 hover:border-indigo-300/60 hover:ring-1 hover:ring-indigo-400/35 active:scale-[0.99] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-indigo-400/70"
                  : "cursor-default"
              }`}
            >
              <StepStatusIcon status={progress.currentStep.status} />
              <span className="font-mono text-[10.5px] opacity-80 shrink-0">
                {progress.currentStepNumber}/{progress.totalSteps}
              </span>
              <span className="truncate">{currentStepLabel}</span>
              {currentStepTarget?.kind === "team" && (
                <GitBranch className="w-2.5 h-2.5 opacity-75 group-hover:opacity-100 shrink-0 transition-opacity" />
              )}
              {currentStepTarget && (
                <ArrowUpRight className="w-3 h-3 opacity-65 group-hover:opacity-100 group-hover:translate-x-0.5 group-hover:-translate-y-0.5 shrink-0 transition-all" />
              )}
            </button>

            <button
              type="button"
              data-testid={`workflow-toggle-steps-${run.id}`}
              onClick={() => setStepsExpanded((cur) => !cur)}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] text-slate-400 hover:text-slate-200 hover:bg-tint transition-colors cursor-pointer shrink-0"
            >
              <span>
                {stepsExpanded
                  ? t("topBar.workflows.collapseSteps")
                  : t("topBar.workflows.expandSteps", {
                      count: sortedSteps.length,
                    })}
              </span>
              {stepsExpanded ? (
                <ChevronUp className="w-3 h-3" />
              ) : (
                <ChevronDown className="w-3 h-3" />
              )}
            </button>
          </div>
        )}

        {/* Row 5: Interactive Step Chips (CI-Pipeline style) */}
        {sortedSteps.length > 0 && showAllStepChips && (
          <div
            data-testid={`workflow-steps-list-${run.id}`}
            className="flex items-center gap-1.5 flex-wrap pt-0.5"
          >
            {sortedSteps.map((step, idx) => {
              const target = getStepTarget(step);
              const clickable = Boolean(target);
              const label =
                step.name.trim() || t(getWorkflowStepKindKey(step.kind));
              const chipTitle = getStepTooltip(target);

              return (
                <React.Fragment key={step.id}>
                  {density === "inline" && idx > 0 && (
                    <ArrowRight className="w-3 h-3 text-slate-600 shrink-0" />
                  )}
                  <button
                    type="button"
                    data-testid={`workflow-step-${step.id}`}
                    data-step-clickable={clickable ? "true" : "false"}
                    data-step-link-kind={target?.kind ?? "none"}
                    disabled={!clickable}
                    title={chipTitle}
                    aria-label={
                      chipTitle ? `${label} — ${chipTitle}` : undefined
                    }
                    onClick={() => handleStepClick(target)}
                    className={`group inline-flex items-center gap-1.5 px-2 py-0.5 rounded-lg text-[11px] font-medium border min-w-0 max-w-full transition-all ${getStepChipStyle(
                      step
                    )} ${
                      clickable
                        ? "cursor-pointer hover:brightness-115 hover:border-indigo-300/60 hover:ring-1 hover:ring-indigo-400/35 active:scale-[0.99] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-indigo-400/70"
                        : "cursor-default"
                    }`}
                  >
                    <StepStatusIcon status={step.status} />
                    <span className="truncate">{label}</span>
                    {target?.kind === "team" && (
                      <GitBranch className="w-2.5 h-2.5 opacity-75 group-hover:opacity-100 shrink-0 transition-opacity" />
                    )}
                    {clickable && (
                      <ArrowUpRight className="w-3 h-3 opacity-65 group-hover:opacity-100 group-hover:translate-x-0.5 group-hover:-translate-y-0.5 shrink-0 transition-all" />
                    )}
                  </button>
                </React.Fragment>
              );
            })}
          </div>
        )}
      </div>
    );
  }
);
