import React, { useState } from "react";
import {
  Check,
  FilePenLine,
  KeyRound,
  Loader2,
  ShieldAlert,
  ShieldCheck,
  Terminal,
  Wrench,
  X,
} from "lucide-react";
import type { ApprovalDecisionAction, PendingApproval } from "../types";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { ProviderBadge } from "./ProviderBadge";
import { useI18n } from "../i18n";

interface ApprovalBannerProps {
  approvals: PendingApproval[];
  onResolve: (
    approvalId: string,
    decision: ApprovalDecisionAction,
    reason?: string
  ) => Promise<void>;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
}

export const ApprovalBanner: React.FC<ApprovalBannerProps> = React.memo(
  ({ approvals, onResolve, onInspectTask }) => {
    const { t } = useI18n();
    const [submittingId, setSubmittingId] = useState<string | null>(null);

    if (approvals.length === 0) return null;

    const current = approvals[0];
    const remaining = approvals.length - 1;
    const isBusy = submittingId === current.approvalId;

    const handleAction = async (decision: ApprovalDecisionAction) => {
      if (isBusy) return;
      setSubmittingId(current.approvalId);
      try {
        await onResolve(current.approvalId, decision);
      } finally {
        setSubmittingId((prev) => (prev === current.approvalId ? null : prev));
      }
    };

    const kindMeta = (() => {
      switch (current.kind) {
        case "command":
          return {
            label: t("approval.kindCommand"),
            icon: <Terminal className="w-3 h-3 text-amber-300" />,
          };
        case "file_edit":
          return {
            label: t("approval.kindFileEdit"),
            icon: <FilePenLine className="w-3 h-3 text-sky-300" />,
          };
        case "permissions":
          return {
            label: t("approval.kindPermissions"),
            icon: <KeyRound className="w-3 h-3 text-violet-300" />,
          };
        default:
          return {
            label: t("approval.kindTool"),
            icon: <Wrench className="w-3 h-3 text-indigo-300" />,
          };
      }
    })();

    const detailText = (current.detail || current.title || "").trim();

    return (
      <div className="px-4 pt-2 pb-0 bg-[#0a0d14] shrink-0">
        <div className="max-w-[880px] mx-auto w-full">
          <div className="rounded-xl border border-amber-400/35 bg-[#15131c] shadow-[0_10px_30px_rgba(0,0,0,0.45)] overflow-hidden">
            {/* Header row */}
            <div className="px-3 py-2 border-b border-amber-400/15 bg-amber-500/[0.08] flex items-center justify-between gap-2 flex-wrap">
              <div className="flex items-center gap-2 min-w-0 flex-1">
                <ShieldAlert className="w-4 h-4 text-amber-400 shrink-0" />
                <span className="text-[12px] font-semibold text-amber-200 shrink-0">
                  {t("approval.bannerTitle")}
                </span>
                {remaining > 0 && (
                  <span className="px-1.5 py-0.2 rounded-full text-[10.5px] font-medium bg-amber-400/20 text-amber-200 border border-amber-400/30 shrink-0">
                    {t("approval.queueCount", { count: remaining })}
                  </span>
                )}
                <span className="text-[11px] font-medium px-1.5 py-0.2 rounded bg-indigo-500/20 text-indigo-200 shrink-0">
                  {current.projectName}
                </span>
                <ProviderBadge provider={current.provider} />
                <button
                  type="button"
                  onClick={() => onInspectTask(current.taskId, "timeline")}
                  title={t("approval.inspectTask")}
                  className="text-[12px] text-slate-200 hover:text-indigo-200 hover:underline truncate text-left cursor-pointer"
                >
                  {current.taskTitle}
                </button>
              </div>

              <div className="flex items-center gap-1.5 shrink-0">
                <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-white/[0.06] border border-white/[0.08] text-[10.5px] text-slate-300">
                  {kindMeta.icon}
                  <span>{kindMeta.label}</span>
                </span>
                {current.toolName && (
                  <span className="px-1.5 py-0.5 rounded bg-white/[0.04] font-mono text-[10.5px] text-slate-400">
                    {current.toolName}
                  </span>
                )}
              </div>
            </div>

            {/* Detail preview + Actions */}
            <div className="px-3 py-2.5 flex flex-col gap-2">
              {detailText && (
                <pre className="rounded-lg bg-[#090c13] border border-white/[0.07] px-2.5 py-2 text-[11.5px] leading-[1.5] font-mono text-slate-200 max-h-24 overflow-y-auto whitespace-pre-wrap break-all select-text">
                  {detailText}
                </pre>
              )}

              <div className="flex items-center justify-end gap-2 flex-wrap">
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => void handleAction("deny")}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-rose-200 bg-rose-500/15 hover:bg-rose-500/25 border border-rose-400/30 transition-colors cursor-pointer disabled:opacity-45"
                >
                  <X className="w-3.5 h-3.5" />
                  <span>{t("approval.deny")}</span>
                </button>

                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => void handleAction("allow_task")}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-indigo-100 bg-indigo-500/20 hover:bg-indigo-500/30 border border-indigo-400/35 transition-colors cursor-pointer disabled:opacity-45"
                >
                  <ShieldCheck className="w-3.5 h-3.5" />
                  <span>{t("approval.allowTask")}</span>
                </button>

                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => void handleAction("allow_once")}
                  className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-semibold text-emerald-100 bg-emerald-500/25 hover:bg-emerald-500/35 border border-emerald-400/40 transition-colors cursor-pointer disabled:opacity-45"
                >
                  {isBusy ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  ) : (
                    <Check className="w-3.5 h-3.5" />
                  )}
                  <span>{t("approval.allowOnce")}</span>
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    );
  }
);
