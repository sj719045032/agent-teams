import React, { useRef, useState } from "react";
import type { TaskArchivePreflight, TeamDisbandPreflight } from "../types";
import { api } from "../lib/api";
import { useI18n } from "../i18n";
import { appStore, type AppStore } from "../store/appStore";
import { computeTaskArchiveFingerprint } from "../utils/closureSafety";
import {
  ConfirmPopover,
  type ConfirmPopoverAnchorRect,
} from "./ConfirmPopover";
import {
  formatTaskArchiveReasons,
  formatTeamDisbandReasons,
} from "./ClosureSafetyBadge";

/**
 * Queries live backend archive preflight on click and syncs the result into `store`
 * ONLY when:
 * 1. The backend fetch actually succeeded (never caching local fallback on IPC error), and
 * 2. The task's archive fingerprint did not mutate while the fetch was in flight.
 */
export async function resolveAndSyncTaskArchivePreflight(
  fallbackPreflight: TaskArchivePreflight,
  fetcher: (taskId: string) => Promise<TaskArchivePreflight> = api.preflightArchiveTask,
  store: AppStore = appStore
): Promise<TaskArchivePreflight> {
  const beforeTask = store
    .getState()
    .tasks.find((item) => item.id === fallbackPreflight.taskId);
  const beforeFingerprint = beforeTask
    ? computeTaskArchiveFingerprint(beforeTask)
    : null;

  let resolved: TaskArchivePreflight;
  let fetchedSuccessfully = false;
  try {
    resolved = await fetcher(fallbackPreflight.taskId);
    fetchedSuccessfully = true;
  } catch {
    resolved = fallbackPreflight;
  }

  if (fetchedSuccessfully && beforeFingerprint !== null) {
    const afterTask = store
      .getState()
      .tasks.find((item) => item.id === resolved.taskId);
    if (
      afterTask &&
      computeTaskArchiveFingerprint(afterTask) === beforeFingerprint
    ) {
      store.upsertTaskArchivePreflights([
        {
          preflight: resolved,
          fingerprint: beforeFingerprint,
        },
      ]);
    }
  }

  return resolved;
}

interface TaskArchiveActionProps {
  preflight: TaskArchivePreflight;
  onConfirmArchive: (force: boolean) => void | boolean | Promise<boolean | void>;
  /** Optional override for live backend preflight (defaults to `api.preflightArchiveTask`). */
  resolvePreflight?: (taskId: string) => Promise<TaskArchivePreflight>;
  children: React.ReactElement<{ onClick?: (e: React.MouseEvent) => void }>;
}

/**
 * Single shared preflight-aware task archive trigger (`AGENTS.md §1.9`).
 *
 * Queries live backend preflight (`preflight_archive_task`) on click so backend-only
 * signals (dirty worktrees on disk with stale cached diff counts, or cross-session
 * pending continuations) always open the high-risk confirmation popover instead of
 * deadlocking on a blocked toast.
 */
export const TaskArchiveAction: React.FC<TaskArchiveActionProps> = ({
  preflight,
  onConfirmArchive,
  resolvePreflight,
  children,
}) => {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [anchorRect, setAnchorRect] = useState<ConfirmPopoverAnchorRect | null>(
    null
  );
  const [livePreflight, setLivePreflight] =
    useState<TaskArchivePreflight | null>(null);
  const checkingRef = useRef(false);

  const effectivePreflight =
    livePreflight && livePreflight.taskId === preflight.taskId
      ? livePreflight
      : preflight;

  const handleTriggerClick = async (e: React.MouseEvent) => {
    e.stopPropagation();
    if (open) {
      setOpen(false);
      return;
    }
    if (checkingRef.current) return;
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const capturedRect: ConfirmPopoverAnchorRect = {
      top: rect.top,
      bottom: rect.bottom,
      right: rect.right,
    };
    checkingRef.current = true;
    try {
      const resolved = await resolveAndSyncTaskArchivePreflight(
        preflight,
        resolvePreflight ?? api.preflightArchiveTask
      );
      setLivePreflight(resolved);
      if (!resolved.requiresConfirmation) {
        await onConfirmArchive(false);
        return;
      }
      setAnchorRect(capturedRect);
      setOpen(true);
    } finally {
      checkingRef.current = false;
    }
  };

  const reasonsText = formatTaskArchiveReasons(effectivePreflight.reasons, t);
  const title =
    effectivePreflight.riskLevel === "protected"
      ? t("archiveSafety.singleTaskConfirmTitleProtected")
      : t("archiveSafety.singleTaskConfirmTitleHighRisk");
  const description = t("archiveSafety.singleTaskConfirmDesc", {
    reasons: reasonsText,
  });

  return (
    <ConfirmPopover
      open={open}
      anchorRect={anchorRect}
      onOpenChange={setOpen}
      title={title}
      description={description}
      okText={t("archiveSafety.singleTaskConfirmOk")}
      cancelText={t("common.actions.cancel")}
      danger={effectivePreflight.riskLevel === "protected"}
      onConfirm={async () => {
        await onConfirmArchive(true);
      }}
    >
      {React.cloneElement(children, {
        onClick: (e: React.MouseEvent) => {
          void handleTriggerClick(e);
        },
      })}
    </ConfirmPopover>
  );
};

