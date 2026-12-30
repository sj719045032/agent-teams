import React, { useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  GitCommitHorizontal,
  Loader2,
  ShieldAlert,
  Sparkles,
  XCircle,
} from "lucide-react";
import type { TaskCiState } from "../types";
import { selectTaskCiState, useAppStore } from "../store/appStore";
import {
  isCiFailing,
  isCiPassing,
  isCiPending,
  isCiUnknown,
} from "../utils/status";
import { useI18n } from "../i18n";

export interface CiStatusBadgeProps {
  taskId: string;
  /** Optional explicit CI state override (defaults to `selectTaskCiState` from `appStore`). */
  ciStateOverride?: TaskCiState | null;
  compact?: boolean;
}

export function resolveCiBlockedLabel(
  reason: string | null | undefined,
  t: ReturnType<typeof useI18n>["t"]
): string | null {
  if (!reason) return null;
  switch (reason) {
    case "worktree_dirty":
      return t("ci.blockedDirty");
    case "shared_worktree":
      return t("ci.blockedShared");
    case "retry_budget_exhausted":
      return t("ci.blockedExhausted");
    case "supervised_mode":
      return t("ci.blockedSupervised");
    case "head_sha_mismatch":
      return t("ci.blockedHeadMismatch");
    case "team_not_resumable":
      return t("ci.blockedTeamNotResumable");
    case "log_fetch_degraded":
      return t("ci.blockedLogDegraded");
    case "already_healed_for_sha":
    case "not_failing":
      return null;
    default:
      return t("ci.blockedReadOnlyGeneric");
  }
}

