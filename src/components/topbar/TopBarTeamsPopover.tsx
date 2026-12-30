import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ChevronDown,
  Loader2,
  Search,
  ShieldAlert,
  Users,
} from "lucide-react";
import type { TeamDetail } from "../../types";
import { isTeamCompleted, isTeamPaused } from "../../utils/status";
import { partitionBatchDisbandTeams } from "../../utils/closureSafety";
import { useI18n } from "../../i18n";
import { TeamSummaryRow } from "../TeamSummaryRow";
import type { ArtifactTab } from "../TaskArtifactDrawer";
import {
  isTeamRunning,
  selectActiveTeams,
  selectDisbandedTeams,
  useAppStore,
} from "../../store/appStore";
import {
  filterAndSortTeams,
  shouldShowTeamSearch,
  useDisbandedTeamsQuery,
} from "./useDisbandedTeamsQuery";

interface TopBarTeamsPopoverProps {
  teams: TeamDetail[];
  isOpen: boolean;
  onToggle: () => void;
  onClose: () => void;
  onOpenTeamBoard: (teamId?: string) => void;
  onInspectTask?: (taskId: string, tab?: ArtifactTab) => void;
  onQuoteTeamToMaster?: (detail: TeamDetail) => void;
  onResumeTeam?: (teamId: string) => void;
  onRestoreTeam?: (teamId: string) => void;
  onDisbandTeam?: (teamId: string, force?: boolean) => void;
  onDisbandCompletedTeams?: (completedTeams: TeamDetail[]) => void;
}