interface TeamDisbandActionProps {
  preflight: TeamDisbandPreflight;
  onConfirmDisband: (force: boolean) => void | boolean | Promise<boolean | void>;
  /** Optional override for live backend preflight (defaults to `api.preflightDisbandTeam`). */
  resolvePreflight?: (teamId: string) => Promise<TeamDisbandPreflight>;
  children: React.ReactElement<{ onClick?: (e: React.MouseEvent) => void }>;
}

/** Tracks team IDs with an in-flight disband call to prevent re-entrant double submits. */
const inFlightDisbandingTeamIds = new Set<string>();

/**
 * Pure helper to determine whether a freshly resolved backend team preflight represents
 * equal or higher risk than the local snapshot and should upgrade the open popover.
 */
export function mergeTeamDisbandPreflight(
  local: TeamDisbandPreflight,
  remote: TeamDisbandPreflight
): TeamDisbandPreflight {
  if (remote.teamId !== local.teamId) return local;
  return remote;
}

/**
 * Single shared preflight-aware team disband confirmation trigger (`AGENTS.md §1.9`).
 *
 * Opens `ConfirmPopover` immediately (0ms) with the local `preflight` snapshot while
 * asynchronously refreshing `preflight_disband_team` in the background; if the backend
 * detects disk-level unmerged worktrees or cross-session continuations, the open popover
 * dynamically upgrades its warning text and danger styling without blocking the click.
 */
export const TeamDisbandAction: React.FC<TeamDisbandActionProps> = ({
  preflight,
  onConfirmDisband,
  resolvePreflight,
  children,
}) => {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [anchorRect, setAnchorRect] = useState<ConfirmPopoverAnchorRect | null>(
    null
  );
  const [livePreflight, setLivePreflight] =
    useState<TeamDisbandPreflight | null>(null);
  const [checkingPreflight, setCheckingPreflight] = useState(false);
  const preflightSeqRef = useRef(0);

  const effectivePreflight =
    livePreflight && livePreflight.teamId === preflight.teamId
      ? livePreflight
      : preflight;

  const handleOpenChange = (nextOpen: boolean) => {
    setOpen(nextOpen);
    if (!nextOpen) {
      preflightSeqRef.current += 1;
      setCheckingPreflight(false);
    }
  };

  const handleTriggerClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (inFlightDisbandingTeamIds.has(preflight.teamId)) {
      return;
    }
    if (open) {
      handleOpenChange(false);
      return;
    }
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const capturedRect: ConfirmPopoverAnchorRect = {
      top: rect.top,
      bottom: rect.bottom,
      right: rect.right,
    };

    // Open immediately (0ms) with local preflight snapshot; refresh live backend preflight async.
    setAnchorRect(capturedRect);
    setLivePreflight(null);
    setOpen(true);
    setCheckingPreflight(true);

    const seq = ++preflightSeqRef.current;
    const fetcher = resolvePreflight ?? api.preflightDisbandTeam;
    void fetcher(preflight.teamId)
      .then((resolved) => {
        if (seq !== preflightSeqRef.current) return;
        setLivePreflight(mergeTeamDisbandPreflight(preflight, resolved));
      })
      .catch(() => {
        // Keep local preflight snapshot on transient IPC failure.
      })
      .finally(() => {
        if (seq === preflightSeqRef.current) {
          setCheckingPreflight(false);
        }
      });
  };

  const isHighRisk = effectivePreflight.requiresHighRiskConfirmation;

  let description: string;
  if (isHighRisk) {
    const reasonsText = formatTeamDisbandReasons(effectivePreflight.reasons, t);
    const memberHints = effectivePreflight.affectedMembers
      .slice(0, 3)
      .map((m) =>
        m.branchName ? `@${m.memberName} (${m.branchName})` : `@${m.memberName}`
      )
      .join(", ");
    const combined = memberHints
      ? `${reasonsText} (${memberHints})`
      : reasonsText;
    description = t("archiveSafety.singleTeamConfirmDesc", {
      reasons: combined,
    });
  } else {
    description = checkingPreflight
      ? `${t("team.disbandConfirmDesc")} (${t("archiveSafety.singleTeamCheckingHint")})`
      : t("team.disbandConfirmDesc");
  }

  return (
    <ConfirmPopover
      open={open}
      anchorRect={anchorRect}
      onOpenChange={handleOpenChange}
      title={
        isHighRisk
          ? t("archiveSafety.singleTeamConfirmTitleHighRisk")
          : t("team.disbandConfirmTitle")
      }
      description={description}
      okText={
        isHighRisk
          ? t("archiveSafety.singleTeamConfirmOk")
          : t("team.disband")
      }
      cancelText={t("common.actions.cancel")}
      danger={isHighRisk}
      onConfirm={async () => {
        if (inFlightDisbandingTeamIds.has(preflight.teamId)) {
          return;
        }
        inFlightDisbandingTeamIds.add(preflight.teamId);
        try {
          await onConfirmDisband(isHighRisk);
        } finally {
          inFlightDisbandingTeamIds.delete(preflight.teamId);
        }
      }}
    >
      {React.cloneElement(children, {
        onClick: (e: React.MouseEvent) => {
          handleTriggerClick(e);
        },
      })}
    </ConfirmPopover>
  );
};
