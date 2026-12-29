import React, { useMemo, useState } from "react";
import {
  ArrowRight,
  CheckCircle2,
  Circle,
  GitBranch,
  Loader2,
  Pause,
  Play,
  ShieldAlert,
  Square,
  Workflow,
  XCircle,
} from "lucide-react";
import type {
  WorkflowRun,
  WorkflowStep,
  WorkflowStepKind,
} from "../../types";
import { api } from "../../lib/api";
import {
  appStoreActions,
  selectWorkflowRuns,
  useAppStore,
} from "../../store/appStore";
import {
  WorkflowRunStatus,
  WorkflowStepStatus,
  isWorkflowRunActive,
  isWorkflowRunPaused,
  isWorkflowRunTerminal,
} from "../../utils/status";
import { useI18n } from "../../i18n";
import { getAutonomyLevelLabelKey } from "../settings/AutonomySettingsSection";
import { CollapsibleWidgetShell } from "./CollapsibleWidgetShell";
import type { WidgetRenderer } from "./widgetTypes";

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

function getRunStatusKey(status: WorkflowRunStatus) {
  switch (status) {
    case WorkflowRunStatus.Running:
      return "widgets.workflow.statusRunning" as const;
    case WorkflowRunStatus.Verifying:
      return "widgets.workflow.statusVerifying" as const;
    case WorkflowRunStatus.AwaitingGate:
      return "widgets.workflow.statusAwaitingGate" as const;
    case WorkflowRunStatus.Delivering:
      return "widgets.workflow.statusDelivering" as const;
    case WorkflowRunStatus.Paused:
      return "widgets.workflow.statusPaused" as const;
    case WorkflowRunStatus.Completed:
      return "widgets.workflow.statusCompleted" as const;
    case WorkflowRunStatus.Cancelled:
      return "widgets.workflow.statusCancelled" as const;
  }
}