export const CiStatusBadge: React.FC<CiStatusBadgeProps> = ({
  taskId,
  ciStateOverride,
  compact = false,
}) => {
  const { t } = useI18n();
  const storeCiState = useAppStore((s) =>
    selectTaskCiState(s.ciStatesByTask, taskId)
  );
  const ciState = ciStateOverride !== undefined ? ciStateOverride : storeCiState;
  const [summaryExpanded, setSummaryExpanded] = useState(false);

  if (!ciState) return null;
  const passing = isCiPassing(ciState);
  const pending = isCiPending(ciState);
  const failing = isCiFailing(ciState);
  const unknown = isCiUnknown(ciState);

  if (unknown && ciState.totalChecks <= 0) {
    return null;
  }

  const shortSha = ciState.headSha ? ciState.headSha.slice(0, 7) : "";
  const blockedNotice = resolveCiBlockedLabel(ciState.healBlockedReason, t);
  const healedForCurrentSha =
    failing &&
    ciState.healAttemptsForSha > 0 &&
    Boolean(ciState.headSha) &&
    ciState.lastHealedSha?.toLowerCase() === ciState.headSha.toLowerCase();

  const statusLabel = passing
    ? t("ci.passingBadge")
    : pending
    ? t("ci.pendingBadge")
    : failing
    ? t("ci.failingBadge")
    : t("ci.unknownBadge");

  const compactStyle = passing
    ? "bg-emerald-500/15 text-emerald-300 border-emerald-400/30"
    : pending
    ? "bg-amber-500/15 text-amber-200 border-amber-400/30"
    : failing
    ? "bg-rose-500/15 text-rose-300 border-rose-400/30"
    : "bg-tint text-slate-400 border-line-subtle";

  if (compact) {
    const countsText =
      ciState.totalChecks > 0
        ? `${ciState.passedChecks}/${ciState.totalChecks}`
        : "";
    const titleParts = [
      statusLabel,
      countsText
        ? t("ci.checksSummary", {
            passed: ciState.passedChecks,
            total: ciState.totalChecks,
          })
        : "",
      shortSha,
      blockedNotice ?? "",
    ].filter(Boolean);

    return (
      <span
        data-testid="ci-status-badge"
        data-ci-status={ciState.status}
        title={titleParts.join(" · ")}
        className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] font-medium border shrink-0 select-none ${compactStyle}`}
      >
        {passing && <CheckCircle2 className="w-3 h-3 shrink-0" />}
        {pending && <Loader2 className="w-3 h-3 shrink-0 animate-spin" />}
        {failing && <XCircle className="w-3 h-3 shrink-0" />}
        {unknown && <AlertTriangle className="w-3 h-3 shrink-0" />}
        <span>{statusLabel}</span>
        {countsText && (
          <span className="font-mono text-[10px] opacity-80 tabular-nums">
            {countsText}
          </span>
        )}
      </span>
    );
  }

  return (
    <div
      data-testid="ci-status-badge"
      data-ci-status={ciState.status}
      className={`rounded-xl border px-3 py-2 space-y-1.5 ${
        passing
          ? "bg-emerald-500/[0.06] border-emerald-400/25"
          : pending
          ? "bg-amber-500/[0.06] border-amber-400/25"
          : failing
          ? "bg-rose-500/[0.07] border-rose-400/30"
          : "bg-tint-subtle border-line-subtle"
      }`}
    >
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 min-w-0 flex-wrap">
          <span
            className={`inline-flex items-center gap-1 text-[12px] font-semibold ${
              passing
                ? "text-emerald-300"
                : pending
                ? "text-amber-200"
                : failing
                ? "text-rose-300"
                : "text-slate-300"
            }`}
          >
            {passing && <CheckCircle2 className="w-3.5 h-3.5 shrink-0" />}
            {pending && <Loader2 className="w-3.5 h-3.5 shrink-0 animate-spin" />}
            {failing && <XCircle className="w-3.5 h-3.5 shrink-0" />}
            {unknown && <AlertTriangle className="w-3.5 h-3.5 shrink-0" />}
            <span>{statusLabel}</span>
          </span>

          {ciState.totalChecks > 0 && (
            <span className="text-[11px] font-mono text-slate-400 tabular-nums">
              {t("ci.checksSummary", {
                passed: ciState.passedChecks,
                total: ciState.totalChecks,
              })}
            </span>
          )}

          {shortSha && (
            <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-tint border border-line-subtle text-[10.5px] font-mono text-slate-300">
              <GitCommitHorizontal className="w-3 h-3 text-slate-400" />
              <span>{shortSha}</span>
            </span>
          )}

          {blockedNotice && (
            <span
              data-testid="ci-heal-blocked-badge"
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-amber-500/15 border border-amber-400/30 text-[10.5px] text-amber-200"
            >
              <ShieldAlert className="w-3 h-3 shrink-0" />
              <span>{blockedNotice}</span>
            </span>
          )}

          {healedForCurrentSha && !blockedNotice && (
            <span
              data-testid="ci-heal-triggered-badge"
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-indigo-500/15 border border-indigo-400/30 text-[10.5px] text-indigo-200"
            >
              <Sparkles className="w-3 h-3 shrink-0" />
              <span>
                {t("ci.autoHealTriggered", {
                  attempts: ciState.healAttemptsForSha,
                })}
              </span>
            </span>
          )}
        </div>

        {failing && ciState.failureSummary.trim() && (
          <button
            type="button"
            aria-expanded={summaryExpanded}
            onClick={() => setSummaryExpanded((v) => !v)}
            className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] text-rose-200 hover:bg-rose-500/15 border border-rose-400/25 cursor-pointer transition-colors shrink-0"
          >
            {summaryExpanded ? (
              <ChevronDown className="w-3 h-3" />
            ) : (
              <ChevronRight className="w-3 h-3" />
            )}
            <span>
              {summaryExpanded ? t("ci.hideFailureLog") : t("ci.showFailureLog")}
            </span>
          </button>
        )}
      </div>

      {failing && ciState.failedCheckNames.length > 0 && (
        <p
          title={ciState.failedCheckNames.join(", ")}
          className="text-[11px] text-rose-200/85 truncate"
        >
          {t("ci.failedChecksLabel", {
            checks: ciState.failedCheckNames.join(", "),
          })}
        </p>
      )}

      {failing && summaryExpanded && ciState.failureSummary.trim() && (
        <pre
          data-testid="ci-failure-summary"
          className="rounded-lg bg-canvas border border-rose-500/25 p-2.5 text-[11px] leading-[1.5] font-mono text-rose-100 max-h-48 overflow-y-auto whitespace-pre-wrap break-all select-text"
        >
          {ciState.failureSummary}
        </pre>
      )}
    </div>
  );
};
