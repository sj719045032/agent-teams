import React from "react";
import {
  AtSign,
  Eye,
  Play,
  ShieldCheck,
  Square,
  Users,
} from "lucide-react";
import type { ProviderBinaryStatus, Task, TeamDetail } from "../../types";
import {
  getTaskStatusFlags,
  isTaskDone,
  isTaskError,
  isTaskRunning,
  isTaskStandby,
  isTaskWaitingInput,
} from "../../utils/status";
import {
  KNOWN_PROVIDERS,
  ProviderBadge,
  getProviderActiveButtonStyle,
  normalizeProviderId,
} from "../ProviderBadge";
import { RunLocationBadge, formatCompactWorkdir } from "../RunLocationBadge";
import { useI18n } from "../../i18n";

interface TeamMemberSwitcherStripProps {
  teamDetail: TeamDetail;
  activeMemberId: string | null;
  providers: ProviderBinaryStatus[];
  switchingProvider?: boolean;
  onSelectMember: (memberId: string | null) => void;
  onInsertMention?: (memberName: string) => void;
  onStopTask?: (taskId: string) => void;
  onQuickApprove?: (taskId: string) => void;
  onResumeTask?: (task: Task) => void;
  onChangeProvider?: (taskId: string, providerId: string) => Promise<void> | void;
}

export const TeamMemberSwitcherStrip: React.FC<
  TeamMemberSwitcherStripProps
