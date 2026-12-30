import React, { useMemo } from "react";
import { Code2, CornerDownLeft, FileDiff, Play, RotateCcw, Users } from "lucide-react";
import type { TeamDetail } from "../types";
import { api } from "../lib/api";
import { useI18n } from "../i18n";
import { appStoreActions, useAppStore } from "../store/appStore";
import {
  isTaskLive,
  isTaskStoppedOrError,
  isTeamCompleted,
  isTeamDisbanded,
  isTeamNotDisbanded,
  isTeamPaused,
} from "../utils/status";
import { assessTeamDisbandSafety } from "../utils/closureSafety";
import { resolveTeamCardCapabilities } from "../utils/cardQuickActions";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { ProviderBadge } from "./ProviderBadge";
import {
  TeamRunLocationBadges,
  buildRunLocationTooltip,
  resolveTaskRunLocation,
} from "./RunLocationBadge";
import { TeamClosureBadge } from "./ClosureSafetyBadge";
import { TeamDisbandAction } from "./SafeArchiveAction";
import { StepActivityText } from "./StepActivityText";

interface TeamSummaryRowProps {
  detail: TeamDetail;
  density?: "popover" | "inline";
  onOpenTeamBoard: (teamId: string) => void;
  onInspectTask?: (taskId: string, tab?: ArtifactTab) => void;
  onQuoteTeamToMaster?: (detail: TeamDetail) => void;
  onResumeTeam?: (teamId: string) => void;
  onRestoreTeam?: (teamId: string) => void;
  onDisbandTeam?: (teamId: string, force?: boolean) => void;
}

/**
 * Single source of truth for compact team overview rows across
 * `TopBar` (Teams popover), `TasksWidget` (inline chat overview), and `MasterMessageRow`.
 */
