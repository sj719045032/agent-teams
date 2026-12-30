import React from "react";
import {
  Maximize2,
  Minimize2,
  PanelRight,
  Play,
  Power,
  Users,
  X,
} from "lucide-react";
import type { TeamDetail, TeamDisbandPreflight } from "../../types";
import { trackUiAction } from "../../lib/uiActionTracker";
import {
  TeamStatus,
  isTaskStoppedOrError,
  isTeamNotDisbanded,
  isTeamPaused,
} from "../../utils/status";
import { isTeamRunning } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { TeamClosureBadge } from "../ClosureSafetyBadge";
import { TeamDisbandAction } from "../SafeArchiveAction";
import {
  RowOverflowMenu,
  type RowOverflowMenuItem,
} from "../RowOverflowMenu";

interface TeamDrawerHeaderProps {
  current: TeamDetail | null;
  disbandPreflight: TeamDisbandPreflight | null;
  pinned: boolean;
  expanded: boolean;
  onTogglePin?: () => void;
  onToggleExpanded: () => void;
  onRequestClose: () => void;
  onResumeTeam?: (teamId: string) => Promise<void> | void;
  onDisbandTeam: (teamId: string, force?: boolean) => Promise<boolean | void>;
}

export const TeamDrawerHeader: React.FC<TeamDrawerHeaderProps> = ({
  current,
  disbandPreflight,
  pinned,
  expanded,
  onTogglePin,
  onToggleExpanded,
  onRequestClose,
  onResumeTeam,
  onDisbandTeam,
}) => {
  const { t } = useI18n();

  const statusBadge = (status: TeamStatus) => {
    switch (status) {
      case TeamStatus.Paused:
        return {
          label: t("team.statusPaused"),
          cls: "bg-amber-500/18 text-amber-200 border-amber-400/35",
        };
      case TeamStatus.Completed:
        return {
          label: t("team.statusCompleted"),
          cls: "bg-sky-500/18 text-sky-200 border-sky-400/35",
        };
      case TeamStatus.Disbanded:
        return {
          label: t("team.statusDisbanded"),
          cls: "bg-slate-500/20 text-slate-400 border-line",
        };
      default:
        return {
          label: t("team.statusActive"),
          cls: "bg-emerald-500/18 text-emerald-200 border-emerald-400/35",
        };
    }
  };

  return (
    <div className="px-4 py-3 border-b border-line-subtle bg-card flex items-center justify-between gap-3 shrink-0">
      <div className="flex items-center gap-2 min-w-0">
        <Users className="w-4 h-4 text-indigo-400 shrink-0" />
        <h3 className="text-[13.5px] font-semibold text-slate-100 truncate">
          {current ? current.team.title : t("team.drawerTitle")}
        </h3>
        {current && (
          <>
            <span
              className={`px-1.5 py-0.2 rounded-full text-[10.5px] font-medium border shrink-0 ${
                statusBadge(current.team.status).cls
              }`}
            >
              {statusBadge(current.team.status).label}
            </span>
            {disbandPreflight && (
              <TeamClosureBadge preflight={disbandPreflight} compact />
            )}
            <span className="px-1.5 py-0.2 rounded bg-tint text-[10.5px] font-mono text-slate-400 shrink-0">
              {t("team.rounds", {
                used: current.team.handoffRoundsUsed,
                max: current.team.maxHandoffRounds,
              })}
            </span>
          </>
        )}
      </div>

      <div className="flex items-center gap-1.5 shrink-0">
        {current &&
          onResumeTeam &&
          isTeamNotDisbanded(current) &&
          !isTeamRunning(current) &&
          (isTeamPaused(current) ||
            current.members.some(isTaskStoppedOrError)) && (
            <button
              type="button"
              onClick={() => {
                trackUiAction("team_drawer.resume", "team_drawer");
                void onResumeTeam(current.team.id);
              }}
              className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-emerald-200 bg-emerald-500/18 hover:bg-emerald-500/30 border border-emerald-400/30 transition-colors cursor-pointer"
            >
              <Play className="w-3 h-3 fill-current" />
              <span>{t("team.resume")}</span>
            </button>
          )}
        {current && disbandPreflight && isTeamNotDisbanded(current) && (
          <RowOverflowMenu
            size="sm"
            testId="team-drawer-more-btn"
            title={t("artifactDrawer.git.moreActions")}
            telemetrySurface="team_drawer"
            items={
              [
                {
                  id: "team_drawer.disband",
                  render: ({
                    closeMenu,
                    dangerItemClassName,
                    trackClick,
                  }) => (
                    <TeamDisbandAction
                      preflight={disbandPreflight}
                      onConfirmDisband={(force) => {
                        trackClick("team_drawer.disband");
                        closeMenu();
                        return onDisbandTeam(current.team.id, force);
                      }}
                    >
                      <button
                        type="button"
                        role="menuitem"
                        data-testid="team-drawer-disband-btn"
                        className={dangerItemClassName}
                      >
                        <Power className="w-3.5 h-3.5 shrink-0" />
                        <span className="truncate">{t("team.disband")}</span>
                      </button>
                    </TeamDisbandAction>
                  ),
                },
              ] satisfies RowOverflowMenuItem[]
            }
          />
        )}
        {onTogglePin && (
          <button
            type="button"
            onClick={onTogglePin}
            title={
              pinned
                ? t("artifactDrawer.unpinSplit")
                : t("artifactDrawer.pinSplit")
            }
            className={`inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium border transition-colors cursor-pointer ${
              pinned
                ? "bg-indigo-500/22 text-indigo-100 border-indigo-400/40"
                : "bg-tint text-slate-300 hover:text-slate-100 hover:bg-tint-strong border-line"
            }`}
          >
            <PanelRight className="w-3.5 h-3.5" />
            <span>
              {pinned
                ? t("artifactDrawer.pinnedShort")
                : t("artifactDrawer.pinShort")}
            </span>
          </button>
        )}
        {!pinned && (
          <button
            type="button"
            onClick={onToggleExpanded}
            title={
              expanded
                ? t("artifactDrawer.restoreWidth")
                : t("artifactDrawer.expandWidth")
            }
            className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
          >
            {expanded ? (
              <Minimize2 className="w-3.5 h-3.5" />
            ) : (
              <Maximize2 className="w-3.5 h-3.5" />
            )}
          </button>
        )}
        <button
          type="button"
          onClick={onRequestClose}
          title={t("common.actions.closeEsc")}
          className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
        >
          <X className="w-4 h-4" />
        </button>
      </div>
    </div>
  );
};
