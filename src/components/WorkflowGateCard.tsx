import React, { useMemo, useState } from "react";
import {
  Check,
  CheckCircle2,
  Edit3,
  FileCheck2,
  Loader2,
  ShieldAlert,
  Terminal,
  X,
  XCircle,
} from "lucide-react";
import type { ApprovalDecisionAction, PendingApproval } from "../types";
import { useI18n } from "../i18n";
import { WorkflowStepStatus, isWorkflowStepFailed } from "../utils/status";

export interface ParsedGateMetadata {
  title: string | null;
  targetVersion: string | null;
  summary: string | null;
  irreversible: boolean;
  prepareSteps: Array<{ name: string; status: string; summary?: string }>;
  verificationReceipts: Array<{
    command: string;
    passed: boolean;
    durationMs?: number;
    headCommitSha?: string;
  }>;
  dryRunArtifacts: string[];
  commitCommand: string | null;
  editableParams: Record<string, unknown>;
}

export function extractGateMetadata(
  approval: PendingApproval
): ParsedGateMetadata {
  const raw = (approval.gateMetadata ?? {}) as Record<string, unknown>;

  const asString = (v: unknown): string | null =>
    typeof v === "string" && v.trim() ? v.trim() : null;

  const title =
    asString(raw.runbookName) ??
    asString(raw.workflowTitle) ??
    asString(raw.title) ??
    asString(raw.stepName) ??
    asString(approval.title);

  const targetVersion =
    asString(raw.targetVersion) ?? asString(raw.version) ?? null;

  const summary =
    asString(raw.summary) ??
    asString(raw.description) ??
    asString(approval.detail);

  const irreversible =
    typeof raw.irreversible === "boolean" ? raw.irreversible : true;

  const prepareSteps: ParsedGateMetadata["prepareSteps"] = [];
  if (Array.isArray(raw.prepareSteps)) {
    for (const item of raw.prepareSteps) {
      if (typeof item === "string") {
        prepareSteps.push({ name: item, status: WorkflowStepStatus.Passed });
      } else if (item && typeof item === "object") {
        const rec = item as Record<string, unknown>;
        const name = asString(rec.name) ?? asString(rec.command) ?? "";
        if (name) {
          prepareSteps.push({
            name,
            status:
              asString(rec.status) ??
              (rec.passed === false
                ? WorkflowStepStatus.Failed
                : WorkflowStepStatus.Passed),
            summary: asString(rec.summary) ?? undefined,
          });
        }
      }
    }
  }

  const verificationReceipts: ParsedGateMetadata["verificationReceipts"] = [];
  const rawReceipts = Array.isArray(raw.verificationReceipts)
    ? raw.verificationReceipts
    : raw.verificationReceipt && typeof raw.verificationReceipt === "object"
    ? [raw.verificationReceipt]
    : [];
  for (const item of rawReceipts) {
    if (item && typeof item === "object") {
      const rec = item as Record<string, unknown>;
      verificationReceipts.push({
        command: asString(rec.command) ?? "",
        passed: Boolean(rec.passed),
        durationMs:
          typeof rec.durationMs === "number" ? rec.durationMs : undefined,
        headCommitSha: asString(rec.headCommitSha) ?? undefined,
      });
    }
  }

  const dryRunArtifacts: string[] = [];
  const rawArtifacts = Array.isArray(raw.dryRunArtifacts)
    ? raw.dryRunArtifacts
    : Array.isArray(raw.artifacts)
    ? raw.artifacts
    : [];
  for (const item of rawArtifacts) {
    if (typeof item === "string" && item.trim()) {
      dryRunArtifacts.push(item.trim());
    } else if (item && typeof item === "object") {
      const rec = item as Record<string, unknown>;
      const label = asString(rec.path) ?? asString(rec.name);
      if (label) dryRunArtifacts.push(label);
    }
  }

  const commitCommand =
    asString(raw.commitCommand) ?? asString(raw.command) ?? null;

  const editableParams: Record<string, unknown> =
    raw.params && typeof raw.params === "object" && !Array.isArray(raw.params)
      ? { ...(raw.params as Record<string, unknown>) }
      : targetVersion
      ? { version: targetVersion }
      : {};

  return {
    title,
    targetVersion,
    summary,
    irreversible,
    prepareSteps,
    verificationReceipts,
    dryRunArtifacts,
    commitCommand,
    editableParams,
  };
}

export function parseGateOverridesJson(
  rawText: string
): { ok: true; value: Record<string, unknown> } | { ok: false } {
  const trimmed = rawText.trim();
  if (!trimmed) return { ok: true, value: {} };
  try {
    const parsed = JSON.parse(trimmed);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return { ok: true, value: parsed as Record<string, unknown> };
    }
    return { ok: false };
  } catch {
    return { ok: false };
  }
}