export const TeamSummaryRow: React.FC<TeamSummaryRowProps> = React.memo(
  ({
    detail,
    density = "inline",
    onOpenTeamBoard,
    onInspectTask,
    onQuoteTeamToMaster,
    onResumeTeam,
    onRestoreTeam,
    onDisbandTeam,
  }) => {
    const { t, formatRelativeTime } = useI18n();
    const projects = useAppStore((s) => s.projects);
    const workflowRuns = useAppStore((s) => s.workflowRuns);
    const pendingContinuations = useAppStore((s) => s.pendingContinuations);
    const pendingApprovals = useAppStore((s) => s.pendingApprovals);
    const { team, members } = detail;
    const disbandPreflight = useMemo(
      () =>
        assessTeamDisbandSafety(detail, {
          workflowRuns,
          pendingContinuations,
          pendingApprovals,
        }),
      [detail, workflowRuns, pendingContinuations, pendingApprovals]
    );
    const caps = useMemo(() => resolveTeamCardCapabilities(detail), [detail]);
    const projectPathById = useMemo(() => {
      const m = new Map<string, string>();
      for (const p of projects) {
        if (p.path) m.set(p.id, p.path);
      }
      return m;
    }, [projects]);
    const memberTooltip = (m: (typeof members)[number]) => {
      const loc = resolveTaskRunLocation(m, {
        projectPath: projectPathById.get(m.projectId),
        peerTasks: members,
      });
      return buildRunLocationTooltip(
        loc,
        t,
        `@${m.memberName || m.id.slice(0, 6)}`
      );
    };

    const { running, canResume, canRestore } = caps;

    const statusMeta = isTeamPaused(team)
      ? {
          dot: "bg-amber-400",
          label: t("team.statusPaused"),
          badge: "bg-amber-500/15 text-amber-200 border-amber-400/30",
        }
      : isTeamCompleted(team)
      ? {
          dot: "bg-sky-400",
          label: t("team.statusCompleted"),
          badge: "bg-sky-500/15 text-sky-200 border-sky-400/30",
        }
      : isTeamDisbanded(team)
      ? {
          dot: "bg-slate-600",
          label: t("team.statusDisbanded"),
          badge: "bg-slate-500/15 text-slate-400 border-line",
        }
      : {
          dot: running ? "bg-violet-400 status-pulse" : "bg-emerald-400",
          label: t("team.statusActive"),
          badge: "bg-emerald-500/15 text-emerald-200 border-emerald-400/30",
        };

    const activeMember = members.find(isTaskLive);
    const pausedMember = !activeMember
      ? members.find(isTaskStoppedOrError)
      : undefined;
    const statusLineMember = activeMember ?? pausedMember;

    const handleOpenIde = () => {
      if (!caps.primaryWorkdir) return;
      void api.openInIde(caps.primaryWorkdir).catch((err) => {
        appStoreActions.pushToast({ type: "error", text: String(err) });
      });
    };

    const handleOpenDiff = () => {
      if (caps.primaryDiffTaskId && onInspectTask) {
        onInspectTask(caps.primaryDiffTaskId, "diff");
      } else {
        onOpenTeamBoard(team.id);
      }
    };

    if (density === "inline") {
      return (
        <div
          onClick={() => onOpenTeamBoard(team.id)}
          className={`group rounded-xl border px-3 py-2 transition-colors cursor-pointer ${
            isTeamPaused(team)
              ? "border-amber-400/30 bg-amber-500/[0.05] hover:border-amber-400/50"
              : running
              ? "border-violet-400/35 bg-violet-500/[0.06] hover:border-violet-400/55"
              : "border-line-subtle bg-tint-subtle hover:bg-tint hover:border-violet-400/35"
          }`}
        >
          <div className="flex items-center justify-between gap-2 flex-wrap">
            <div className="flex items-center gap-2 min-w-0 flex-1 flex-wrap">
              <span
                className={`w-2 h-2 rounded-full shrink-0 ${statusMeta.dot}`}
              />
              <Users className="w-3.5 h-3.5 text-violet-400 shrink-0" />
              <span className="text-[12.5px] font-medium text-slate-100 truncate">
                {team.title}
              </span>
              <span
                className={`px-1.5 py-0.2 rounded-full text-[10px] font-medium border shrink-0 ${statusMeta.badge}`}
              >
                {statusMeta.label}
              </span>
              <TeamClosureBadge preflight={disbandPreflight} compact />
              <TeamRunLocationBadges
                members={members}
                compact
                branchMaxWidthClass="max-w-[120px]"
              />
              <div className="flex items-center gap-1 flex-wrap">
                {members.map((m) => (
                  <span
                    key={m.id}
                    title={memberTooltip(m)}
                    className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-tint border border-line-subtle text-[10.5px] text-slate-300"
                  >
                    <span className="font-mono text-indigo-200">
                      @{m.memberName || m.id.slice(0, 6)}
                    </span>
                    <ProviderBadge provider={m.provider} />
                  </span>
                ))}
              </div>
            </div>

            <div
              className="flex items-center gap-1 shrink-0"
              onClick={(e) => e.stopPropagation()}
            >
              {caps.hasTeamDiff && (
                <button
                  type="button"
                  data-testid={`team-diff-btn-${team.id}`}
                  onClick={handleOpenDiff}
                  title={t("common.actions.viewDiff")}
                  className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10.5px] font-mono tabular-nums text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 transition-colors cursor-pointer"
                >
                  <FileDiff className="w-3 h-3" />
                  <span className="text-emerald-400">+{caps.totalAdditions}</span>
                  <span className="text-rose-400">-{caps.totalDeletions}</span>
                </button>
              )}
              {canResume && onResumeTeam && (
                <button
                  type="button"
                  onClick={() => onResumeTeam(team.id)}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-emerald-200 bg-emerald-500/18 hover:bg-emerald-500/30 border border-emerald-400/30 transition-colors cursor-pointer"
                >
                  <Play className="w-2.5 h-2.5 fill-current" />
                  <span>{t("team.resume")}</span>
                </button>
              )}
              {canRestore && onRestoreTeam && (
                <button
                  type="button"
                  data-testid={`team-restore-btn-${team.id}`}
                  onClick={() => onRestoreTeam(team.id)}
                  title={t("team.restoreTitle")}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-sky-200 bg-sky-500/18 hover:bg-sky-500/30 border border-sky-400/30 transition-colors cursor-pointer"
                >
                  <RotateCcw className="w-2.5 h-2.5" />
                  <span>{t("team.restore")}</span>
                </button>
              )}
              <button
                type="button"
                onClick={() => onOpenTeamBoard(team.id)}
                className="px-2 py-0.5 rounded-md text-[11px] font-medium text-violet-200 bg-violet-500/15 hover:bg-violet-500/25 border border-violet-400/25 transition-colors cursor-pointer"
              >
                {t("team.openBoard")}
              </button>
              {caps.primaryWorkdir && !isTeamDisbanded(team) && (
                <button
                  type="button"
                  data-testid={`team-ide-btn-${team.id}`}
                  onClick={handleOpenIde}
                  title={t("common.actions.openInIde")}
                  aria-label={t("common.actions.openInIde")}
                  className="p-1 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint-strong transition-colors cursor-pointer"
                >
                  <Code2 className="w-3.5 h-3.5" />
                </button>
              )}
              {onQuoteTeamToMaster && (
                <button
                  type="button"
                  data-testid={`team-quote-btn-${team.id}`}
                  onClick={() => onQuoteTeamToMaster(detail)}
                  title={t("masterChat.inlineCard.quoteTeamTitle")}
                  aria-label={t("masterChat.inlineCard.quoteTeamTitle")}
                  className="p-1 rounded-md text-slate-400 hover:text-indigo-200 hover:bg-tint-strong transition-colors cursor-pointer"
                >
                  <CornerDownLeft className="w-3.5 h-3.5" />
                </button>
              )}
              {isTeamNotDisbanded(team) && onDisbandTeam && (
                <TeamDisbandAction
                  preflight={disbandPreflight}
                  onConfirmDisband={(force) => onDisbandTeam(team.id, force)}
                >
                  <button
                    type="button"
                    data-testid={`team-disband-btn-${team.id}`}
                    title={t("team.disband")}
                    className={`px-1.5 py-0.5 rounded-md text-[11px] transition-colors cursor-pointer ${
                      disbandPreflight.requiresHighRiskConfirmation
                        ? "text-amber-300/90 hover:text-rose-200 hover:bg-rose-500/15"
                        : "text-slate-400 hover:text-rose-300 hover:bg-rose-500/15"
                    }`}
                  >
                    {t("team.disband")}
                  </button>
                </TeamDisbandAction>
              )}
            </div>
          </div>

          {statusLineMember?.latestStepText && (
            <div className="mt-1 pl-4 text-[11px] text-slate-400 flex items-center gap-1.5 min-w-0">
              <span
                className={`font-mono shrink-0 ${
                  pausedMember ? "text-amber-300/90" : "text-indigo-300/90"
                }`}
              >
                @{statusLineMember.memberName || statusLineMember.id.slice(0, 6)}
              </span>
              <StepActivityText
                text={statusLineMember.latestStepText}
                kind={statusLineMember.latestStepKind}
                iconClassName="w-3 h-3 text-indigo-300/80 shrink-0"
              />
            </div>
          )}
        </div>
      );
    }

    return (
      <div
        onClick={() => onOpenTeamBoard(team.id)}
        className="group rounded-xl border border-line-subtle hover:border-violet-400/40 bg-tint-subtle hover:bg-tint px-3 py-2.5 transition-colors cursor-pointer"
      >
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2 min-w-0">
            <span
              className={`w-2 h-2 rounded-full shrink-0 ${statusMeta.dot}`}
            />
            <span className="text-[12.5px] font-medium text-slate-100 truncate">
              {team.title}
            </span>
            <span
              className={`px-1.5 py-0.2 rounded-full text-[10px] font-medium border shrink-0 ${statusMeta.badge}`}
            >
              {statusMeta.label}
            </span>
            <TeamClosureBadge preflight={disbandPreflight} compact />
          </div>
          <span className="text-[10.5px] text-slate-500 shrink-0 tabular-nums">
            {formatRelativeTime(team.updatedAt)}
          </span>
        </div>

        <div className="mt-1.5 flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5 flex-wrap min-w-0">
            <TeamRunLocationBadges
              members={members}
              compact
              branchMaxWidthClass="max-w-[100px]"
            />
            {members.map((m) => (
              <span
                key={m.id}
                title={memberTooltip(m)}
                className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-tint border border-line-subtle text-[10.5px] text-slate-300"
              >
                <span className="font-mono text-indigo-200">
                  @{m.memberName || m.id.slice(0, 6)}
                </span>
                <ProviderBadge provider={m.provider} />
              </span>
            ))}
          </div>

          <div
            className="flex items-center gap-1 shrink-0"
            onClick={(e) => e.stopPropagation()}
          >
            {caps.hasTeamDiff && (
              <button
                type="button"
                data-testid={`team-diff-btn-${team.id}`}
                onClick={handleOpenDiff}
                title={t("common.actions.viewDiff")}
                className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[10.5px] font-mono tabular-nums text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 cursor-pointer"
              >
                <span className="text-emerald-400">+{caps.totalAdditions}</span>
                <span className="text-rose-400">-{caps.totalDeletions}</span>
              </button>
            )}
            {canResume && onResumeTeam && (
              <button
                type="button"
                onClick={() => onResumeTeam(team.id)}
                className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] font-medium text-emerald-200 bg-emerald-500/18 hover:bg-emerald-500/30 border border-emerald-400/30 cursor-pointer"
              >
                <Play className="w-2.5 h-2.5 fill-current" />
                <span>{t("team.resume")}</span>
              </button>
            )}
            {canRestore && onRestoreTeam && (
              <button
                type="button"
                data-testid={`team-restore-btn-${team.id}`}
                onClick={() => onRestoreTeam(team.id)}
                title={t("team.restoreTitle")}
                className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] font-medium text-sky-200 bg-sky-500/18 hover:bg-sky-500/30 border border-sky-400/30 cursor-pointer"
              >
                <RotateCcw className="w-2.5 h-2.5" />
                <span>{t("team.restore")}</span>
              </button>
            )}
            {caps.primaryWorkdir && !isTeamDisbanded(team) && (
              <button
                type="button"
                data-testid={`team-ide-btn-${team.id}`}
                onClick={handleOpenIde}
                title={t("common.actions.openInIde")}
                aria-label={t("common.actions.openInIde")}
                className="p-1 rounded text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
              >
                <Code2 className="w-3.5 h-3.5" />
              </button>
            )}
            {onQuoteTeamToMaster && (
              <button
                type="button"
                data-testid={`team-quote-btn-${team.id}`}
                onClick={() => onQuoteTeamToMaster(detail)}
                title={t("masterChat.inlineCard.quoteTeamTitle")}
                aria-label={t("masterChat.inlineCard.quoteTeamTitle")}
                className="p-1 rounded text-slate-400 hover:text-indigo-200 hover:bg-tint-strong cursor-pointer"
              >
                <CornerDownLeft className="w-3.5 h-3.5" />
              </button>
            )}
            {isTeamNotDisbanded(team) && onDisbandTeam && (
              <TeamDisbandAction
                preflight={disbandPreflight}
                onConfirmDisband={(force) => onDisbandTeam(team.id, force)}
              >
                <button
                  type="button"
                  data-testid={`team-disband-btn-${team.id}`}
                  title={t("team.disband")}
                  className={`px-1.5 py-0.5 rounded text-[10.5px] cursor-pointer ${
                    disbandPreflight.requiresHighRiskConfirmation
                      ? "text-amber-300/90 hover:text-rose-200 hover:bg-rose-500/15"
                      : "text-slate-400 hover:text-rose-300 hover:bg-rose-500/15"
                  }`}
                >
                  {t("team.disband")}
                </button>
              </TeamDisbandAction>
            )}
          </div>
        </div>
      </div>
    );
  }
);
