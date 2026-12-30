import React from "react";
import {
  AlertTriangle,
  Archive,
  ArrowUpRight,
  CheckCircle2,
  Code2,
  CornerDownLeft,
  FileDiff,
  FolderGit2,
  FolderPlus,
  HelpCircle,
  Inbox,
  LayoutTemplate,
  ListChecks,
  Maximize2,
  Minimize2,
  Moon,
  PauseCircle,
  Play,
  RefreshCw,
  RotateCcw,
  Settings,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Square,
  Star,
  Terminal,
  Trash2,
  Users,
  XCircle,
} from "lucide-react";
import type {
  ApprovalDecisionAction,
  Task,
  TeamDetail,
} from "../../types";
import { api } from "../../lib/api";
import { useI18n } from "../../i18n";
import {
  appStoreActions,
  isAttentionPermissionApproval,
  isAttentionReadyForDelivery,
  isAttentionVerificationExhausted,
} from "../../store/appStore";
import { getTaskStatusFlags } from "../../utils/status";
import {
  resolveTaskCardCapabilities,
  resolveTeamCardCapabilities,
} from "../../utils/cardQuickActions";
import type { QuickActionItem } from "../../utils/quickActions";
import { SkillIcon } from "../composer/SkillIcon";
import { ProviderBadge } from "../ProviderBadge";
import type { ArtifactTab } from "../TaskArtifactDrawer";

