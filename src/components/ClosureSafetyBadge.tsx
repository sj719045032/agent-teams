import React from "react";
import {
  GitBranch,
  GitPullRequest,
  Layers,
  Link2,
  ShieldAlert,
  ShieldCheck,
} from "lucide-react";
import type {
  TaskArchivePreflight,
  TaskArchiveRiskReason,
  TeamDisbandPreflight,
  TeamDisbandRiskReason,
} from "../types";
import type { TranslateFn } from "../i18n/types";
import { useI18n } from "../i18n";
import {
  getTaskClosureDisplayBadge,
  getTeamClosureDisplayBadge,
  type ClosureDisplayBadge,
} from "../utils/closureSafety";

export function translateTaskRiskReason(
  reason: TaskArchiveRiskReason,
  t: TranslateFn
): string {
  switch (reason) {
    case "active_workflow":
      return t("archiveSafety.taskReasons.activeWorkflow");
    case "pending_continuation":
      return t("archiveSafety.taskReasons.pendingContinuation");
    case "waiting_input":
      return t("archiveSafety.taskReasons.waitingInput");
    case "standby":
      return t("archiveSafety.taskReasons.standby");
    case "running_or_queued":
      return t("archiveSafety.taskReasons.runningOrQueued");
    case "unmerged_worktree":
      return t("archiveSafety.taskReasons.unmergedWorktree");
    case "open_pr":
      return t("archiveSafety.taskReasons.openPr");
    case "unreviewed_changes":
      return t("archiveSafety.taskReasons.unreviewedChanges");
  }
}

export function formatTaskArchiveReasons(
  reasons: TaskArchiveRiskReason[],
  t: TranslateFn
): string {
  const unique = Array.from(new Set(reasons));
  return unique.map((r) => translateTaskRiskReason(r, t)).join(" · ");
}

export function translateTeamRiskReason(
  reason: TeamDisbandRiskReason,
  t: TranslateFn
): string {
  switch (reason) {
    case "active_workflow":
      return t("archiveSafety.teamReasons.activeWorkflow");
    case "pending_continuation":
      return t("archiveSafety.teamReasons.pendingContinuation");
    case "active_members":
      return t("archiveSafety.teamReasons.activeMembers");
    case "waiting_input_members":
      return t("archiveSafety.teamReasons.waitingInputMembers");
    case "standby_members":
      return t("archiveSafety.teamReasons.standbyMembers");
    case "unmerged_worktree":
      return t("archiveSafety.teamReasons.unmergedWorktree");
    case "open_pr":
      return t("archiveSafety.teamReasons.openPr");
    case "unreviewed_changes":
      return t("archiveSafety.teamReasons.unreviewedChanges");
  }
}

export function formatTeamDisbandReasons(
  reasons: TeamDisbandRiskReason[],
  t: TranslateFn
): string {
  const unique = Array.from(new Set(reasons));
  return unique.map((r) => translateTeamRiskReason(r, t)).join(" · ");
}

export function formatTaskArchiveButtonTitle(
  preflight: TaskArchivePreflight,
  t: TranslateFn
): string {
  if (
    preflight.closureStage === "closed" &&
    preflight.riskLevel === "safe" &&
    preflight.safeForBatchArchive
  ) {
    return t("archiveSafety.archiveBtnSafeTitle");
  }
  if (preflight.requiresConfirmation && preflight.reasons.length > 0) {
    return t("archiveSafety.archiveBtnRiskTitle", {
      reasons: formatTaskArchiveReasons(preflight.reasons, t),
    });
  }
  return t("topBar.tasks.archiveTitle");
}

const ClosureBadgeChip: React.FC<{
  badge: ClosureDisplayBadge;
  tooltip: string;
  compact?: boolean;
}> = ({ badge, tooltip, compact = false }) => {
  const { t } = useI18n();
  const label = t(`archiveSafety.badges.${badge.key}`);
  const toneClass =
    badge.tone === "emerald"
      ? "bg-emerald-500/12 text-emerald-300 border-emerald-400/30"
      : badge.tone === "violet"
      ? "bg-violet-500/15 text-violet-200 border-violet-400/30"
      : badge.tone === "sky"
      ? "bg-sky-500/15 text-sky-200 border-sky-400/30"
      : "bg-amber-500/15 text-amber-200 border-amber-400/35";

  const icon =
    badge.key === "safeToArchive" ? (
      <ShieldCheck className="w-2.5 h-2.5 shrink-0" />
    ) : badge.key === "activeWorkflow" ? (
      <Layers className="w-2.5 h-2.5 shrink-0" />
    ) : badge.key === "pendingContinuation" ? (
      <Link2 className="w-2.5 h-2.5 shrink-0" />
    ) : badge.key === "openPr" ? (
      <GitPullRequest className="w-2.5 h-2.5 shrink-0" />
    ) : badge.key === "unmergedWorktree" ? (
      <GitBranch className="w-2.5 h-2.5 shrink-0" />
    ) : (
      <ShieldAlert className="w-2.5 h-2.5 shrink-0" />
    );

  return (
    <span
      title={tooltip}
      data-testid={`closure-badge-${badge.key}`}
      className={`inline-flex items-center gap-1 rounded-full font-medium border shrink-0 select-none ${
        compact ? "px-1.5 py-0.2 text-[10px]" : "px-2 py-0.5 text-[10.5px]"
      } ${toneClass}`}
    >
      {icon}
      <span>{label}</span>
    </span>
  );
};

export const TaskClosureBadge: React.FC<{
  preflight: TaskArchivePreflight;
  compact?: boolean;
}> = ({ preflight, compact = true }) => {
  const { t } = useI18n();
  const badge = getTaskClosureDisplayBadge(preflight);
  if (!badge) return null;
  const tooltip =
    badge.key === "safeToArchive"
      ? t("archiveSafety.safeToArchiveTooltip")
      : formatTaskArchiveReasons(preflight.reasons, t);
  return <ClosureBadgeChip badge={badge} tooltip={tooltip} compact={compact} />;
};

export const TeamClosureBadge: React.FC<{
  preflight: TeamDisbandPreflight;
  compact?: boolean;
}> = ({ preflight, compact = true }) => {
  const { t } = useI18n();
  const badge = getTeamClosureDisplayBadge(preflight);
  if (!badge) return null;
  const tooltip = formatTeamDisbandReasons(preflight.reasons, t);
  return <ClosureBadgeChip badge={badge} tooltip={tooltip} compact={compact} />;
};
