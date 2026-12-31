import React, { useMemo } from "react";
import { Workflow } from "lucide-react";
import {
  createWorkflowProjectLookup,
  resolveWorkflowRunProjects,
  selectWorkflowRuns,
  useAppStore,
} from "../../store/appStore";
import { useI18n } from "../../i18n";
import { useWorkflowRunControl } from "../../hooks/useWorkflowRunControl";
import { WorkflowRunCard } from "../WorkflowRunCard";
import { CollapsibleWidgetShell } from "./CollapsibleWidgetShell";
import type { WidgetRenderer } from "./widgetTypes";

/**
 * Thin inline CI-pipeline-style workflow progress card (no drag-and-drop canvas).
 * Consumes `selectWorkflowRuns` from `appStore` and delegates rendering to the
 * shared `WorkflowRunCard` (`AGENTS.md` §1.9).
 */
export const WorkflowWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t } = useI18n();
  const allRuns = useAppStore((s) => s.workflowRuns);
  const projects = useAppStore((s) => s.projects);
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const { isRunBusy, handleControl } = useWorkflowRunControl("workflow_widget");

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

  const projectLookup = useMemo(
    () => createWorkflowProjectLookup(projects, tasks, teams),
    [projects, tasks, teams]
  );

  const generalWorkspaceLabel = t("common.generalWorkspace");

  const projectSummaryByRunId = useMemo(() => {
    const map = new Map<
      string,
      ReturnType<typeof resolveWorkflowRunProjects>
    >();
    for (const run of visibleRuns) {
      map.set(
        run.id,
        resolveWorkflowRunProjects(run, projectLookup, generalWorkspaceLabel)
      );
    }
    return map;
  }, [visibleRuns, projectLookup, generalWorkspaceLabel]);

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
          visibleRuns.map((run) => (
            <WorkflowRunCard
              key={run.id}
              run={run}
              projectSummary={
                projectSummaryByRunId.get(run.id) ??
                resolveWorkflowRunProjects(
                  run,
                  projectLookup,
                  generalWorkspaceLabel
                )
              }
              stepTargetLookup={projectLookup}
              density="inline"
              busy={isRunBusy(run.id)}
              onControl={handleControl}
              onInspectTask={ctx.onInspectTask}
              onOpenTeamBoard={ctx.onOpenTeamBoard}
            />
          ))
        )}
      </div>
    </CollapsibleWidgetShell>
  );
};
