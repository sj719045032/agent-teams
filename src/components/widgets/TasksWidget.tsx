import React, { useMemo, useState } from "react";
import { Archive, ListChecks } from "lucide-react";
import { useI18n } from "../../i18n";
import {
  selectFilteredTeams,
  selectStandaloneTasks,
  useAppStore,
} from "../../store/appStore";
import { InlineTaskCard } from "../InlineTaskCard";
import { TeamSummaryRow } from "../TeamSummaryRow";
import type { WidgetRenderer } from "./widgetTypes";

export const TasksWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t, locale } = useI18n();
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const initialFilter =
    typeof card.filter === "string" && card.filter.trim()
      ? card.filter.trim().toLowerCase()
      : "active";
  const [filter, setFilter] = useState<string>(initialFilter);

  const projectFilter =
    typeof card.project === "string" && card.project.trim()
      ? card.project.trim().toLowerCase()
      : null;

  const taskIds = Array.isArray(card.taskIds)
    ? card.taskIds.filter((x): x is string => typeof x === "string")
    : null;

  const filteredTasks = useMemo(() => {
    const rank = (s: string) =>
      s === "waiting_input"
        ? 0
        : s === "error"
        ? 1
        : s === "running" || s === "queued"
        ? 2
        : s === "stopped"
        ? 3
        : s === "done"
        ? 4
        : 5;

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
        if (filter === "active") return t.status !== "archived";
        if (filter === "running") {
          return t.status === "running" || t.status === "queued";
        }
        return t.status === filter;
      })
      .sort((a, b) => {
        const d = rank(a.status) - rank(b.status);
        return d !== 0 ? d : b.lastActivityAt - a.lastActivityAt;
      });
  }, [tasks, filter, projectFilter, taskIds]);

  const filteredTeams = useMemo(() => {
    if (taskIds && taskIds.length > 0) return [];
    return selectFilteredTeams(teams, filter, projectFilter);
  }, [teams, filter, projectFilter, taskIds]);

  const doneInView = useMemo(
    () => filteredTasks.filter((t) => t.status === "done"),
    [filteredTasks]
  );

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
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 min-w-0">
          <ListChecks className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
          <span className="text-[12px] font-medium text-slate-200">
            {t("widgets.tasks.title")}
            {projectFilter ? ` · ${String(card.project)}` : ""}
          </span>
          <span className="text-[10.5px] font-mono px-1.5 py-0.2 rounded bg-white/[0.06] text-slate-400">
            {countLabel}
          </span>
        </div>

        <div className="flex items-center gap-1.5">
          {!taskIds?.length && (
            <div className="inline-flex items-center p-0.5 rounded-lg bg-white/[0.03] border border-white/[0.06]">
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
              onClick={() => ctx.onArchiveAllDone(doneInView)}
              className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-slate-300 hover:text-white bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.08] cursor-pointer"
            >
              <Archive className="w-3 h-3" />
              {t("widgets.tasks.archiveAllDone")} ({doneInView.length})
            </button>
          )}
        </div>
      </div>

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
                    onResumeTeam={ctx.onResumeTeam}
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
                    onArchiveTask={ctx.onArchiveTask}
                    onQuoteTaskToMaster={ctx.onQuoteTaskToMaster}
                  />
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
};

