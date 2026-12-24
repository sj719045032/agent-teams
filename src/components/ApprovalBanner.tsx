import React, { useEffect, useMemo, useState } from "react";
import {
  Check,
  FilePenLine,
  HelpCircle,
  KeyRound,
  Loader2,
  Send,
  ShieldAlert,
  ShieldCheck,
  Terminal,
  Wrench,
  X,
} from "lucide-react";
import type {
  ApprovalDecisionAction,
  InteractionQuestion,
  PendingApproval,
} from "../types";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { ProviderBadge } from "./ProviderBadge";
import { useI18n } from "../i18n";

interface ApprovalBannerProps {
  approvals: PendingApproval[];
  onResolve: (
    approvalId: string,
    decision: ApprovalDecisionAction,
    reason?: string,
    answers?: Record<string, string[]>
  ) => Promise<void>;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
}

export const ApprovalBanner: React.FC<ApprovalBannerProps> = React.memo(
  ({ approvals, onResolve, onInspectTask }) => {
    const { t } = useI18n();
    const [submittingId, setSubmittingId] = useState<string | null>(null);
    const [selectedMap, setSelectedMap] = useState<Record<string, string[]>>(
      {}
    );
    const [otherTextMap, setOtherTextMap] = useState<Record<string, string>>(
      {}
    );

    const current = approvals[0] ?? null;
    const currentId = current?.approvalId ?? null;

    useEffect(() => {
      setSelectedMap({});
      setOtherTextMap({});
    }, [currentId]);

    const questions: InteractionQuestion[] = useMemo(
      () => current?.questions ?? [],
      [current]
    );
    const isQuestion =
      current?.interactionType === "question" && questions.length > 0;

    const compiledAnswers = useMemo(() => {
      const out: Record<string, string[]> = {};
      for (const q of questions) {
        const picked = selectedMap[q.id] ?? [];
        const custom = (otherTextMap[q.id] ?? "").trim();
        if (q.multiSelect) {
          const vals = [...picked];
          if (custom) vals.push(custom);
          out[q.id] = vals;
        } else if (custom) {
          out[q.id] = [custom];
        } else {
          out[q.id] = picked;
        }
      }
      return out;
    }, [questions, selectedMap, otherTextMap]);

    const canSubmitQuestion = useMemo(() => {
      if (!isQuestion) return false;
      return questions.every((q) => (compiledAnswers[q.id]?.length ?? 0) > 0);
    }, [isQuestion, questions, compiledAnswers]);

    if (!current) return null;

    const remaining = approvals.length - 1;
    const isBusy = submittingId === current.approvalId;

    const handleAction = async (
      decision: ApprovalDecisionAction,
      answers?: Record<string, string[]>
    ) => {
      if (isBusy) return;
      setSubmittingId(current.approvalId);
      try {
        await onResolve(current.approvalId, decision, undefined, answers);
      } finally {
        setSubmittingId((prev) => (prev === current.approvalId ? null : prev));
      }
    };

    const toggleOption = (q: InteractionQuestion, optionId: string) => {
      if (q.multiSelect) {
        setSelectedMap((prev) => {
          const cur = prev[q.id] ?? [];
          const next = cur.includes(optionId)
            ? cur.filter((x) => x !== optionId)
            : [...cur, optionId];
          return { ...prev, [q.id]: next };
        });
      } else {
        setSelectedMap((prev) => ({ ...prev, [q.id]: [optionId] }));
        setOtherTextMap((prev) => ({ ...prev, [q.id]: "" }));
      }
    };

    const kindMeta = (() => {
      if (isQuestion || current.kind === "question") {
        return {
          label: t("approval.kindQuestion"),
          icon: <HelpCircle className="w-3 h-3 text-indigo-300" />,
        };
      }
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
          <div
            className={`rounded-xl border shadow-[0_10px_30px_rgba(0,0,0,0.45)] overflow-hidden ${
              isQuestion
                ? "border-indigo-400/40 bg-[#121424]"
                : "border-amber-400/35 bg-[#15131c]"
            }`}
          >
            {/* Header row */}
            <div
              className={`px-3 py-2 border-b flex items-center justify-between gap-2 flex-wrap ${
                isQuestion
                  ? "border-indigo-400/15 bg-indigo-500/[0.1]"
                  : "border-amber-400/15 bg-amber-500/[0.08]"
              }`}
            >
              <div className="flex items-center gap-2 min-w-0 flex-1">
                {isQuestion ? (
                  <HelpCircle className="w-4 h-4 text-indigo-400 shrink-0" />
                ) : (
                  <ShieldAlert className="w-4 h-4 text-amber-400 shrink-0" />
                )}
                <span
                  className={`text-[12px] font-semibold shrink-0 ${
                    isQuestion ? "text-indigo-200" : "text-amber-200"
                  }`}
                >
                  {isQuestion
                    ? t("approval.questionBannerTitle")
                    : t("approval.bannerTitle")}
                </span>
                {remaining > 0 && (
                  <span
                    className={`px-1.5 py-0.2 rounded-full text-[10.5px] font-medium border shrink-0 ${
                      isQuestion
                        ? "bg-indigo-400/20 text-indigo-200 border-indigo-400/30"
                        : "bg-amber-400/20 text-amber-200 border-amber-400/30"
                    }`}
                  >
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
                {current.toolName && !isQuestion && (
                  <span className="px-1.5 py-0.5 rounded bg-white/[0.04] font-mono text-[10.5px] text-slate-400">
                    {current.toolName}
                  </span>
                )}
              </div>
            </div>

            {/* Body */}
            {isQuestion ? (
              <div className="px-3 py-2.5 flex flex-col gap-3">
                <div className="max-h-64 overflow-y-auto space-y-3 pr-0.5">
                  {questions.map((q) => {
                    const picked = selectedMap[q.id] ?? [];
                    const otherVal = otherTextMap[q.id] ?? "";
                    return (
                      <div key={q.id} className="space-y-1.5">
                        <div className="flex items-center gap-1.5 flex-wrap">
                          {q.header && (
                            <span className="px-1.5 py-0.2 rounded text-[10.5px] font-medium bg-indigo-500/20 text-indigo-200 border border-indigo-400/25">
                              {q.header}
                            </span>
                          )}
                          <span className="text-[12.5px] font-medium text-slate-100 leading-snug">
                            {q.question}
                          </span>
                          {q.multiSelect && (
                            <span className="text-[10.5px] text-slate-400">
                              ({t("approval.multiSelectHint")})
                            </span>
                          )}
                        </div>

                        {q.options.length > 0 && (
                          <div className="grid grid-cols-1 sm:grid-cols-2 gap-1.5">
                            {q.options.map((opt) => {
                              const isSelected =
                                picked.includes(opt.id) &&
                                (q.multiSelect || !otherVal.trim());
                              return (
                                <button
                                  key={opt.id}
                                  type="button"
                                  disabled={isBusy}
                                  onClick={() => toggleOption(q, opt.id)}
                                  className={`text-left px-2.5 py-2 rounded-lg border transition-all cursor-pointer disabled:opacity-50 ${
                                    isSelected
                                      ? "bg-indigo-500/22 border-indigo-400/55 text-white shadow-[0_0_0_1px_rgba(129,140,248,0.25)]"
                                      : "bg-white/[0.03] hover:bg-white/[0.07] border-white/[0.08] text-slate-200"
                                  }`}
                                >
                                  <div className="flex items-center gap-2">
                                    <span
                                      className={`w-3.5 h-3.5 border flex items-center justify-center shrink-0 ${
                                        q.multiSelect
                                          ? "rounded-sm"
                                          : "rounded-full"
                                      } ${
                                        isSelected
                                          ? "bg-indigo-500 border-indigo-400 text-white"
                                          : "border-slate-500/70"
                                      }`}
                                    >
                                      {isSelected && (
                                        <Check className="w-2.5 h-2.5" />
                                      )}
                                    </span>
                                    <span className="text-[12px] font-medium leading-tight">
                                      {opt.label}
                                    </span>
                                  </div>
                                  {opt.description && (
                                    <p className="mt-1 pl-5.5 text-[11px] text-slate-400 leading-snug">
                                      {opt.description}
                                    </p>
                                  )}
                                </button>
                              );
                            })}
                          </div>
                        )}

                        {(q.allowOther || q.options.length === 0) && (
                          <input
                            type={q.isSecret ? "password" : "text"}
                            disabled={isBusy}
                            value={otherVal}
                            onChange={(e) => {
                              const v = e.target.value;
                              setOtherTextMap((prev) => ({
                                ...prev,
                                [q.id]: v,
                              }));
                              if (!q.multiSelect && v.trim()) {
                                setSelectedMap((prev) => ({
                                  ...prev,
                                  [q.id]: [],
                                }));
                              }
                            }}
                            onKeyDown={(e) => {
                              if (
                                e.key === "Enter" &&
                                !e.nativeEvent.isComposing &&
                                canSubmitQuestion
                              ) {
                                e.preventDefault();
                                void handleAction("answer", compiledAnswers);
                              }
                            }}
                            placeholder={t("approval.otherPlaceholder")}
                            className="w-full rounded-lg bg-[#090c13] border border-white/[0.09] focus:border-indigo-400/55 px-2.5 py-1.5 text-[12px] text-slate-100 placeholder:text-slate-500 focus:outline-none"
                          />
                        )}
                      </div>
                    );
                  })}
                </div>

                <div className="flex items-center justify-end gap-2 flex-wrap pt-0.5">
                  <button
                    type="button"
                    disabled={isBusy}
                    onClick={() => void handleAction("deny")}
                    className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-slate-300 bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.1] transition-colors cursor-pointer disabled:opacity-45"
                  >
                    <X className="w-3.5 h-3.5" />
                    <span>{t("approval.cancelQuestion")}</span>
                  </button>

                  <button
                    type="button"
                    disabled={isBusy || !canSubmitQuestion}
                    onClick={() => void handleAction("answer", compiledAnswers)}
                    className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-semibold text-white bg-indigo-500 hover:bg-indigo-400 border border-indigo-400/50 transition-colors cursor-pointer disabled:opacity-40 disabled:hover:bg-indigo-500"
                  >
                    {isBusy ? (
                      <Loader2 className="w-3.5 h-3.5 animate-spin" />
                    ) : (
                      <Send className="w-3.5 h-3.5" />
                    )}
                    <span>{t("approval.submitAnswer")}</span>
                  </button>
                </div>
              </div>
            ) : (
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
            )}
          </div>
        </div>
      </div>
    );
  }
);