export interface WorkflowGateCardProps {
  approval: PendingApproval;
  isBusy: boolean;
  onDecide: (
    decision: ApprovalDecisionAction,
    overrides?: Record<string, unknown>
  ) => Promise<void>;
}

/**
 * Structured 3-state checkpoint card (`Approve & Continue` / `Edit Parameters & Continue` / `Stop Here`)
 * rendered inside `ApprovalBanner` when `interactionType === "workflow_gate"`.
 */
export const WorkflowGateCard: React.FC<WorkflowGateCardProps> = ({
  approval,
  isBusy,
  onDecide,
}) => {
  const { t } = useI18n();
  const meta = useMemo(() => extractGateMetadata(approval), [approval]);
  const [editing, setEditing] = useState(false);
  const [overridesText, setOverridesText] = useState(() =>
    Object.keys(meta.editableParams).length > 0
      ? JSON.stringify(meta.editableParams, null, 2)
      : "{}"
  );
  const [jsonError, setJsonError] = useState(false);

  const handleSubmitEdited = () => {
    const parsed = parseGateOverridesJson(overridesText);
    if (!parsed.ok) {
      setJsonError(true);
      return;
    }
    setJsonError(false);
    void onDecide("edit", parsed.value);
  };

  return (
    <div
      data-testid="workflow-gate-card"
      className="px-3 py-2.5 flex flex-col gap-2.5"
    >
      {/* Irreversible warning & Target Version / Summary */}
      <div className="flex items-center gap-2 flex-wrap">
        {meta.irreversible && (
          <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-rose-500/15 border border-rose-400/30 text-[10.5px] font-medium text-rose-200">
            <ShieldAlert className="w-3 h-3 text-rose-300 shrink-0" />
            <span>{t("approval.gateIrreversibleBadge")}</span>
          </span>
        )}
        {meta.targetVersion && (
          <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-violet-500/18 border border-violet-400/30 text-[11px] font-mono text-violet-100">
            <span className="font-sans text-violet-300/80">
              {t("approval.gateTargetVersionLabel")}:
            </span>
            <span>{meta.targetVersion}</span>
          </span>
        )}
      </div>

      {meta.summary && (
        <div className="rounded-lg bg-canvas border border-line-subtle px-3 py-2 space-y-0.5">
          <div className="text-[10.5px] font-medium text-slate-400">
            {t("approval.gateSummaryLabel")}
          </div>
          <p className="text-[12px] text-slate-200 leading-relaxed whitespace-pre-wrap">
            {meta.summary}
          </p>
        </div>
      )}

      {/* Prepare Steps & Verification Receipts */}
      {(meta.prepareSteps.length > 0 || meta.verificationReceipts.length > 0) && (
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
          {meta.prepareSteps.length > 0 && (
            <div className="rounded-lg bg-canvas border border-line-subtle px-2.5 py-2 space-y-1">
              <div className="text-[10.5px] font-medium text-slate-400">
                {t("approval.gatePrepareStepsLabel")}
              </div>
              <ul className="space-y-1">
                {meta.prepareSteps.map((step, i) => {
                  const failed = isWorkflowStepFailed(step);
                  return (
                    <li
                      key={`${step.name}-${i}`}
                      className="flex items-center gap-1.5 text-[11.5px] text-slate-200"
                    >
                      {failed ? (
                        <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
                      ) : (
                        <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                      )}
                      <span className="truncate">{step.name}</span>
                    </li>
                  );
                })}
              </ul>
            </div>
          )}

          {meta.verificationReceipts.length > 0 && (
            <div className="rounded-lg bg-canvas border border-line-subtle px-2.5 py-2 space-y-1">
              <div className="text-[10.5px] font-medium text-slate-400">
                {t("approval.gateVerificationReceiptsLabel")}
              </div>
              <ul className="space-y-1">
                {meta.verificationReceipts.map((rcpt, i) => (
                  <li
                    key={`${rcpt.command}-${i}`}
                    className="flex items-center gap-1.5 text-[11.5px] text-slate-200"
                  >
                    {rcpt.passed ? (
                      <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                    ) : (
                      <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
                    )}
                    <span className="font-mono text-[11px] truncate flex-1">
                      {rcpt.command || t("verification.passedBadge")}
                    </span>
                    {rcpt.headCommitSha && (
                      <span className="font-mono text-[10px] text-slate-500 shrink-0">
                        {rcpt.headCommitSha.slice(0, 7)}
                      </span>
                    )}
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      )}

      {/* Dry-run Artifacts */}
      {meta.dryRunArtifacts.length > 0 && (
        <div className="rounded-lg bg-canvas border border-line-subtle px-2.5 py-2 space-y-1">
          <div className="flex items-center gap-1 text-[10.5px] font-medium text-slate-400">
            <FileCheck2 className="w-3 h-3 text-sky-400" />
            <span>{t("approval.gateDryRunArtifactsLabel")}</span>
          </div>
          <div className="flex flex-wrap gap-1.5">
            {meta.dryRunArtifacts.map((artifact, idx) => (
              <span
                key={`${artifact}-${idx}`}
                className="px-2 py-0.5 rounded bg-tint border border-line-subtle font-mono text-[11px] text-slate-300"
              >
                {artifact}
              </span>
            ))}
          </div>
        </div>
      )}

      {/* Exact Irreversible Commit Command */}
      {meta.commitCommand && (
        <div className="rounded-lg bg-canvas border border-amber-400/30 px-2.5 py-2 space-y-1">
          <div className="flex items-center gap-1 text-[10.5px] font-medium text-amber-300">
            <Terminal className="w-3 h-3 shrink-0" />
            <span>{t("approval.gateCommitCommandLabel")}</span>
          </div>
          <pre className="text-[11.5px] font-mono text-amber-100 whitespace-pre-wrap break-all select-text">
            {meta.commitCommand}
          </pre>
        </div>
      )}

      {/* Editable Parameter Overrides Input (when Edit mode is active) */}
      {editing && (
        <div className="rounded-lg bg-canvas border border-indigo-400/35 px-3 py-2 space-y-1.5">
          <label className="text-[11px] font-medium text-indigo-200 block">
            {t("approval.gateEditParamsTitle")}
          </label>
          <textarea
            rows={3}
            disabled={isBusy}
            value={overridesText}
            onChange={(e) => {
              setOverridesText(e.target.value);
              if (jsonError) setJsonError(false);
            }}
            placeholder={t("approval.gateEditParamsPlaceholder")}
            className="w-full rounded-lg bg-field border border-line focus:border-indigo-400/60 px-2.5 py-1.5 text-[11.5px] font-mono text-slate-100 placeholder:text-slate-500 focus:outline-none"
          />
          {jsonError && (
            <p className="text-[11px] text-rose-300">
              {t("approval.gateEditInvalidJson")}
            </p>
          )}
        </div>
      )}

      {/* 3-State Action Buttons */}
      <div className="flex items-center justify-end gap-2 flex-wrap pt-0.5">
        <button
          type="button"
          disabled={isBusy}
          onClick={() => void onDecide("cancel")}
          className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-rose-200 bg-rose-500/15 hover:bg-rose-500/25 border border-rose-400/30 transition-colors cursor-pointer disabled:opacity-45"
        >
          <X className="w-3.5 h-3.5" />
          <span>{t("approval.gateCancelStop")}</span>
        </button>

        {editing ? (
          <>
            <button
              type="button"
              disabled={isBusy}
              onClick={() => setEditing(false)}
              className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-slate-300 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer disabled:opacity-45"
            >
              <span>{t("approval.gateBackToSummary")}</span>
            </button>
            <button
              type="button"
              disabled={isBusy}
              onClick={handleSubmitEdited}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-semibold text-white bg-indigo-500 hover:bg-indigo-400 border border-indigo-400/50 transition-colors cursor-pointer disabled:opacity-45"
            >
              {isBusy ? (
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
              ) : (
                <Check className="w-3.5 h-3.5" />
              )}
              <span>{t("approval.gateSubmitEdited")}</span>
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              disabled={isBusy}
              onClick={() => setEditing(true)}
              className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-indigo-100 bg-indigo-500/20 hover:bg-indigo-500/32 border border-indigo-400/35 transition-colors cursor-pointer disabled:opacity-45"
            >
              <Edit3 className="w-3.5 h-3.5" />
              <span>{t("approval.gateEditContinue")}</span>
            </button>

            <button
              type="button"
              disabled={isBusy}
              onClick={() => void onDecide("approve")}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-semibold text-emerald-100 bg-emerald-500/25 hover:bg-emerald-500/35 border border-emerald-400/45 transition-colors cursor-pointer disabled:opacity-45"
            >
              {isBusy ? (
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
              ) : (
                <Check className="w-3.5 h-3.5" />
              )}
              <span>{t("approval.gateApproveContinue")}</span>
            </button>
          </>
        )}
      </div>
    </div>
  );
};