function getStepKindKey(kind: WorkflowStepKind) {
  switch (kind) {
    case "research":
      return "widgets.workflow.stepKindResearch" as const;
    case "implement":
      return "widgets.workflow.stepKindImplement" as const;
    case "team_review":
      return "widgets.workflow.stepKindTeamReview" as const;
    case "verify_gate":
      return "widgets.workflow.stepKindVerifyGate" as const;
    case "deliver":
      return "widgets.workflow.stepKindDeliver" as const;
    case "release_checkpoint":
      return "widgets.workflow.stepKindReleaseCheckpoint" as const;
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

/**
 * Thin inline CI-pipeline-style workflow progress card (no drag-and-drop canvas).
 * Consumes `selectWorkflowRuns` from `appStore` and links step chips directly
 * to `TaskArtifactDrawer` or `TeamBoardDrawer`.
 */
export const WorkflowWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t } = useI18n();
  const allRuns = useAppStore((s) => s.workflowRuns);
  const [busyRunId, setBusyRunId] = useState<string | null>(null);

  const projectIdFilter =
    typeof card.projectId === "string" && card.projectId.trim()
      ? card.projectId.trim()
      : null;
  const workflowRunIdFilter =
    typeof card.workflowRunId === "string" && card.workflowRunId.trim()
      ? card.workflowRunId.trim()
      : null;

  const visibleRuns = useMemo(() => {
    const base = selectWorkflowRuns(allRuns, projectIdFilter);
    if (workflowRunIdFilter) {
      return base.filter((r) => r.id === workflowRunIdFilter);
    }
    return base;
  }, [allRuns, projectIdFilter, workflowRunIdFilter]);

  const handleControl = async (
    run: WorkflowRun,
    action: "pause" | "resume" | "cancel"
  ) => {
    if (busyRunId) return;
    setBusyRunId(run.id);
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
      setBusyRunId(null);
    }
  };

  return (
    <CollapsibleWidgetShell
      icon={<Workflow className="w-3.5 h-3.5 text-indigo-400" />}
      title={t("widgets.workflow.title")}
      badge={visibleRuns.length}
    >
      <div className="p-2.5 space-y-2" data-testid="workflow-widget">
        {visibleRuns.length === 0 ? (
          <div className="py-4 text-center text-[12px] text-slate-500">
            {t("widgets.workflow.empty")}
          </div>
        ) : (
          visibleRuns.map((run) => {
            const busy = busyRunId === run.id;
            const isTerminal = isWorkflowRunTerminal(run);
            const canPause = isWorkflowRunActive(run);
            const canResume = isWorkflowRunPaused(run);
            const sortedSteps = [...run.steps].sort(
              (a, b) => a.stepIndex - b.stepIndex
            );

            return (
              <div
                key={run.id}
                data-testid={`workflow-run-${run.id}`}
                className="rounded-xl bg-tint-subtle border border-line-subtle px-3 py-2.5 space-y-2"
              >
                {/* Run Header & Controls */}
                <div className="flex items-center justify-between gap-2 flex-wrap">
                  <div className="flex items-center gap-2 min-w-0 flex-1 flex-wrap">
                    <span
                      className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] font-medium border shrink-0 ${getRunStatusStyle(
                        run.status
                      )}`}
                    >
                      {t(getRunStatusKey(run.status))}
                    </span>
                    <span className="text-[12.5px] font-medium text-slate-100 truncate">
                      {run.goal}
                    </span>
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
                          onClick={() => void handleControl(run, "pause")}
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
                          onClick={() => void handleControl(run, "resume")}
                          className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-emerald-200 bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/30 disabled:opacity-45 cursor-pointer transition-colors"
                        >
                          <Play className="w-3 h-3 fill-current" />
                          <span>{t("widgets.workflow.resumeBtn")}</span>
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void handleControl(run, "cancel")}
                        className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-rose-200 bg-rose-500/12 hover:bg-rose-500/22 border border-rose-400/25 disabled:opacity-45 cursor-pointer transition-colors"
                      >
                        <Square className="w-2.5 h-2.5 fill-current" />
                        <span>{t("widgets.workflow.cancelBtn")}</span>
                      </button>
                    </div>
                  )}
                </div>

                {/* CI-Pipeline Step Chips */}
                {sortedSteps.length > 0 && (
                  <div className="flex items-center gap-1.5 flex-wrap">
                    {sortedSteps.map((step, idx) => {
                      const clickable = Boolean(
                        step.linkedTeamId || step.linkedTaskId
                      );
                      const label =
                        step.name.trim() || t(getStepKindKey(step.kind));
                      const chipTitle = step.linkedTeamId
                        ? `${label} · ${t("widgets.workflow.openLinkedTeam")}`
                        : step.linkedTaskId
                        ? `${label} · ${t("widgets.workflow.openLinkedTask")}`
                        : step.summary || label;

                      return (
                        <React.Fragment key={step.id}>
                          {idx > 0 && (
                            <ArrowRight className="w-3 h-3 text-slate-600 shrink-0" />
                          )}
                          <button
                            type="button"
                            disabled={!clickable}
                            title={chipTitle}
                            onClick={() => {
                              if (step.linkedTeamId) {
                                ctx.onOpenTeamBoard(step.linkedTeamId);
                              } else if (step.linkedTaskId) {
                                ctx.onInspectTask(step.linkedTaskId);
                              }
                            }}
                            className={`inline-flex items-center gap-1.5 px-2 py-1 rounded-lg text-[11.5px] font-medium border transition-colors ${getStepChipStyle(
                              step
                            )} ${
                              clickable
                                ? "cursor-pointer hover:brightness-115"
                                : "cursor-default"
                            }`}
                          >
                            <StepStatusIcon status={step.status} />
                            <span>{label}</span>
                            {step.linkedTeamId && (
                              <GitBranch className="w-2.5 h-2.5 opacity-70 shrink-0" />
                            )}
                          </button>
                        </React.Fragment>
                      );
                    })}
                  </div>
                )}
              </div>
            );
          })
        )}
      </div>
    </CollapsibleWidgetShell>
  );
};
