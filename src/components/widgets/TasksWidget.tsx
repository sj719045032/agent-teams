import React, { useMemo, useState } from "react";
import { Archive, ListChecks, ShieldAlert } from "lucide-react";
import { useI18n } from "../../i18n";
import {
  selectFilteredTeams,
  selectStandaloneTasks,
  useAppStore,
} from "../../store/appStore";
import {
  TaskStatus,
  getTaskSortRank,
  isTaskDone,
  isTaskRunning,
  isTaskUnarchived,
} from "../../utils/status";
import { partitionBatchArchiveCandidates } from "../../utils/closureSafety";
import { useTaskArchivePreflights } from "../../hooks/useTaskArchivePreflights";
import { InlineTaskCard } from "../InlineTaskCard";
import { TeamSummaryRow } from "../TeamSummaryRow";
import { CollapsibleWidgetShell } from "./CollapsibleWidgetShell";
import { getScopedTasksCardIds } from "./widgetDirectives";
import type { WidgetRenderer } from "./widgetTypes";

export const TasksWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t, locale } = useI18n();
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const pendingContinuations = useAppStore((s) => s.pendingContinuations);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);
  const livePreflights = useAppStore((s) => s.taskArchivePreflights);

  const taskIds = useMemo(() => {
    const ids = getScopedTasksCardIds(card);
    return ids.length > 0 ? ids : null;
  }, [card]);
  const initialFilter =
    typeof card.filter === "string" && card.filter.trim()
      ? card.filter.trim().toLowerCase()
      : taskIds
      ? "all"
      : "active";
  const [filter, setFilter] = useState<string>(initialFilter);

  const rawProject =
    typeof card.project === "string" && card.project.trim()
      ? card.project.trim()
      : typeof card.projectId === "string" && card.projectId.trim()
      ? card.projectId.trim()
      : null;
  const projectFilter = rawProject ? rawProject.toLowerCase() : null;

  const filteredTasks = useMemo(() => {
    const baseTasks =
      taskIds && taskIds.length > 0
        ? tasks
        : selectStandaloneTasks(tasks);

    return baseTasks
      .filter((t) => {
        if (taskIds && taskIds.length > 0 && !taskIds.includes(t.id)) {
          return false;
        }
        if (
          projectFilter &&
          t.projectId.toLowerCase() !== projectFilter &&
          t.projectName.toLowerCase() !== projectFilter
        ) {
          return false;
        }
        if (filter === "all") return true;
        if (filter === "active") return isTaskUnarchived(t);
        if (filter === TaskStatus.Running) {
          return isTaskRunning(t);
        }
        return t.status === filter;
      })
      .sort((a, b) => {
        const d = getTaskSortRank(a) - getTaskSortRank(b);
        return d !== 0 ? d : b.lastActivityAt - a.lastActivityAt;
      });
  }, [tasks, filter, projectFilter, taskIds]);

  const filteredTeams = useMemo(() => {
    if (taskIds && taskIds.length > 0) {
      return teams.filter(
        (d) => taskIds.includes(d.team.id) || taskIds.includes(`team:${d.team.id}`)
      );
    }
    return selectFilteredTeams(teams, filter, projectFilter);
  }, [teams, filter, projectFilter, taskIds]);

  const doneInView = useMemo(
    () => filteredTasks.filter(isTaskDone),
    [filteredTasks]
  );
  useTaskArchivePreflights(filteredTasks, filteredTasks.length > 0);
  const doneBatchPartition = useMemo(
    () =>
      partitionBatchArchiveCandidates(doneInView, {
        workflowRuns,
        pendingContinuations,
        pendingApprovals,
        livePreflights,
      }),
    [doneInView, workflowRuns, pendingContinuations, pendingApprovals, livePreflights]
  );
  const skippedDoneCount =
    doneBatchPartition.protectedSkipped.length +
    doneBatchPartition.unmergedSkipped.length;

  const filterPills = [
    { key: "active", label: t("common.status.active") },
    { key: "running", label: t("common.status.running") },
    { key: "done", label: t("common.status.done") },
    { key: "all", label: locale === "en-US" ? "All" : "全部" },
  ];

  const countLabel =
    filteredTeams.length > 0 && filteredTasks.length > 0
      ? t("widgets.tasks.countWithTeams", {
          tasks: filteredTasks.length,
          teams: filteredTeams.length,
        })
      : filteredTeams.length > 0
      ? t("widgets.tasks.countTeamsOnly", { teams: filteredTeams.length })
      : String(filteredTasks.length);

  const showSectionLabels =
    filteredTeams.length > 0 && filteredTasks.length > 0;

  return (
    <CollapsibleWidgetShell
      icon={<ListChecks className="w-3.5 h-3.5 text-indigo-400" />}
      title={`${t("widgets.tasks.title")}${rawProject ? ` · ${rawProject}` : ""}`}
      badge={countLabel}
      actions={
        <>
          {!taskIds?.length && (
            <div className="inline-flex items-center p-0.5 rounded-lg bg-tint-subtle border border-line-subtle">
              {filterPills.map((p) => (
                <button
                  key={p.key}
                  type="button"
                  onClick={() => setFilter(p.key)}
                  className={`px-2 py-0.5 rounded-md text-[10.5px] transition-colors cursor-pointer ${
                    filter === p.key
                      ? "bg-indigo-500/25 text-indigo-200 font-medium"
                      : "text-slate-400 hover:text-slate-200"
                  }`}
                >
                  {p.label}
                </button>
              ))}
            </div>
          )}

          {doneInView.length > 0 && (
            <button
              type="button"
              data-testid="tasks-widget-archive-all-done-btn"
              onClick={() => ctx.onArchiveAllDone(doneInView)}
              title={
                doneBatchPartition.safeToArchive.length === 0
                  ? t("archiveSafety.batchTaskProtectedHint")
                  : undefined
              }
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] border cursor-pointer transition-colors ${
                doneBatchPartition.safeToArchive.length === 0
                  ? "text-amber-200 bg-amber-500/12 hover:bg-amber-500/20 border-amber-400/30"
                  : "text-slate-300 hover:text-slate-100 bg-tint hover:bg-tint-strong border-line"
              }`}
            >
              {doneBatchPartition.safeToArchive.length === 0 ? (
                <ShieldAlert className="w-3 h-3 shrink-0" />
              ) : (
                <Archive className="w-3 h-3 shrink-0" />
              )}
              <span>
                {skippedDoneCount > 0
                  ? t("archiveSafety.batchTaskBtnWithSkipped", {
                      safe: doneBatchPartition.safeToArchive.length,
                      skipped: skippedDoneCount,
                    })
                  : `${t("widgets.tasks.archiveAllDone")} (${doneInView.length})`}
              </span>
            </button>
          )}
        </>
      }
    >

      <div className="p-2 space-y-2">
        {filteredTeams.length === 0 && filteredTasks.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("widgets.tasks.empty")}
          </div>
        ) : (
          <>
            {filteredTeams.length > 0 && (
              <div className="space-y-1.5">
                {showSectionLabels && (
                  <div className="px-1 text-[10.5px] font-medium text-violet-300/80 tracking-wide">
                    {t("widgets.tasks.sectionTeams")} ({filteredTeams.length})
                  </div>
                )}
                {filteredTeams.map((detail) => (
                  <TeamSummaryRow
                    key={detail.team.id}
                    detail={detail}
                    density="inline"
                    onOpenTeamBoard={ctx.onOpenTeamBoard}
                    onInspectTask={ctx.onInspectTask}
                    onQuoteTeamToMaster={ctx.onQuoteTeamToMaster}
                    onResumeTeam={ctx.onResumeTeam}
                    onRestoreTeam={ctx.onRestoreTeam}
                    onDisbandTeam={ctx.onDisbandTeam}
                  />
                ))}
              </div>
            )}

            {filteredTasks.length > 0 && (
              <div className="space-y-1.5">
                {showSectionLabels && (
                  <div className="px-1 pt-0.5 text-[10.5px] font-medium text-slate-400 tracking-wide">
                    {t("widgets.tasks.sectionStandalone")} ({filteredTasks.length})
                  </div>
                )}
                {filteredTasks.map((task) => (
                  <InlineTaskCard
                    key={task.id}
                    task={task}
                    onInspectTask={ctx.onInspectTask}
                    onOpenTeamBoard={ctx.onOpenTeamBoard}
                    onStopTask={ctx.onStopTask}
                    onResumeTask={ctx.onResumeTask}
                    onQuickApprove={ctx.onQuickApprove}
                    onQuickMerge={ctx.onQuickMerge}
                    onRunTaskVerification={ctx.onRunTaskVerification}
                    onArchiveTask={ctx.onArchiveTask}
                    onUnarchiveTask={ctx.onUnarchiveTask}
                    onQuoteTaskToMaster={ctx.onQuoteTaskToMaster}
                  />
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </CollapsibleWidgetShell>
  );
};

