import React from "react";
import {
  ExternalLink,
  GitPullRequest,
  ShieldCheck,
  Users,
} from "lucide-react";
import type { Task, TeamDetail } from "../../types";
import { api } from "../../lib/api";
import { useI18n } from "../../i18n";
import { formatTaskProjectLabel, isTeamRunning } from "../../store/appStore";
import {
  isTaskError,
  isTaskRunning,
  isTaskWaitingInput,
  isTeamCompleted,
  isTeamDisbanded,
  isTeamPaused,
} from "../../utils/status";
import { InlineTaskCard } from "../InlineTaskCard";
import { TeamSummaryRow } from "../TeamSummaryRow";
import { useTaskArchivePreflights } from "../../hooks/useTaskArchivePreflights";
import { RunLocationBadge, TeamRunLocationBadges } from "../RunLocationBadge";
import type { ArtifactTab } from "../TaskArtifactDrawer";

interface MasterRelatedEntitiesProps {
  isSystem: boolean;
  relatedTeams: TeamDetail[];
  relatedTasks: Task[];
  liveTeams: TeamDetail[];
  supersededTeams: TeamDetail[];
  liveTasks: Task[];
  supersededTasks: Task[];
  onOpenTeam: (teamId: string) => void;
  onResumeTeam?: (teamId: string) => void;
  onRestoreTeam?: (teamId: string) => void;
  onDisbandTeam?: (teamId: string, force?: boolean) => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge?: (taskId: string) => Promise<void> | void;
  onRunTaskVerification?: (taskId: string) => Promise<void> | void;
  onArchiveTask: (taskId: string, force?: boolean) => void;
  onUnarchiveTask?: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onQuoteTeamToMaster?: (detail: TeamDetail) => void;
}

