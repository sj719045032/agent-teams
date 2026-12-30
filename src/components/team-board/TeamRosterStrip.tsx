import React from "react";
import { AtSign, FileDiff } from "lucide-react";
import type { TeamDetail } from "../../types";
import { trackUiAction } from "../../lib/uiActionTracker";
import type { ArtifactTab } from "../TaskArtifactDrawer";
import { ProviderBadge } from "../ProviderBadge";
import { RunLocationBadge, formatCompactWorkdir } from "../RunLocationBadge";
import { MarkdownBlock } from "../MarkdownBlock";
import { formatTaskProjectLabel, isWorkspaceTask } from "../../store/appStore";
import { getTaskStatusFlags } from "../../utils/status";
import { useI18n } from "../../i18n";

interface TeamRosterStripProps {
  current: TeamDetail;
  onInsertMention: (roleName: string) => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
}

export const TeamRosterStrip: React.FC<TeamRosterStripProps> = ({
  current,
  onInsertMention,
  onInspectTask,
}) => {
  const { t } = useI18n();

  return (
    <div className="px-4 py-2.5 border-b border-line-subtle bg-panel shrink-0 space-y-2">
      {current.team.goal && (
        <MarkdownBlock
          content={current.team.goal}
          density="quote"
          tone="inherit"
          className="text-[11.5px] text-slate-400 line-clamp-2"
        />
      )}
      <div className="flex items-center justify-between text-[11px] text-slate-500">
        <span>
          {t("team.membersTitle")} ({current.members.length})
        </span>
        <span>{t("team.mentionHint")}</span>
      </div>
      <div className="space-y-1.5 max-h-52 overflow-y-auto pr-0.5">
        {current.members.map((m) => {
          const { isRunning, isWaiting, isError, isStandby, isDone } =
            getTaskStatusFlags(m);
          const hasDiff =
            m.diffFilesCount > 0 || m.diffAdditions > 0 || m.diffDeletions > 0;
          const roleName = m.memberName || m.id.slice(0, 8);
          return (
            <div
              key={m.id}
              data-testid="team-member-row"
              onClick={() => {
                trackUiAction("team_roster.inspect_member", "team_drawer");
                onInspectTask(m.id, isRunning ? "timeline" : "summary");
              }}
              title={m.title}
              className="rounded-lg bg-tint-subtle hover:bg-tint border border-line hover:border-indigo-400/35 px-2.5 py-1.5 text-[11.5px] transition-colors cursor-pointer"
            >
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                  <span
                    className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                      isRunning
                        ? "bg-sky-400 status-pulse"
                        : isWaiting
                        ? "bg-amber-400"
                        : isError
                        ? "bg-rose-400"
                        : isStandby
                        ? "bg-violet-400"
                        : isDone
                        ? "bg-emerald-400"
                        : "bg-slate-500"
                    }`}
                  />
                  <span className="font-mono text-indigo-200 font-medium shrink-0">
                    @{roleName}
                  </span>
                  <ProviderBadge provider={m.provider} />
                  <span
                    className={`text-[10.5px] shrink-0 ${
                      isWorkspaceTask(m) ? "text-teal-300/90" : "text-slate-400"
                    }`}
                  >
                    {formatTaskProjectLabel(m, t("common.generalWorkspace"))}
                  </span>
                  <RunLocationBadge
                    task={m}
                    peerTasks={current.members}
                    compact
                    branchMaxWidthClass="max-w-[160px]"
                  />
                </div>

                <div
                  className="flex items-center gap-1 shrink-0"
                  onClick={(e) => e.stopPropagation()}
                >
                  {hasDiff && (
                    <button
                      type="button"
                      onClick={() => {
                        trackUiAction(
                          "team_roster.member_diff",
                          "team_drawer"
                        );
                        onInspectTask(m.id, "diff");
                      }}
                      className="inline-flex items-center gap-0.5 px-1 py-0.2 rounded bg-indigo-500/18 hover:bg-indigo-500/30 text-[10px] font-mono text-indigo-200 cursor-pointer"
                    >
                      <FileDiff className="w-2.5 h-2.5" />+{m.diffAdditions}
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      trackUiAction(
                        "team_roster.mention_member",
                        "team_drawer"
                      );
                      onInsertMention(roleName);
                    }}
                    title={`@${roleName}`}
                    className="p-0.5 rounded text-slate-400 hover:text-indigo-200 hover:bg-tint-strong cursor-pointer"
                  >
                    <AtSign className="w-3 h-3" />
                  </button>
                </div>
              </div>
              {m.workdir && (
                <div className="mt-0.5 pl-3 flex items-center min-w-0 text-[10.5px] text-slate-500">
                  <span className="font-mono truncate" title={m.workdir}>
                    {formatCompactWorkdir(m.workdir)}
                  </span>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
};