export interface QuickActionRowCallbacks {
  runAndClose: (fn: () => void | Promise<void>) => void;
  applyTemplateAction: (
    item: Extract<QuickActionItem, { kind: "template" }>,
    forceEdit?: boolean
  ) => void;
  onOpenAttentionInbox: () => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard: (teamId: string) => void;
  onResolveApproval: (
    approvalId: string,
    decision: ApprovalDecisionAction
  ) => Promise<void>;
  onRunTaskVerification: (taskId: string) => Promise<void>;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onResumeTeam: (teamId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onQuoteTeamToMaster: (detail: TeamDetail) => void;
  onConfigureProject: (projectId: string) => void;
}

interface QuickActionRowProps {
  entry: QuickActionItem;
  active: boolean;
  compact: boolean;
  confirmingReset?: boolean;
  onConfirmReset?: () => void;
  onCancelConfirmReset?: () => void;
  onHover: () => void;
  onExecute: (shiftKey: boolean) => void;
  callbacks: QuickActionRowCallbacks;
}

function renderWorkspaceIcon(
  actionId: Extract<QuickActionItem, { kind: "workspace" }>["actionId"],
  compact: boolean
) {
  switch (actionId) {
    case "open_attention_inbox":
      return <Inbox className="w-3.5 h-3.5 text-rose-300 shrink-0" />;
    case "archive_done_tasks":
      return <Archive className="w-3.5 h-3.5 text-emerald-300 shrink-0" />;
    case "disband_completed_teams":
      return <Users className="w-3.5 h-3.5 text-violet-300 shrink-0" />;
    case "run_status_check":
      return <ListChecks className="w-3.5 h-3.5 text-sky-300 shrink-0" />;
    case "run_clean_workspaces":
      return <Trash2 className="w-3.5 h-3.5 text-slate-300 shrink-0" />;
    case "scan_local_repos":
      return <Sparkles className="w-3.5 h-3.5 text-indigo-300 shrink-0" />;
    case "pick_project_folder":
      return <FolderPlus className="w-3.5 h-3.5 text-indigo-300 shrink-0" />;
    case "new_master_session":
      return <RotateCcw className="w-3.5 h-3.5 text-slate-300 shrink-0" />;
    case "toggle_compact":
      return compact ? (
        <Maximize2 className="w-3.5 h-3.5 text-indigo-300 shrink-0" />
      ) : (
        <Minimize2 className="w-3.5 h-3.5 text-slate-300 shrink-0" />
      );
    case "cycle_theme":
      return <Moon className="w-3.5 h-3.5 text-amber-300 shrink-0" />;
    case "open_settings":
      return <Settings className="w-3.5 h-3.5 text-slate-300 shrink-0" />;
    case "open_onboarding":
      return <HelpCircle className="w-3.5 h-3.5 text-cyan-300 shrink-0" />;
  }
}

function renderLeadingIcon(entry: QuickActionItem, compact: boolean) {
  switch (entry.kind) {
    case "attention":
      return isAttentionVerificationExhausted(entry.item) ? (
        <AlertTriangle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
      ) : isAttentionReadyForDelivery(entry.item) ? (
        <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
      ) : (
        <ShieldCheck className="w-3.5 h-3.5 text-amber-400 shrink-0" />
      );
    case "template":
      return <SkillIcon icon={entry.template.icon} className="w-3.5 h-3.5" />;
    case "workspace":
      return renderWorkspaceIcon(entry.actionId, compact);
    case "task": {
      const flags = getTaskStatusFlags(entry.task);
      if (flags.isRunning) {
        return (
          <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0 mx-0.5" />
        );
      }
      if (flags.isWaiting) {
        return <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0" />;
      }
      if (flags.isError) {
        return <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />;
      }
      if (flags.isDone) {
        return <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />;
      }
      return <PauseCircle className="w-3.5 h-3.5 text-slate-400 shrink-0" />;
    }
    case "team":
      return <Users className="w-3.5 h-3.5 text-violet-400 shrink-0" />;
    case "project":
      return <FolderGit2 className="w-3.5 h-3.5 text-indigo-400 shrink-0" />;
  }
}

export const QuickActionRow: React.FC<QuickActionRowProps> = ({
  entry,
  active,
  compact,
  confirmingReset = false,
  onConfirmReset,
  onCancelConfirmReset,
  onHover,
  onExecute,
  callbacks,
}) => {
  const { t } = useI18n();
  const disabled = entry.kind === "workspace" && Boolean(entry.disabled);
  const {
    runAndClose,
    applyTemplateAction,
    onOpenAttentionInbox,
    onInspectTask,
    onOpenTeamBoard,
    onResolveApproval,
    onRunTaskVerification,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onResumeTeam,
    onQuoteTaskToMaster,
    onQuoteTeamToMaster,
    onConfigureProject,
  } = callbacks;

  const renderInlineActions = () => {
    switch (entry.kind) {
      case "attention": {
        const it = entry.item;
        return (
          <>
            {isAttentionPermissionApproval(it) && it.approvalId && (
              <button
                type="button"
                onClick={() =>
                  runAndClose(() =>
                    onResolveApproval(it.approvalId!, "allow_once")
                  )
                }
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium bg-amber-500/22 hover:bg-amber-500/35 text-amber-100 border border-amber-400/35 cursor-pointer"
              >
                <ShieldCheck className="w-3 h-3" />
                {t("quickActions.actionApprove")}
              </button>
            )}
            {isAttentionVerificationExhausted(it) && it.taskId && (
              <button
                type="button"
                onClick={() =>
                  runAndClose(() => onRunTaskVerification(it.taskId!))
                }
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium bg-amber-500/18 hover:bg-amber-500/30 text-amber-100 border border-amber-400/30 cursor-pointer"
              >
                <RefreshCw className="w-3 h-3" />
                {t("quickActions.actionVerify")}
              </button>
            )}
            {isAttentionReadyForDelivery(it) && it.taskId && (
              <button
                type="button"
                onClick={() =>
                  runAndClose(() => onInspectTask(it.taskId!, "diff"))
                }
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium bg-indigo-500/20 hover:bg-indigo-500/30 text-indigo-100 border border-indigo-400/30 cursor-pointer"
              >
                <FileDiff className="w-3 h-3" />
                {t("quickActions.actionDiff")}
              </button>
            )}
            <button
              type="button"
              onClick={() => runAndClose(() => onOpenAttentionInbox())}
              className="px-2 py-0.5 rounded-md text-[11px] text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer"
            >
              {t("quickActions.actionInspect")}
            </button>
          </>
        );
      }

      case "template":
        return (
          <>
            {entry.template.pinned && (
              <Star className="w-3 h-3 text-amber-400 fill-current shrink-0 mr-0.5" />
            )}
            {entry.template.autoSend ? (
              <>
                <button
                  type="button"
                  onClick={() => applyTemplateAction(entry, true)}
                  className="px-2 py-0.5 rounded-md text-[11px] text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer"
                >
                  {t("quickActions.actionFillEdit")}
                </button>
                <button
                  type="button"
                  onClick={() => applyTemplateAction(entry, false)}
                  className="inline-flex items-center gap-0.5 px-2 py-0.5 rounded-md text-[11px] font-medium text-emerald-200 bg-emerald-500/18 hover:bg-emerald-500/30 border border-emerald-400/30 cursor-pointer"
                >
                  {t("quickActions.actionSendNow")}
                  <ArrowUpRight className="w-3 h-3" />
                </button>
              </>
            ) : (
              <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-200 bg-indigo-500/15 border border-indigo-400/25">
                <LayoutTemplate className="w-3 h-3" />
                {t("quickActions.actionFillEdit")}
              </span>
            )}
          </>
        );

      case "workspace":
        if (entry.actionId === "new_master_session" && confirmingReset) {
          return (
            <div className="inline-flex items-center gap-1">
              <span className="text-[11px] font-medium text-amber-200 mr-0.5">
                {t("common.confirm.resetMasterTitle")}
              </span>
              <button
                type="button"
                data-testid="quick-action-cancel-reset"
                onClick={() => onCancelConfirmReset?.()}
                className="px-2 py-0.5 rounded-md text-[11px] text-slate-300 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer"
              >
                {t("common.actions.cancel")}
              </button>
              <button
                type="button"
                data-testid="quick-action-confirm-reset"
                onClick={() => onConfirmReset?.()}
                className="px-2 py-0.5 rounded-md text-[11px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 cursor-pointer"
              >
                {t("common.confirm.resetMasterOk")}
              </button>
            </div>
          );
        }
        return (
          <>
            {entry.badge && (
              <span className="px-1.5 py-0.5 rounded-full text-[10.5px] font-mono tabular-nums bg-indigo-500/20 text-indigo-200 border border-indigo-400/30">
                {entry.badge}
              </span>
            )}
            {entry.shortcut && (
              <kbd className="px-1.5 py-0.5 rounded bg-tint border border-line font-mono text-[10px] text-slate-400">
                {entry.shortcut}
              </kbd>
            )}
          </>
        );

      case "task": {
        const flags = getTaskStatusFlags(entry.task);
        const caps = resolveTaskCardCapabilities(entry.task, {
          project: entry.project ?? null,
          latestVerification: entry.latestVerification ?? null,
        });
        return (
          <>
            <ProviderBadge provider={entry.task.provider} />
            {flags.isRunning && (
              <button
                type="button"
                onClick={() => runAndClose(() => onStopTask(entry.task.id))}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-rose-300 bg-rose-500/12 hover:bg-rose-500/25 border border-rose-500/20 cursor-pointer"
              >
                <Square className="w-2.5 h-2.5 fill-current" />
                {t("quickActions.actionStop")}
              </button>
            )}
            {flags.isWaiting && (
              <button
                type="button"
                onClick={() => runAndClose(() => onQuickApprove(entry.task.id))}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-amber-100 bg-amber-500/25 hover:bg-amber-500/35 border border-amber-400/35 cursor-pointer"
              >
                <ShieldCheck className="w-3 h-3" />
                {t("quickActions.actionApprove")}
              </button>
            )}
            {(flags.isStopped || flags.isError) && (
              <button
                type="button"
                onClick={() => runAndClose(() => onResumeTask(entry.task))}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-sky-100 bg-sky-500/20 hover:bg-sky-500/30 border border-sky-400/30 cursor-pointer"
              >
                <Play className="w-2.5 h-2.5 fill-current" />
                {flags.isError
                  ? t("quickActions.actionRetry")
                  : t("quickActions.actionResume")}
              </button>
            )}
            {flags.isDone && caps.hasDiff && (
              <button
                type="button"
                onClick={() =>
                  runAndClose(() => onInspectTask(entry.task.id, "diff"))
                }
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-200 bg-indigo-500/18 hover:bg-indigo-500/30 border border-indigo-400/30 cursor-pointer"
              >
                <FileDiff className="w-3 h-3" />
                {t("quickActions.actionDiff")}
              </button>
            )}
            {caps.canRunVerify && (
              <button
                type="button"
                onClick={() =>
                  runAndClose(() => onRunTaskVerification(entry.task.id))
                }
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-amber-200 bg-amber-500/15 hover:bg-amber-500/25 border border-amber-400/30 cursor-pointer"
              >
                <RefreshCw className="w-3 h-3" />
                {t("quickActions.actionVerify")}
              </button>
            )}
            {caps.canOpenIde && (
              <button
                type="button"
                onClick={() =>
                  runAndClose(() =>
                    api.openInIde(entry.task.workdir).catch((err) => {
                      appStoreActions.pushToast({
                        type: "error",
                        text: String(err),
                      });
                    })
                  )
                }
                title={t("common.actions.openInIde")}
                className="p-1 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
              >
                <Code2 className="w-3.5 h-3.5" />
              </button>
            )}
            <button
              type="button"
              onClick={() =>
                runAndClose(() => onQuoteTaskToMaster(entry.task))
              }
              title={t("common.actions.quoteToMaster")}
              className="p-1 rounded-md text-slate-400 hover:text-indigo-200 hover:bg-tint-strong cursor-pointer"
            >
              <CornerDownLeft className="w-3.5 h-3.5" />
            </button>
          </>
        );
      }

      case "team": {
        const caps = resolveTeamCardCapabilities(entry.detail);
        return (
          <>
            {caps.canResume && (
              <button
                type="button"
                onClick={() =>
                  runAndClose(() => onResumeTeam(entry.detail.team.id))
                }
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-emerald-200 bg-emerald-500/18 hover:bg-emerald-500/30 border border-emerald-400/30 cursor-pointer"
              >
                <Play className="w-2.5 h-2.5 fill-current" />
                {t("quickActions.actionResume")}
              </button>
            )}
            {caps.hasTeamDiff && caps.primaryDiffTaskId && (
              <button
                type="button"
                onClick={() =>
                  runAndClose(() =>
                    onInspectTask(caps.primaryDiffTaskId!, "diff")
                  )
                }
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-200 bg-indigo-500/18 hover:bg-indigo-500/30 border border-indigo-400/30 cursor-pointer"
              >
                <FileDiff className="w-3 h-3" />
                {t("quickActions.actionDiff")}
              </button>
            )}
            {caps.primaryWorkdir && (
              <button
                type="button"
                onClick={() =>
                  runAndClose(() =>
                    api.openInIde(caps.primaryWorkdir!).catch((err) => {
                      appStoreActions.pushToast({
                        type: "error",
                        text: String(err),
                      });
                    })
                  )
                }
                title={t("common.actions.openInIde")}
                className="p-1 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
              >
                <Code2 className="w-3.5 h-3.5" />
              </button>
            )}
            <button
              type="button"
              onClick={() =>
                runAndClose(() => onQuoteTeamToMaster(entry.detail))
              }
              title={t("masterChat.inlineCard.quoteTeamTitle")}
              className="p-1 rounded-md text-slate-400 hover:text-indigo-200 hover:bg-tint-strong cursor-pointer"
            >
              <CornerDownLeft className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              onClick={() =>
                runAndClose(() => onOpenTeamBoard(entry.detail.team.id))
              }
              className="px-2 py-0.5 rounded-md text-[11px] text-violet-200 bg-violet-500/15 hover:bg-violet-500/25 border border-violet-400/25 cursor-pointer"
            >
              {t("quickActions.actionOpenTeam")}
            </button>
          </>
        );
      }

      case "project":
        return (
          <>
            <button
              type="button"
              onClick={() =>
                runAndClose(() =>
                  api.openInIde(entry.project.path).catch((err) => {
                    appStoreActions.pushToast({
                      type: "error",
                      text: String(err),
                    });
                  })
                )
              }
              title={t("topBar.projects.openIde")}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[11px] text-slate-300 hover:text-slate-100 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer"
            >
              <Code2 className="w-3 h-3" />
              {t("quickActions.actionOpenIde")}
            </button>
            <button
              type="button"
              onClick={() =>
                runAndClose(() =>
                  api.openInTerminal(entry.project.path).catch((err) => {
                    appStoreActions.pushToast({
                      type: "error",
                      text: String(err),
                    });
                  })
                )
              }
              title={t("topBar.projects.openTerminal")}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[11px] text-slate-300 hover:text-slate-100 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer"
            >
              <Terminal className="w-3 h-3" />
              {t("quickActions.actionOpenTerminal")}
            </button>
            <button
              type="button"
              onClick={() =>
                runAndClose(() => onConfigureProject(entry.project.id))
              }
              title={t("topBar.projects.configureProject")}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[11px] text-slate-300 hover:text-indigo-200 bg-tint hover:bg-tint-strong border border-line-subtle cursor-pointer"
            >
              <SlidersHorizontal className="w-3 h-3" />
              {t("quickActions.actionProjectSettings")}
            </button>
          </>
        );
    }
  };

  return (
    <div
      data-testid={`quick-action-row-${entry.id}`}
      data-qa-active={active ? "true" : undefined}
      onMouseEnter={onHover}
      onClick={(e) => {
        if (!disabled) onExecute(e.shiftKey);
      }}
      className={`flex items-center justify-between gap-3 px-2.5 py-2 rounded-xl transition-colors ${
        disabled ? "opacity-45 cursor-not-allowed" : "cursor-pointer"
      } ${
        active
          ? "bg-indigo-500/18 text-slate-100"
          : "hover:bg-tint text-slate-200"
      }`}
    >
      <div className="flex items-center gap-2.5 min-w-0 flex-1">
        {renderLeadingIcon(entry, compact)}
        <div className="min-w-0 flex-1">
          <div className="text-[12.5px] font-medium text-slate-100 truncate">
            {entry.title}
          </div>
          {entry.subtitle && (
            <div className="text-[11px] text-slate-400 truncate mt-0.5">
              {entry.subtitle}
            </div>
          )}
        </div>
      </div>

      <div
        className="flex items-center gap-1 shrink-0"
        onClick={(e) => e.stopPropagation()}
      >
        {renderInlineActions()}
      </div>
    </div>
  );
};
