import React, { useState } from "react";
import {
  Award,
  ChevronDown,
  ChevronRight,
  FileDiff,
  GitBranch,
  Loader2,
  MessageSquare,
  ScrollText,
  Sparkles,
} from "lucide-react";
import type { TeamDetail, WorkspaceDeliverable } from "../../types";
import { useI18n } from "../../i18n";
import { MarkdownBlock } from "../MarkdownBlock";
import { CopyButton } from "../CopyButton";
import { ProviderBadge } from "../ProviderBadge";
import { isTaskDone, isTaskError, isTaskRunning } from "../../utils/status";

interface TeamConclusionPanelProps {
  teamDetail: TeamDetail;
  deliverables: WorkspaceDeliverable[];
  onSwitchToBoard: () => void;
  onSwitchToChanges: (workspaceKey?: string) => void;
  onInspectMemberTimeline: (memberId: string) => void;
}

export const TeamConclusionPanel: React.FC<TeamConclusionPanelProps> = ({
  teamDetail,
  deliverables,
  onSwitchToBoard,
  onSwitchToChanges,
  onInspectMemberTimeline,
}) => {
  const { t, formatRelativeTime } = useI18n();
  const [membersExpanded, setMembersExpanded] = useState(false);

  const { team, members } = teamDetail;
  const conclusionText = (team.conclusionMarkdown ?? "").trim();
  const conclusionSource = team.conclusionSource ?? "none";
  const hasConclusion = conclusionText.length > 0 && conclusionSource !== "none";

  const sourceBadge =
    conclusionSource === "explicit_board"
      ? {
          icon: <Award className="w-3.5 h-3.5 text-emerald-400" />,
          label: team.conclusionAuthor
            ? t("team.conclusion.badgeExplicitBy", {
                author: team.conclusionAuthor,
              })
            : t("team.conclusion.badgeExplicit"),
          cls: "bg-emerald-500/15 text-emerald-200 border-emerald-400/35",
        }
      : conclusionSource === "auto_synthesized"
      ? {
          icon: <Sparkles className="w-3.5 h-3.5 text-sky-400" />,
          label: t("team.conclusion.badgeAuto"),
          cls: "bg-sky-500/15 text-sky-200 border-sky-400/35",
        }
      : {
          icon: <Loader2 className="w-3.5 h-3.5 text-indigo-400 animate-spin" />,
          label: t("team.conclusion.badgeInProgress"),
          cls: "bg-indigo-500/15 text-indigo-200 border-indigo-400/35",
        };

  return (
    <div
      data-testid="team-conclusion-panel"
      className="space-y-4 max-w-none"
    >
      {/* Top Provenance Header */}
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 flex-wrap">
          <span
            data-testid="team-conclusion-source-badge"
            className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border ${sourceBadge.cls}`}
          >
            {sourceBadge.icon}
            <span>{sourceBadge.label}</span>
          </span>
          {team.conclusionUpdatedAt && (
            <span className="text-[11px] text-slate-500">
              {t("artifactDrawer.updatedAt", {
                time: formatRelativeTime(team.conclusionUpdatedAt),
              })}
            </span>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          {hasConclusion && (
            <CopyButton
              text={conclusionText}
              label={t("team.conclusion.copyFull")}
            />
          )}
          <button
            type="button"
            onClick={onSwitchToBoard}
            className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle transition-colors cursor-pointer"
          >
            <MessageSquare className="w-3 h-3 text-indigo-300" />
            <span>{t("team.conclusion.jumpToBoard")}</span>
          </button>
          {deliverables.length > 0 && (
            <button
              type="button"
              onClick={() => onSwitchToChanges()}
              className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle transition-colors cursor-pointer"
            >
              <FileDiff className="w-3 h-3 text-emerald-300" />
              <span>{t("team.conclusion.jumpToChanges")}</span>
            </button>
          )}
        </div>
      </div>

      {/* Main Conclusion Card or In-Progress Overview */}
      {hasConclusion ? (
        <div
          data-testid="team-conclusion-body"
          className="rounded-xl border border-line-subtle bg-card px-5 py-4 text-[13.5px] leading-relaxed text-slate-100"
        >
          <MarkdownBlock content={conclusionText} />
        </div>
      ) : (
        <div className="rounded-xl border border-line-subtle bg-card px-5 py-4 space-y-3">
          {team.goal && (
            <div className="space-y-1">
              <div className="text-[11px] font-medium text-slate-400 uppercase tracking-wide">
                {t("team.conclusion.goalLabel")}
              </div>
              <p className="text-[13px] text-slate-200 leading-relaxed">
                {team.goal}
              </p>
            </div>
          )}
          <p className="text-[12.5px] text-slate-400 leading-relaxed">
            {t("team.conclusion.inProgressHint")}
          </p>
        </div>
      )}

      {/* Workspace Summary Quick Links */}
      {deliverables.length > 0 && (
        <div className="flex items-center gap-2 flex-wrap">
          {deliverables.map((d) => (
            <button
              key={d.workspaceKey}
              type="button"
              onClick={() => onSwitchToChanges(d.workspaceKey)}
              className="inline-flex items-center gap-2 px-2.5 py-1.5 rounded-lg bg-panel hover:bg-tint border border-line-subtle text-[11.5px] transition-colors cursor-pointer"
            >
              <span className="font-medium text-slate-200">
                {d.projectName}
              </span>
              {d.branchName && (
                <span className="inline-flex items-center gap-1 font-mono text-[10.5px] text-violet-300">
                  <GitBranch className="w-3 h-3" />
                  {d.branchName}
                </span>
              )}
              <span className="font-mono text-[10.5px] tabular-nums">
                <span className="text-emerald-400">+{d.diffAdditions}</span>{" "}
                <span className="text-rose-400">-{d.diffDeletions}</span>
              </span>
            </button>
          ))}
        </div>
      )}

      {/* Collapsible Per-Member Output Summaries */}
      <div className="rounded-xl border border-line-subtle bg-panel overflow-hidden">
        <button
          type="button"
          onClick={() => setMembersExpanded((v) => !v)}
          className="w-full px-3.5 py-2.5 flex items-center justify-between gap-2 text-left text-[12px] font-medium text-slate-300 hover:text-slate-100 hover:bg-tint transition-colors cursor-pointer"
        >
          <span className="inline-flex items-center gap-1.5">
            {membersExpanded ? (
              <ChevronDown className="w-3.5 h-3.5 text-indigo-300" />
            ) : (
              <ChevronRight className="w-3.5 h-3.5 text-slate-500" />
            )}
            <span>
              {t("team.conclusion.membersAccordion", {
                count: members.length,
              })}
            </span>
          </span>
        </button>

        {membersExpanded && (
          <div className="border-t border-line-subtle divide-y divide-white/[0.05]">
            {members.map((m) => {
              const label = m.memberName?.trim() || m.title;
              const summary = m.finalSummary?.trim() || "";
              const statusDot = isTaskRunning(m)
                ? "bg-sky-400 status-pulse"
                : isTaskError(m)
                ? "bg-rose-400"
                : isTaskDone(m)
                ? "bg-emerald-400"
                : "bg-slate-500";
              return (
                <div key={m.id} className="px-4 py-3 space-y-2 bg-card/50">
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-2 min-w-0">
                      <span className={`w-1.5 h-1.5 rounded-full ${statusDot}`} />
                      <span className="font-mono text-[12px] font-semibold text-slate-200">
                        @{label}
                      </span>
                      <ProviderBadge provider={m.provider} />
                      <span className="text-[11px] text-slate-500 truncate">
                        {m.projectName}
                      </span>
                    </div>
                    <button
                      type="button"
                      onClick={() => onInspectMemberTimeline(m.id)}
                      className="inline-flex items-center gap-1 px-2 py-0.5 rounded text-[11px] text-indigo-300 hover:text-indigo-100 hover:bg-indigo-500/20 cursor-pointer shrink-0"
                    >
                      <ScrollText className="w-3 h-3" />
                      <span>{t("team.conclusion.inspectTimeline")}</span>
                    </button>
                  </div>
                  {summary ? (
                    <div className="text-[12.5px] text-slate-300 leading-relaxed">
                      <MarkdownBlock content={summary} />
                    </div>
                  ) : (
                    <p className="text-[12px] text-slate-500">
                      {m.errorMessage ||
                        m.latestStepText ||
                        t("team.conclusion.memberNoOutput")}
                    </p>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
};