> = ({
  teamDetail,
  activeMemberId,
  providers,
  switchingProvider = false,
  onSelectMember,
  onInsertMention,
  onStopTask,
  onQuickApprove,
  onResumeTask,
  onChangeProvider,
}) => {
  const { t } = useI18n();
  const activeMember = activeMemberId
    ? teamDetail.members.find((m) => m.id === activeMemberId) ?? null
    : null;
  const activeFlags = activeMember ? getTaskStatusFlags(activeMember) : null;

  return (
    <div
      data-testid="team-member-switcher-strip"
      className="px-4 py-2 border-b border-line-subtle bg-panel shrink-0 space-y-1.5"
    >
      <div className="flex items-center gap-1.5 overflow-x-auto pb-0.5">
        <button
          type="button"
          data-testid="team-switcher-overview-btn"
          onClick={() => onSelectMember(null)}
          className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium border transition-colors cursor-pointer shrink-0 ${
            activeMemberId === null
              ? "bg-indigo-500/22 text-indigo-100 border-indigo-400/40"
              : "bg-card text-slate-300 hover:text-slate-100 hover:bg-tint border-line-subtle"
          }`}
        >
          <Users className="w-3 h-3 text-indigo-300" />
          <span>{t("team.overviewLabel")}</span>
        </button>

        {teamDetail.members.map((m) => {
          const isSelected = activeMemberId === m.id;
          const isRunning = isTaskRunning(m);
          const isWaiting = isTaskWaitingInput(m);
          const isStandby = isTaskStandby(m);
          const isError = isTaskError(m);
          const isDone = isTaskDone(m);
          const isReadOnly = m.accessMode === "read_only";
          const dotCls = isRunning
            ? "bg-sky-400 status-pulse"
            : isWaiting
            ? "bg-amber-400"
            : isStandby
            ? "bg-violet-400/80"
            : isError
            ? "bg-rose-400"
            : isDone
            ? "bg-emerald-400"
            : "bg-slate-500";
          const label = m.memberName?.trim() || m.title;

          return (
            <div
              key={m.id}
              data-testid="team-member-row"
              className={`inline-flex flex-col gap-0.5 pl-2 pr-1.5 py-1 rounded-lg border text-[11.5px] transition-colors shrink-0 ${
                isSelected
                  ? "bg-indigo-500/22 text-indigo-100 border-indigo-400/40"
                  : "bg-card text-slate-300 hover:bg-tint border-line-subtle"
              }`}
            >
              <div className="inline-flex items-center gap-1">
                <button
                  type="button"
                  data-testid={`team-switcher-member-${m.id}`}
                  onClick={() => onSelectMember(m.id)}
                  className="inline-flex items-center gap-1.5 cursor-pointer"
                  title={m.latestStepText || m.title}
                >
                  <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${dotCls}`} />
                  <span className="font-mono font-medium">@{label}</span>
                  <ProviderBadge provider={m.provider} />
                  {isReadOnly && (
                    <span
                      data-testid={`member-ro-badge-${m.id}`}
                      className="inline-flex items-center gap-0.5 px-1 py-0.2 rounded bg-amber-500/15 border border-amber-400/30 text-amber-200 text-[9.5px] font-mono"
                    >
                      <Eye className="w-2.5 h-2.5" />
                      {t("team.readOnlyBadge")}
                    </span>
                  )}
                </button>
                <RunLocationBadge
                  task={m}
                  peerTasks={teamDetail.members}
                  compact
                  branchMaxWidthClass="max-w-[110px]"
                />
                {onInsertMention && m.memberName && (
                  <button
                    type="button"
                    onClick={() => onInsertMention(m.memberName!)}
                    title={`@${m.memberName}`}
                    className="p-0.5 rounded text-slate-500 hover:text-indigo-200 hover:bg-indigo-500/20 cursor-pointer"
                  >
                    <AtSign className="w-3 h-3" />
                  </button>
                )}
              </div>
              {m.workdir && (
                <span
                  className="text-[10px] font-mono text-slate-500 truncate max-w-[220px]"
                  title={m.workdir}
                >
                  {formatCompactWorkdir(m.workdir)}
                </span>
              )}
            </div>
          );
        })}
      </div>

      {/* Selected member quick controls (Stop / Approve / Resume / Switch CLI) */}
      {activeMember && activeFlags && (
        <div
          data-testid="team-active-member-controls"
          className="flex items-center justify-between gap-2 pt-1 border-t border-line-subtle/60 flex-wrap"
        >
          <div className="flex items-center gap-2 min-w-0">
            <span className="text-[11px] font-mono text-indigo-200 shrink-0">
              @{activeMember.memberName || activeMember.title}
            </span>
            {(activeFlags.isError || activeFlags.isStopped) &&
            onChangeProvider ? (
              <div
                title={t("artifactDrawer.switchCliTitle")}
                className="inline-flex items-center p-0.5 rounded-lg bg-canvas border border-line shrink-0"
              >
                {(providers.length > 0
                  ? providers.map((p) => p.providerId)
                  : [...KNOWN_PROVIDERS]
                ).map((pid) => {
                  const cur = normalizeProviderId(activeMember.provider);
                  const active = cur === pid;
                  return (
                    <button
                      key={pid}
                      type="button"
                      disabled={switchingProvider}
                      onClick={() => {
                        if (!active) void onChangeProvider(activeMember.id, pid);
                      }}
                      className={`px-1.5 py-0.5 rounded-md text-[10px] font-mono font-medium border transition-colors cursor-pointer disabled:opacity-50 ${
                        active
                          ? getProviderActiveButtonStyle(pid)
                          : "text-slate-400 hover:text-slate-200 border-transparent"
                      }`}
                    >
                      {pid}
                    </button>
                  );
                })}
              </div>
            ) : null}
            {activeMember.latestStepText && (
              <span className="text-[11px] text-slate-400 truncate max-w-[300px]">
                {activeMember.latestStepText}
              </span>
            )}
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            {activeFlags.isRunning && onStopTask && (
              <button
                type="button"
                onClick={() => onStopTask(activeMember.id)}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg text-[11px] font-medium text-rose-300 bg-rose-500/12 hover:bg-rose-500/25 border border-rose-500/25 cursor-pointer"
              >
                <Square className="w-2.5 h-2.5 fill-current" />
                {t("common.actions.stop")}
              </button>
            )}
            {activeFlags.isWaiting && onQuickApprove && (
              <button
                type="button"
                onClick={() => onQuickApprove(activeMember.id)}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg text-[11px] font-medium text-amber-100 bg-amber-500/25 hover:bg-amber-500/35 border border-amber-400/35 cursor-pointer"
              >
                <ShieldCheck className="w-3 h-3" />
                {t("common.actions.quickApprove")}
              </button>
            )}
            {(activeFlags.isStopped || activeFlags.isError) && onResumeTask && (
              <button
                type="button"
                onClick={() => onResumeTask(activeMember)}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg text-[11px] font-medium text-sky-100 bg-sky-500/20 hover:bg-sky-500/30 border border-sky-400/30 cursor-pointer"
              >
                <Play className="w-2.5 h-2.5 fill-current" />
                {activeFlags.isError
                  ? t("common.actions.retry")
                  : t("common.actions.resume")}
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
};