export const MasterRelatedEntities: React.FC<MasterRelatedEntitiesProps> = ({
  isSystem,
  relatedTeams,
  relatedTasks,
  liveTeams,
  supersededTeams,
  liveTasks,
  supersededTasks,
  onOpenTeam,
  onResumeTeam,
  onRestoreTeam,
  onDisbandTeam,
  onInspectTask,
  onStopTask,
  onResumeTask,
  onQuickApprove,
  onQuickMerge,
  onRunTaskVerification,
  onArchiveTask,
  onUnarchiveTask,
  onQuoteTaskToMaster,
  onQuoteTeamToMaster,
}) => {
  const { t } = useI18n();
  useTaskArchivePreflights(liveTasks, !isSystem && liveTasks.length > 0);

  if (isSystem) {
    return (
      <div className="mt-2.5 pt-2 border-t border-line-subtle flex flex-wrap items-center gap-1.5">
        {relatedTeams.map((detail) => {
          const running = isTeamRunning(detail);
          const totalAdd = detail.members.reduce(
            (sum, m) => sum + (m.diffAdditions || 0),
            0
          );
          const totalDel = detail.members.reduce(
            (sum, m) => sum + (m.diffDeletions || 0),
            0
          );
          const hasTeamDiff = totalAdd > 0 || totalDel > 0;
          const dotColor = isTeamPaused(detail)
            ? "bg-amber-400"
            : isTeamDisbanded(detail)
            ? "bg-slate-500"
            : running
            ? "bg-violet-400 status-pulse"
            : isTeamCompleted(detail)
            ? "bg-sky-400"
            : "bg-emerald-400";
          return (
            <div
              key={detail.team.id}
              className="inline-flex items-center gap-1.5 pl-2 pr-1 py-0.5 rounded-lg bg-violet-500/[0.08] border border-violet-400/25 text-[11.5px] max-w-full"
            >
              <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${dotColor}`} />
              <Users className="w-3 h-3 text-violet-300 shrink-0" />
              <button
                type="button"
                onClick={() => onOpenTeam(detail.team.id)}
                className="text-slate-100 hover:text-violet-200 truncate max-w-[240px] cursor-pointer"
                title={detail.team.title}
              >
                {detail.team.title}
              </button>
              <TeamRunLocationBadges
                members={detail.members}
                compact
                maxVisible={1}
                branchMaxWidthClass="max-w-[96px]"
              />
              {hasTeamDiff && (
                <button
                  type="button"
                  onClick={() => onOpenTeam(detail.team.id)}
                  className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-tint hover:bg-tint-strong border border-line-subtle text-[10.5px] font-mono tabular-nums cursor-pointer shrink-0"
                >
                  <span className="text-emerald-400">+{totalAdd}</span>
                  <span className="text-rose-400">-{totalDel}</span>
                </button>
              )}
              {isTeamPaused(detail) && onResumeTeam && (
                <button
                  type="button"
                  onClick={() => onResumeTeam(detail.team.id)}
                  className="px-1.5 py-0.2 rounded bg-emerald-500/20 hover:bg-emerald-500/32 border border-emerald-400/30 text-[10.5px] font-medium text-emerald-100 cursor-pointer shrink-0"
                >
                  {t("team.resume")}
                </button>
              )}
              {isTeamDisbanded(detail) && onRestoreTeam && (
                <button
                  type="button"
                  onClick={() => onRestoreTeam(detail.team.id)}
                  title={t("team.restoreTitle")}
                  className="px-1.5 py-0.2 rounded bg-sky-500/20 hover:bg-sky-500/32 border border-sky-400/30 text-[10.5px] font-medium text-sky-100 cursor-pointer shrink-0"
                >
                  {t("team.restore")}
                </button>
              )}
              <button
                type="button"
                onClick={() => onOpenTeam(detail.team.id)}
                className="px-1.5 py-0.2 rounded bg-violet-500/22 hover:bg-violet-500/35 border border-violet-400/30 text-[10.5px] font-medium text-violet-100 cursor-pointer shrink-0"
              >
                {t("team.openBoard")}
              </button>
            </div>
          );
        })}

        {relatedTasks.map((task) => {
          const hasDiff =
            task.diffFilesCount > 0 ||
            task.diffAdditions > 0 ||
            task.diffDeletions > 0;
          const dotColor = isTaskError(task)
            ? "bg-rose-400"
            : isTaskWaitingInput(task)
            ? "bg-amber-400"
            : isTaskRunning(task)
            ? "bg-sky-400"
            : "bg-emerald-400";
          return (
            <div
              key={task.id}
              className="inline-flex items-center gap-1.5 pl-2 pr-1 py-0.5 rounded-lg bg-tint-subtle border border-line-subtle text-[11.5px] max-w-full"
            >
              <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${dotColor}`} />
              <button
                type="button"
                onClick={() => onInspectTask(task.id, "timeline")}
                className="text-slate-200 hover:text-indigo-200 truncate max-w-[220px] cursor-pointer"
                title={`${formatTaskProjectLabel(task, t("common.generalWorkspace"))} · ${task.title}`}
              >
                {task.title}
              </button>
              <RunLocationBadge
                task={task}
                compact
                branchMaxWidthClass="max-w-[96px]"
              />
              {hasDiff && (
                <button
                  type="button"
                  onClick={() => onInspectTask(task.id, "diff")}
                  className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-tint hover:bg-tint-strong border border-line-subtle text-[10.5px] font-mono tabular-nums cursor-pointer shrink-0"
                >
                  <span className="text-emerald-400">+{task.diffAdditions}</span>
                  <span className="text-rose-400">-{task.diffDeletions}</span>
                </button>
              )}
              {task.prUrl && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    void api.openExternalUrl(task.prUrl!);
                  }}
                  title={t("artifactDrawer.pr.openInBrowser")}
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded bg-indigo-500/20 hover:bg-indigo-500/32 border border-indigo-400/35 text-[10.5px] font-medium text-indigo-200 cursor-pointer shrink-0"
                >
                  <GitPullRequest className="w-2.5 h-2.5" />
                  <span>PR</span>
                  <ExternalLink className="w-2.5 h-2.5 opacity-80" />
                </button>
              )}
              {isTaskWaitingInput(task) && (
                <button
                  type="button"
                  onClick={() => onQuickApprove(task.id)}
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded bg-amber-500/22 hover:bg-amber-500/32 border border-amber-400/30 text-[10.5px] font-medium text-amber-100 cursor-pointer shrink-0"
                >
                  <ShieldCheck className="w-2.5 h-2.5" />
                  <span>{t("common.actions.quickApprove")}</span>
                </button>
              )}
              {isTaskError(task) && (
                <button
                  type="button"
                  onClick={() => onResumeTask(task)}
                  className="px-1.5 py-0.2 rounded bg-sky-500/18 hover:bg-sky-500/28 text-[10px] text-sky-200 cursor-pointer shrink-0"
                >
                  {t("common.actions.retry")}
                </button>
              )}
            </div>
          );
        })}
      </div>
    );
  }

  return (
    <div className="mt-2.5 space-y-2">
      {liveTeams.map((detail) => (
        <TeamSummaryRow
          key={detail.team.id}
          detail={detail}
          density="inline"
          onOpenTeamBoard={onOpenTeam}
          onInspectTask={onInspectTask}
          onQuoteTeamToMaster={onQuoteTeamToMaster}
          onResumeTeam={onResumeTeam}
          onRestoreTeam={onRestoreTeam}
          onDisbandTeam={onDisbandTeam}
        />
      ))}
      {liveTasks.length > 0 && (
        <div className="rounded-xl border border-line-subtle bg-tint-subtle divide-y divide-white/[0.05] overflow-hidden">
          {liveTasks.map((task) => (
            <InlineTaskCard
              key={task.id}
              task={task}
              variant="row"
              onInspectTask={onInspectTask}
              onOpenTeamBoard={onOpenTeam}
              onStopTask={onStopTask}
              onResumeTask={onResumeTask}
              onQuickApprove={onQuickApprove}
              onQuickMerge={onQuickMerge}
              onRunTaskVerification={onRunTaskVerification}
              onArchiveTask={onArchiveTask}
              onUnarchiveTask={onUnarchiveTask}
              onQuoteTaskToMaster={onQuoteTaskToMaster}
            />
          ))}
        </div>
      )}
      {(supersededTeams.length > 0 || supersededTasks.length > 0) && (
        <div className="flex flex-wrap items-center gap-1.5">
          {supersededTeams.map((detail) => (
            <button
              key={detail.team.id}
              type="button"
              data-entity-superseded="true"
              onClick={() => onOpenTeam(detail.team.id)}
              title={detail.team.title}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-tint-subtle hover:bg-tint border border-line-subtle text-[11.5px] text-slate-400 hover:text-indigo-200 transition-colors cursor-pointer max-w-full"
            >
              <Users className="w-3 h-3 text-violet-400/80 shrink-0" />
              <span className="truncate max-w-[260px]">
                {detail.team.title}
              </span>
              <ExternalLink className="w-2.5 h-2.5 opacity-60 shrink-0" />
            </button>
          ))}
          {supersededTasks.map((task) => (
            <button
              key={task.id}
              type="button"
              data-entity-superseded="true"
              onClick={() => onInspectTask(task.id, "timeline")}
              title={`${formatTaskProjectLabel(task, t("common.generalWorkspace"))} · ${task.title}`}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-tint-subtle hover:bg-tint border border-line-subtle text-[11.5px] text-slate-400 hover:text-indigo-200 transition-colors cursor-pointer max-w-full"
            >
              <span className="text-[10.5px] font-mono text-slate-500 shrink-0">
                {formatTaskProjectLabel(task, t("common.generalWorkspace"))}
              </span>
              <span className="text-slate-600 shrink-0">·</span>
              <span className="truncate max-w-[260px]">{task.title}</span>
              <ExternalLink className="w-2.5 h-2.5 opacity-60 shrink-0" />
            </button>
          ))}
        </div>
      )}
    </div>
  );
};
