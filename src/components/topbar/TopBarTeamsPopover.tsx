import React, { useMemo, useState } from "react";
import { AlertTriangle, ChevronDown, Search, Users } from "lucide-react";
import type { TeamDetail } from "../../types";
import { getTeamSortRank, isTeamPaused } from "../../utils/status";
import { useI18n } from "../../i18n";
import { TeamSummaryRow } from "../TeamSummaryRow";
import {
  isTeamRunning,
  selectActiveTeams,
  selectDisbandedTeams,
} from "../../store/appStore";

interface TopBarTeamsPopoverProps {
  teams: TeamDetail[];
  isOpen: boolean;
  onToggle: () => void;
  onClose: () => void;
  onOpenTeamBoard: (teamId?: string) => void;
  onResumeTeam?: (teamId: string) => void;
  onDisbandTeam?: (teamId: string) => void;
}

export const TopBarTeamsPopover: React.FC<TopBarTeamsPopoverProps> = ({
  teams,
  isOpen,
  onToggle,
  onClose,
  onOpenTeamBoard,
  onResumeTeam,
  onDisbandTeam,
}) => {
  const { t } = useI18n();
  const [teamFilter, setTeamFilter] = useState<"active" | "disbanded">("active");
  const [teamSearch, setTeamSearch] = useState("");

  const activeTeams = useMemo(() => selectActiveTeams(teams), [teams]);
  const disbandedTeams = useMemo(() => selectDisbandedTeams(teams), [teams]);

  const visibleTeams = useMemo(() => {
    const base = teamFilter === "active" ? activeTeams : disbandedTeams;
    const q = teamSearch.trim().toLowerCase();
    const filtered = q
      ? base.filter(
          (item) =>
            item.team.title.toLowerCase().includes(q) ||
            item.team.goal.toLowerCase().includes(q) ||
            item.members.some((m) =>
              (m.memberName ?? "").toLowerCase().includes(q)
            )
        )
      : base;
    return [...filtered].sort((a, b) => {
      const d = getTeamSortRank(a) - getTeamSortRank(b);
      return d !== 0 ? d : b.team.updatedAt - a.team.updatedAt;
    });
  }, [activeTeams, disbandedTeams, teamFilter, teamSearch]);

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
                {t("team.tabDisbanded", { count: disbandedTeams.length })}
              </button>
            </div>
          </div>

          {/* Optional Search */}
          {(activeTeams.length > 5 || disbandedTeams.length > 5) && (
            <div className="px-3 py-2 border-b border-line-subtle bg-panel">
              <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-tint border border-line-subtle">
                <Search className="w-3.5 h-3.5 text-slate-500 shrink-0" />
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
            {visibleTeams.length === 0 ? (
              <div className="py-10 text-center text-[12px] text-slate-500">
                {teamFilter === "active"
                  ? t("team.emptyActive")
                  : t("team.emptyDisbanded")}
              </div>
            ) : (
              visibleTeams.map((item) => (
                <TeamSummaryRow
                  key={item.team.id}
                  detail={item}
                  density="popover"
                  onOpenTeamBoard={(teamId) => {
                    onClose();
                    onOpenTeamBoard(teamId);
                  }}
                  onResumeTeam={onResumeTeam}
                  onDisbandTeam={onDisbandTeam}
                />
              ))
            )}
          </div>
        </div>
      )}
    </div>
  );
};
