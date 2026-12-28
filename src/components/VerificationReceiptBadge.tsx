import React, { useState } from "react";
import {
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  GitCommitHorizontal,
  Loader2,
  RefreshCw,
  ShieldCheck,
  XCircle,
} from "lucide-react";
import type { VerificationReceipt } from "../types";
import { api } from "../lib/api";
import {
  appStoreActions,
  selectLatestVerification,
  useAppStore,
} from "../store/appStore";
import { useI18n } from "../i18n";

export function formatVerificationDuration(durationMs: number): string {
  if (!Number.isFinite(durationMs) || durationMs < 0) return "0ms";
  if (durationMs < 1000) return `${Math.round(durationMs)}ms`;
  const secs = durationMs / 1000;
  if (secs < 60) return `${secs.toFixed(1)}s`;
  const mins = Math.floor(secs / 60);
  const remSecs = Math.round(secs % 60);
  return `${mins}m ${remSecs}s`;
}

export interface VerificationReceiptBadgeProps {
  taskId: string;
  /** Optional explicit receipt override (defaults to `selectLatestVerification` from `appStore`). */
  receiptOverride?: VerificationReceipt | null;
  compact?: boolean;
  onVerified?: (receipt: VerificationReceipt) => void;
}

export const VerificationReceiptBadge: React.FC<VerificationReceiptBadgeProps> =
  ({ taskId, receiptOverride, compact = false, onVerified }) => {
    const { t } = useI18n();
    const storeReceipt = useAppStore((s) =>
      selectLatestVerification(s.verificationsByTask, taskId)
    );
    const receipt =
      receiptOverride !== undefined ? receiptOverride : storeReceipt;

    const [running, setRunning] = useState(false);
    const [tailExpanded, setTailExpanded] = useState(false);

    const handleRunVerification = async () => {
      if (running) return;
      setRunning(true);
      try {
        const next = await api.runTaskVerification(taskId);
        appStoreActions.upsertVerificationReceipt(next);
        appStoreActions.pushToast({
          type: next.passed ? "success" : "error",
          text: next.passed
            ? t("verification.runSuccessToast")
            : t("verification.runFailedToast", { code: next.exitCode }),
        });
        onVerified?.(next);
      } catch (err) {
        appStoreActions.pushToast({ type: "error", text: String(err) });
      } finally {
        setRunning(false);
      }
    };

    const shortSha = receipt?.headCommitSha
      ? receipt.headCommitSha.slice(0, 7)
      : "";
    const hasTreeHash = Boolean(receipt?.worktreeTreeHash?.trim());

    if (compact) {
      return (
        <div
          data-testid="verification-receipt-badge"
          className="inline-flex items-center gap-1.5"
        >
          {receipt ? (
            <span
              title={`${receipt.command} · ${formatVerificationDuration(
                receipt.durationMs
              )}${shortSha ? ` · ${shortSha}` : ""}`}
              className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] font-medium border ${
                receipt.passed
                  ? "bg-emerald-500/15 text-emerald-300 border-emerald-400/30"
                  : "bg-rose-500/15 text-rose-300 border-rose-400/30"
              }`}
            >
              {receipt.passed ? (
                <CheckCircle2 className="w-3 h-3 shrink-0" />
              ) : (
                <XCircle className="w-3 h-3 shrink-0" />
              )}
              <span>
                {receipt.passed
                  ? t("verification.passedBadge")
                  : t("verification.failedBadge")}
              </span>
              <span className="font-mono text-[10px] opacity-80 tabular-nums">
                {formatVerificationDuration(receipt.durationMs)}
              </span>
            </span>
          ) : (
            <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-tint text-slate-400 border border-line-subtle text-[10.5px]">
              <ShieldCheck className="w-3 h-3 opacity-65" />
              <span>{t("verification.notVerifiedBadge")}</span>
            </span>
          )}
        </div>
      );
    }

    return (
      <div
        data-testid="verification-receipt-badge"
        className={`rounded-xl border px-3 py-2 space-y-2 ${
          receipt
            ? receipt.passed
              ? "bg-emerald-500/[0.06] border-emerald-400/25"
              : "bg-rose-500/[0.07] border-rose-400/30"
            : "bg-tint-subtle border-line-subtle"
        }`}
      >
        <div className="flex items-center justify-between gap-2 flex-wrap">
          <div className="flex items-center gap-2 min-w-0 flex-wrap">
            {running ? (
              <span className="inline-flex items-center gap-1.5 text-[12px] font-medium text-indigo-200">
                <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-400" />
                <span>{t("verification.runningBadge")}</span>
              </span>
            ) : receipt ? (
              <>
                <span
                  className={`inline-flex items-center gap-1 text-[12px] font-semibold ${
                    receipt.passed ? "text-emerald-300" : "text-rose-300"
                  }`}
                >
                  {receipt.passed ? (
                    <CheckCircle2 className="w-3.5 h-3.5 shrink-0" />
                  ) : (
                    <XCircle className="w-3.5 h-3.5 shrink-0" />
                  )}
                  <span>
                    {receipt.passed
                      ? t("verification.passedBadge")
                      : t("verification.failedBadge")}
                  </span>
                </span>
                <span className="text-[11px] font-mono text-slate-400 tabular-nums">
                  {formatVerificationDuration(receipt.durationMs)}
                </span>
                {!receipt.passed && (
                  <span className="px-1.5 py-0.2 rounded bg-rose-500/15 text-rose-200 text-[10.5px] font-mono">
                    {t("verification.exitCodeLabel", {
                      code: receipt.exitCode,
                    })}
                  </span>
                )}
                {shortSha && (
                  <span
                    title={
                      hasTreeHash
                        ? `${t("verification.hashMatchedHint")} (${receipt.worktreeTreeHash.slice(0, 10)})`
                        : receipt.headCommitSha
                    }
                    className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-tint border border-line-subtle text-[10.5px] font-mono text-slate-300"
                  >
                    <GitCommitHorizontal className="w-3 h-3 text-slate-400" />
                    <span>{shortSha}</span>
                    {hasTreeHash && receipt.passed && (
                      <span className="text-emerald-300 font-sans">
                        · {t("verification.hashMatchedHint")}
                      </span>
                    )}
                  </span>
                )}
              </>
            ) : (
              <span className="inline-flex items-center gap-1.5 text-[12px] text-slate-400">
                <ShieldCheck className="w-3.5 h-3.5 text-slate-500" />
                <span>{t("verification.notVerifiedBadge")}</span>
              </span>
            )}
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            {receipt && !receipt.passed && receipt.outputTail.trim() && (
              <button
                type="button"
                onClick={() => setTailExpanded((v) => !v)}
                className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] text-rose-200 hover:bg-rose-500/15 border border-rose-400/25 cursor-pointer transition-colors"
              >
                {tailExpanded ? (
                  <ChevronDown className="w-3 h-3" />
                ) : (
                  <ChevronRight className="w-3 h-3" />
                )}
                <span>
                  {tailExpanded
                    ? t("verification.hideFailureLog")
                    : t("verification.showFailureLog")}
                </span>
              </button>
            )}

            <button
              type="button"
              disabled={running}
              onClick={() => void handleRunVerification()}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line disabled:opacity-45 cursor-pointer transition-colors"
            >
              <RefreshCw
                className={`w-3 h-3 ${running ? "animate-spin" : ""}`}
              />
              <span>
                {receipt
                  ? t("verification.reverifyBtn")
                  : t("verification.verifyNowBtn")}
              </span>
            </button>
          </div>
        </div>

        {receipt && !receipt.passed && tailExpanded && receipt.outputTail.trim() && (
          <pre
            data-testid="verification-failure-tail"
            className="rounded-lg bg-canvas border border-rose-500/25 p-2.5 text-[11px] leading-[1.5] font-mono text-rose-100 max-h-48 overflow-y-auto whitespace-pre-wrap break-all select-text"
          >
            {receipt.outputTail}
          </pre>
        )}
      </div>
    );
  };