export const TopBarTeamsPopover: React.FC<TopBarTeamsPopoverProps> = ({
  teams,
  isOpen,
  onToggle,
  onClose,
  onOpenTeamBoard,
  onInspectTask,
  onQuoteTeamToMaster,
  onResumeTeam,
  onRestoreTeam,
  onDisbandTeam,
  onDisbandCompletedTeams,
}) => {
  const { t } = useI18n();
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const pendingContinuations = useAppStore((s) => s.pendingContinuations);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);
  const [teamFilter, setTeamFilter] = useState<"active" | "disbanded">("active");
  const [teamSearch, setTeamSearch] = useState("");

  const safetyCtx = useMemo(
    () => ({ workflowRuns, pendingContinuations, pendingApprovals }),
    [workflowRuns, pendingContinuations, pendingApprovals]
  );

  const activeTeams = useMemo(() => selectActiveTeams(teams), [teams]);
  const fallbackDisbandedTeams = useMemo(
    () => selectDisbandedTeams(teams),
    [teams]
  );
  const {
    disbandedTeams,
    disbandedTabCount,
    disbandedMatchedTotal,
    hasMoreDisbanded,
    loadingDisbanded,
    loadingMoreDisbanded,
    loadMoreDisbanded,
  } = useDisbandedTeamsQuery({
    isOpen,
    teamFilter,
    search: teamSearch,
    fallbackDisbandedTeams,
    activeTeamsCount: activeTeams.length,
  });

  const completedTeams = useMemo(
    () => activeTeams.filter(isTeamCompleted),
    [activeTeams]
  );
  const completedBatchPartition = useMemo(
    () => partitionBatchDisbandTeams(completedTeams, safetyCtx),
    [completedTeams, safetyCtx]
  );
  const skippedCompletedCount =
    completedBatchPartition.protectedSkipped.length +
    completedBatchPartition.unmergedSkipped.length;

  const visibleTeams = useMemo(() => {
    if (teamFilter === "active") {
      return filterAndSortTeams(activeTeams, teamSearch);
    }
    return disbandedTeams;
  }, [activeTeams, disbandedTeams, teamFilter, teamSearch]);

  const showSearch = shouldShowTeamSearch({
    activeCount: activeTeams.length,
    disbandedTotal: disbandedTabCount,
    search: teamSearch,
  });
  const trimmedSearch = teamSearch.trim();

  const hasRunning = activeTeams.some(isTeamRunning);
  const hasPaused = activeTeams.some(isTeamPaused);

  return (
    <div className="relative">
      <button
        type="button"
        onClick={onToggle}
        className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer ${
          isOpen
            ? "bg-violet-500/22 text-violet-100 border-violet-400/45"
            : hasPaused
            ? "bg-amber-500/12 text-amber-200 border-amber-400/35 hover:bg-amber-500/20"
            : hasRunning
            ? "bg-violet-500/15 text-violet-200 border-violet-400/35 hover:bg-violet-500/25"
            : "bg-tint text-slate-300 border-line hover:bg-tint-strong"
        }`}
      >
        {hasPaused ? (
          <AlertTriangle className="w-3 h-3 text-amber-400 shrink-0" />
        ) : hasRunning ? (
          <span className="w-1.5 h-1.5 rounded-full bg-violet-400 status-pulse shrink-0" />
        ) : (
          <Users className="w-3 h-3 text-violet-400 shrink-0" />
        )}
        <span className="tabular-nums">
          {t("team.topBarCapsule", { count: activeTeams.length })}
        </span>
        <ChevronDown
          className={`w-3 h-3 opacity-70 transition-transform ${
            isOpen ? "rotate-180" : ""
          }`}
        />
      </button>

      {isOpen && (
        <div className="absolute left-0 top-full mt-2 w-[450px] max-w-[92vw] rounded-2xl bg-card border border-line-strong shadow-[0_20px_60px_rgba(0,0,0,0.75)] overflow-hidden z-50">
          {/* Popover Header: Active vs Disbanded Tabs */}
          <div className="px-3.5 py-2.5 border-b border-line-subtle flex items-center justify-between gap-2 bg-card-header">
            <div className="flex items-center gap-1">
              <button
                type="button"
                onClick={() => setTeamFilter("active")}
                className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                  teamFilter === "active"
                    ? "bg-violet-500/25 text-violet-200"
                    : "text-slate-400 hover:text-slate-200"
                }`}
              >
                {t("team.tabActive", { count: activeTeams.length })}
              </button>
              <button
                type="button"
                onClick={() => setTeamFilter("disbanded")}
                className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                  teamFilter === "disbanded"
                    ? "bg-violet-500/25 text-violet-200"
                    : "text-slate-400 hover:text-slate-200"
                }`}
              >
                {t("team.tabDisbanded", { count: disbandedTabCount })}
              </button>
            </div>

            {teamFilter === "active" &&
              completedTeams.length > 0 &&
              onDisbandCompletedTeams && (
                <button
                  type="button"
                  data-testid="topbar-cleanup-completed-teams-btn"
                  onClick={() => onDisbandCompletedTeams(completedTeams)}
                  title={
                    completedBatchPartition.safeToDisband.length === 0
                      ? t("archiveSafety.batchTeamProtectedHint")
                      : t("team.cleanupCompletedTitle")
                  }
                  className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] cursor-pointer transition-colors ${
                    completedBatchPartition.safeToDisband.length === 0
                      ? "text-amber-300/90 hover:text-amber-200 hover:bg-amber-500/15"
                      : "text-slate-400 hover:text-slate-100 hover:bg-tint"
                  }`}
                >
                  {completedBatchPartition.safeToDisband.length === 0 ? (
                    <ShieldAlert className="w-3 h-3 shrink-0" />
                  ) : (
                    <Archive className="w-3 h-3 shrink-0" />
                  )}
                  <span>
                    {skippedCompletedCount > 0
                      ? t("archiveSafety.batchTeamBtnWithSkipped", {
                          safe: completedBatchPartition.safeToDisband.length,
                          skipped: skippedCompletedCount,
                        })
                      : t("team.cleanupCompleted")}
                  </span>
                </button>
              )}
          </div>

          {/* Search */}
          {showSearch && (
            <div className="px-3 py-2 border-b border-line-subtle bg-panel">
              <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-tint border border-line-subtle">
                {teamFilter === "disbanded" && loadingDisbanded ? (
                  <Loader2 className="w-3.5 h-3.5 text-violet-400 animate-spin shrink-0" />
                ) : (
                  <Search className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                )}
                <input
                  value={teamSearch}
                  onChange={(e) => setTeamSearch(e.target.value)}
                  placeholder={t("team.searchPlaceholder")}
                  className="w-full bg-transparent text-[12px] text-slate-200 placeholder:text-slate-500 focus:outline-none"
                />
              </div>
            </div>
          )}

          {/* Team Rows */}
          <div className="max-h-[420px] overflow-y-auto p-2 space-y-1.5">
            {teamFilter === "disbanded" &&
            loadingDisbanded &&
            visibleTeams.length === 0 ? (
              <div className="py-10 flex items-center justify-center gap-2 text-[12px] text-slate-400">
                <Loader2 className="w-3.5 h-3.5 animate-spin text-violet-400 shrink-0" />
                <span>{t("team.loadingDisbanded")}</span>
              </div>
            ) : visibleTeams.length === 0 ? (
              <div className="py-10 text-center text-[12px] text-slate-500">
                {trimmedSearch
                  ? t("team.searchNoMatch", { query: trimmedSearch })
                  : teamFilter === "active"
                  ? t("team.emptyActive")
                  : t("team.emptyDisbanded")}
              </div>
            ) : (
              <>
                {visibleTeams.map((item) => (
                  <TeamSummaryRow
                    key={item.team.id}
                    detail={item}
                    density="popover"
                    onOpenTeamBoard={(teamId) => {
                      onClose();
                      onOpenTeamBoard(teamId);
                    }}
                    onInspectTask={
                      onInspectTask
                        ? (taskId, tab) => {
                            onClose();
                            onInspectTask(taskId, tab);
                          }
                        : undefined
                    }
                    onQuoteTeamToMaster={
                      onQuoteTeamToMaster
                        ? (detail) => {
                            onClose();
                            onQuoteTeamToMaster(detail);
                          }
                        : undefined
                    }
                    onResumeTeam={onResumeTeam}
                    onRestoreTeam={onRestoreTeam}
                    onDisbandTeam={onDisbandTeam}
                  />
                ))}
                {teamFilter === "disbanded" && hasMoreDisbanded && (
                  <button
                    type="button"
                    data-testid="topbar-load-more-disbanded-teams-btn"
                    disabled={loadingMoreDisbanded}
                    onClick={loadMoreDisbanded}
                    className="w-full py-1.5 rounded-lg text-[11.5px] font-medium text-violet-200 bg-tint hover:bg-tint-strong border border-line-subtle transition-colors cursor-pointer disabled:opacity-60 inline-flex items-center justify-center gap-1.5"
                  >
                    {loadingMoreDisbanded && (
                      <Loader2 className="w-3 h-3 animate-spin shrink-0" />
                    )}
                    <span>
                      {t("team.loadMoreDisbanded", {
                        shown: visibleTeams.length,
                        total: disbandedMatchedTotal,
                      })}
                    </span>
                  </button>
                )}
              </>
            )}
          </div>
        </div>
      )}
    </div>
  );
};
