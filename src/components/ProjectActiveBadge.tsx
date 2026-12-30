import React from "react";
import { useI18n } from "../i18n";
import type { ProjectActiveWorkSummary } from "../store/appStore";

interface ProjectActiveBadgeProps {
  summary?: ProjectActiveWorkSummary | null;
}

/**
 * Single source of truth for the project active-work badge across
 * `TopBarProjectsPopover` and `ProjectsWidget` (`AGENTS.md` §1.9).
 */
export const ProjectActiveBadge: React.FC<ProjectActiveBadgeProps> = ({
  summary,
}) => {
  const { t } = useI18n();
  if (!summary || summary.totalActiveCount <= 0) return null;

  const { activeTaskCount, activeTeamCount, totalActiveCount } = summary;
  const tooltip =
    activeTaskCount > 0 && activeTeamCount > 0
      ? t("topBar.projects.activeBreakdownBoth", {
          tasks: activeTaskCount,
          teams: activeTeamCount,
        })
      : activeTeamCount > 0
      ? t("topBar.projects.activeBreakdownTeams", { count: activeTeamCount })
      : t("topBar.projects.activeBreakdownTasks", { count: activeTaskCount });

  return (
    <span
      title={tooltip}
      data-active-tasks={activeTaskCount}
      data-active-teams={activeTeamCount}
      className="text-[10px] px-1.5 py-0.2 rounded bg-sky-500/18 text-sky-300 shrink-0"
    >
      {t("topBar.projects.activeCount", { count: totalActiveCount })}
    </span>
  );
};
