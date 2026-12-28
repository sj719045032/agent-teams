import React, { useEffect, useMemo, useState } from "react";
import {
  ArrowRight,
  Check,
  ChevronLeft,
  ChevronRight,
  FilePenLine,
  GitBranch,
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
import { MarkdownBlock } from "./MarkdownBlock";
import { WorkflowGateCard } from "./WorkflowGateCard";
import { useI18n } from "../i18n";
import { useAppStore } from "../store/appStore";

interface ApprovalBannerProps {
  approvals: PendingApproval[];
  onResolve: (
    approvalId: string,
    decision: ApprovalDecisionAction,
    reason?: string,
    answers?: Record<string, string[]>,
    overrides?: Record<string, unknown>
  ) => Promise<void>;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
}

export const ApprovalBanner: React.FC<ApprovalBannerProps> = React.memo(
  ({ approvals, onResolve, onInspectTask }) => {
    const { t } = useI18n();
    const liveTasks = useAppStore((s) => s.tasks);
    const liveTaskTitleById = useMemo(() => {
      const m = new Map<string, string>();
      for (const task of liveTasks) m.set(task.id, task.title);
      return m;
    }, [liveTasks]);
    const resolveApprovalTaskTitle = (item: PendingApproval) =>
      liveTaskTitleById.get(item.taskId) ?? item.taskTitle;
    const [activeId, setActiveId] = useState<string | null>(null);
    const [submittingId, setSubmittingId] = useState<string | null>(null);
    // Store draft selections per approvalId so switching between queued items never loses progress
    const [selectedByApproval, setSelectedByApproval] = useState<
      Record<string, Record<string, string[]>>
    >({});
    const [otherTextByApproval, setOtherTextByApproval] = useState<
      Record<string, Record<string, string>>
    >({});

    const activeIndex = useMemo(() => {
      if (approvals.length === 0) return -1;
      if (!activeId) return 0;
      const idx = approvals.findIndex((a) => a.approvalId === activeId);
      return idx >= 0 ? idx : 0;
    }, [approvals, activeId]);

    const current = activeIndex >= 0 ? approvals[activeIndex] : null;
    const currentId = current?.approvalId ?? null;

    // Keep activeId synced and prune draft state for resolved approvals
    useEffect(() => {
      if (currentId !== activeId) {
        setActiveId(currentId);
      }
      const liveIds = new Set(approvals.map((a) => a.approvalId));
      setSelectedByApproval((prev) => {
        const keys = Object.keys(prev);
        if (keys.every((k) => liveIds.has(k))) return prev;
        const next: Record<string, Record<string, string[]>> = {};
        for (const k of keys) {
          if (liveIds.has(k)) next[k] = prev[k];
        }
        return next;
      });
      setOtherTextByApproval((prev) => {
        const keys = Object.keys(prev);
        if (keys.every((k) => liveIds.has(k))) return prev;
        const next: Record<string, Record<string, string>> = {};
        for (const k of keys) {
          if (liveIds.has(k)) next[k] = prev[k];
        }
        return next;
      });
    }, [approvals, currentId, activeId]);

    const questions: InteractionQuestion[] = useMemo(
      () => current?.questions ?? [],
      [current]
    );
    const isQuestion =
      current?.interactionType === "question" && questions.length > 0;
    const isElevation =
      current?.interactionType === "elevation" || current?.kind === "elevation";
    const isWorkflowGate =
      current?.interactionType === "workflow_gate" ||
      current?.kind === "workflow_gate";

    const selectedMap = useMemo(
      () => (currentId ? selectedByApproval[currentId] ?? {} : {}),
      [currentId, selectedByApproval]
    );
    const otherTextMap = useMemo(
      () => (currentId ? otherTextByApproval[currentId] ?? {} : {}),
      [currentId, otherTextByApproval]
    );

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

    if (!current || !currentId) return null;

    const total = approvals.length;
    const isBusy = submittingId === currentId;

    const stepQueue = (delta: -1 | 1) => {
      if (total <= 1) return;
      const nextIdx = (activeIndex + delta + total) % total;
      setActiveId(approvals[nextIdx].approvalId);
    };

    const handleAction = async (
      decision: ApprovalDecisionAction,
      answers?: Record<string, string[]>,
      overrides?: Record<string, unknown>
    ) => {
      if (isBusy) return;
      setSubmittingId(currentId);
      // Pre-select the neighboring item if there are multiple items in queue
      if (total > 1) {
        const nextIdx = activeIndex + 1 < total ? activeIndex + 1 : 0;
        const nextItem = approvals[nextIdx];
        if (nextItem && nextItem.approvalId !== currentId) {
          setActiveId(nextItem.approvalId);
        }
      }
      try {
        await onResolve(currentId, decision, undefined, answers, overrides);
      } finally {
        setSubmittingId((prev) => (prev === currentId ? null : prev));
      }
    };

    const toggleOption = (q: InteractionQuestion, optionId: string) => {
      if (q.multiSelect) {
        setSelectedByApproval((prev) => {
          const curMap = prev[currentId] ?? {};
          const cur = curMap[q.id] ?? [];
          const next = cur.includes(optionId)
            ? cur.filter((x) => x !== optionId)
            : [...cur, optionId];
          return { ...prev, [currentId]: { ...curMap, [q.id]: next } };
        });
      } else {
        setSelectedByApproval((prev) => ({
          ...prev,
          [currentId]: { ...(prev[currentId] ?? {}), [q.id]: [optionId] },
        }));
        setOtherTextByApproval((prev) => ({
          ...prev,
          [currentId]: { ...(prev[currentId] ?? {}), [q.id]: "" },
        }));
      }
    };

    const kindMeta = (() => {
      if (isWorkflowGate) {
        return {
          label: t("approval.kindWorkflowGate"),
          icon: <ShieldAlert className="w-3 h-3 text-violet-300" />,
        };
      }
      if (isElevation) {
        return {
          label: t("approval.kindElevation"),
          icon: <FilePenLine className="w-3 h-3 text-emerald-300" />,
        };
      }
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

    const modeBadge = (() => {
      const m = (current.taskMode || "").trim().toLowerCase();
      if (!m) return null;
      if (m === "plan") {
        return {
          label: t("approval.modePlan"),
          title: t("approval.modePlanHint"),
          className:
            "bg-sky-500/15 text-sky-200 border-sky-400/30",
        };
      }
      if (m === "accept-edits") {
        return {
          label: t("approval.modeAcceptEdits"),
          title: undefined,
          className:
            "bg-amber-500/12 text-amber-200/90 border-amber-400/25",
        };
      }
      if (m === "auto") {
        return {
          label: t("approval.modeAuto"),
          title: undefined,
          className:
            "bg-indigo-500/12 text-indigo-200/90 border-indigo-400/25",
        };
      }
      if (m === "turbo") {
        return {
          label: t("approval.modeTurbo"),
          title: undefined,
          className:
            "bg-violet-500/15 text-violet-200/90 border-violet-400/25",
        };
      }
      return null;
    })();

    const targetModeLabel = (() => {
      const m = (current.targetMode || "").trim().toLowerCase();
      if (m === "turbo") return t("approval.modeTurbo");
      if (m === "auto") return t("approval.modeAuto");
      if (m === "accept-edits") return t("approval.modeAcceptEdits");
      return m || t("approval.modeAcceptEdits");
    })();

    return (
      <div className="px-4 pt-2 pb-0 bg-field shrink-0">
        <div className="max-w-[880px] mx-auto w-full">
          <div
            className={`rounded-xl border shadow-[0_10px_30px_rgba(0,0,0,0.45)] overflow-hidden ${
              isWorkflowGate
                ? "border-violet-400/45 bg-elevated"
                : isElevation
                ? "border-emerald-400/40 bg-elevated"
                : isQuestion
                ? "border-indigo-400/40 bg-elevated"
                : "border-amber-400/35 bg-elevated"
            }`}
          >
            {/* Header row */}
            <div
              className={`px-3 py-2 border-b flex items-center justify-between gap-2 flex-wrap ${
                isWorkflowGate
                  ? "border-violet-400/20 bg-violet-500/[0.11]"
                  : isElevation
                  ? "border-emerald-400/18 bg-emerald-500/[0.09]"
                  : isQuestion
                  ? "border-indigo-400/15 bg-indigo-500/[0.1]"
                  : "border-amber-400/15 bg-amber-500/[0.08]"
              }`}
            >
              <div className="flex items-center gap-2 min-w-0 flex-1">
                {isWorkflowGate ? (
                  <ShieldAlert className="w-4 h-4 text-violet-300 shrink-0" />
                ) : isElevation ? (
                  <ShieldCheck className="w-4 h-4 text-emerald-400 shrink-0" />
                ) : isQuestion ? (
                  <HelpCircle className="w-4 h-4 text-indigo-400 shrink-0" />
                ) : (
                  <ShieldAlert className="w-4 h-4 text-amber-400 shrink-0" />
                )}
                <span
                  className={`text-[12px] font-semibold shrink-0 ${
                    isWorkflowGate
                      ? "text-violet-200"
                      : isElevation
                      ? "text-emerald-200"
                      : isQuestion
                      ? "text-indigo-200"
                      : "text-amber-200"
                  }`}
                >
                  {isWorkflowGate
                    ? t("approval.workflowGateBannerTitle")
                    : isElevation
                    ? t("approval.elevationBannerTitle")
                    : isQuestion
                    ? t("approval.questionBannerTitle")
                    : t("approval.bannerTitle")}
                </span>

                {total > 1 && (
                  <div
                    className={`inline-flex items-center rounded-full border shrink-0 overflow-hidden ${
                      isElevation
                        ? "bg-emerald-500/15 border-emerald-400/30 text-emerald-100"
                        : isQuestion
                        ? "bg-indigo-500/15 border-indigo-400/30 text-indigo-100"
                        : "bg-amber-500/15 border-amber-400/30 text-amber-100"
                    }`}
                  >
                    <button
                      type="button"
                      onClick={() => stepQueue(-1)}
                      title={t("approval.prevItem")}
                      className="px-1 py-0.5 hover:bg-tint-strong transition-colors cursor-pointer"
                    >
                      <ChevronLeft className="w-3 h-3" />
                    </button>
                    <span className="px-1 text-[10.5px] font-mono tabular-nums select-none">
                      {activeIndex + 1}/{total}
                    </span>
                    <button
                      type="button"
                      onClick={() => stepQueue(1)}
                      title={t("approval.nextItem")}
                      className="px-1 py-0.5 hover:bg-tint-strong transition-colors cursor-pointer"
                    >
                      <ChevronRight className="w-3 h-3" />
                    </button>
                  </div>
                )}

                <span className="text-[11px] font-medium px-1.5 py-0.2 rounded bg-indigo-500/20 text-indigo-200 shrink-0">
                  {current.projectName}
                </span>
                <ProviderBadge provider={current.provider} />
                {isElevation ? (
                  <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded text-[10.5px] font-medium border bg-emerald-500/15 text-emerald-200 border-emerald-400/30 shrink-0">
                    <span className="text-sky-200">{t("approval.modePlan")}</span>
                    <ArrowRight className="w-2.5 h-2.5 text-emerald-300" />
                    <span>{targetModeLabel}</span>
                  </span>
                ) : (
                  modeBadge &&
                  !isQuestion && (
                    <span
                      title={modeBadge.title}
                      className={`px-1.5 py-0.2 rounded text-[10.5px] font-medium border shrink-0 ${modeBadge.className}`}
                    >
                      {modeBadge.label}
                    </span>
                  )
                )}
                <button
                  type="button"
                  onClick={() =>
                    onInspectTask(current.taskId, isElevation ? "summary" : "timeline")
                  }
                  title={t("approval.inspectTask")}
                  className="text-[12px] text-slate-200 hover:text-indigo-200 hover:underline truncate text-left cursor-pointer"
                >
                  {resolveApprovalTaskTitle(current)}
                </button>
              </div>

              <div className="flex items-center gap-1.5 shrink-0">
                <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-tint border border-line text-[10.5px] text-slate-300">
                  {kindMeta.icon}
                  <span>{kindMeta.label}</span>
                </span>
                {current.toolName &&
                  !isQuestion &&
                  !isElevation &&
                  !isWorkflowGate && (
                    <span className="px-1.5 py-0.5 rounded bg-tint font-mono text-[10.5px] text-slate-400">
                      {current.toolName}
                    </span>
                  )}
              </div>
            </div>

            {/* Multi-item quick jump tab strip */}
            {total > 1 && (
              <div className="px-2.5 py-1.5 border-b border-line-subtle bg-black/20 flex items-center gap-1.5 overflow-x-auto">
                {approvals.map((item, idx) => {
                  const selected = item.approvalId === currentId;
                  const itemIsQ =
                    item.interactionType === "question" &&
                    (item.questions?.length ?? 0) > 0;
                  const itemIsElev =
                    item.interactionType === "elevation" ||
                    item.kind === "elevation";
                  return (
                    <button
                      key={item.approvalId}
                      type="button"
                      onClick={() => setActiveId(item.approvalId)}
                      title={`${item.projectName} · ${resolveApprovalTaskTitle(item)} — ${item.title}`}
                      className={`inline-flex items-center gap-1.5 px-2 py-0.5 rounded-md text-[11px] border shrink-0 max-w-[200px] transition-colors cursor-pointer ${
                        selected
                          ? itemIsElev
                            ? "bg-emerald-500/22 border-emerald-400/50 text-emerald-100 font-medium"
                            : itemIsQ
                            ? "bg-indigo-500/25 border-indigo-400/50 text-indigo-100 font-medium"
                            : "bg-amber-500/22 border-amber-400/50 text-amber-100 font-medium"
                          : "bg-tint-subtle hover:bg-tint border-line-subtle text-slate-400 hover:text-slate-200"
                      }`}
                    >
                      {itemIsElev ? (
                        <ShieldCheck className="w-3 h-3 text-emerald-400 shrink-0" />
                      ) : itemIsQ ? (
                        <HelpCircle className="w-3 h-3 text-indigo-400 shrink-0" />
                      ) : (
                        <ShieldAlert className="w-3 h-3 text-amber-400 shrink-0" />
                      )}
                      <span className="font-mono text-[10px] opacity-70 shrink-0">
                        {idx + 1}
                      </span>
                      <span className="truncate">{resolveApprovalTaskTitle(item)}</span>
                    </button>
                  );
                })}
              </div>
            )}

            {/* Body */}
            {isWorkflowGate ? (
              <WorkflowGateCard
                key={currentId}
                approval={current}
                isBusy={isBusy}
                onDecide={(decision, overrides) =>
                  handleAction(decision, undefined, overrides)
                }
              />
            ) : isElevation ? (
              <div className="px-3 py-2.5 flex flex-col gap-2.5">
                {detailText && (
                  <div className="rounded-lg bg-canvas border border-line px-3 py-2 space-y-1">
                    <div className="text-[10.5px] font-medium text-emerald-300/85">
                      {t("approval.elevationInstructionLabel")}
                    </div>
                    <div className="max-h-28 overflow-y-auto select-text">
                      <MarkdownBlock
                        content={detailText}
                        density="compact"
                        preserveLineBreaks
                      />
                    </div>
                  </div>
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
                    onClick={() => void handleAction("upgrade_worktree")}
                    className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-violet-100 bg-violet-500/20 hover:bg-violet-500/32 border border-violet-400/35 transition-colors cursor-pointer disabled:opacity-45"
                  >
                    <GitBranch className="w-3.5 h-3.5" />
                    <span>{t("approval.allowWorktree")}</span>
                  </button>

                  <button
                    type="button"
                    disabled={isBusy}
                    onClick={() => void handleAction("upgrade_in_place")}
                    className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-semibold text-emerald-100 bg-emerald-500/25 hover:bg-emerald-500/35 border border-emerald-400/45 transition-colors cursor-pointer disabled:opacity-45"
                  >
                    {isBusy ? (
                      <Loader2 className="w-3.5 h-3.5 animate-spin" />
                    ) : (
                      <Check className="w-3.5 h-3.5" />
                    )}
                    <span>{t("approval.allowInPlace")}</span>
                  </button>
                </div>
              </div>
            ) : isQuestion ? (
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
                          <MarkdownBlock
                            content={q.question}
                            density="quote"
                            tone="inherit"
                            inline
                            className="text-[12.5px] font-medium text-slate-100 leading-snug"
                          />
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
                                      ? "bg-indigo-500/22 border-indigo-400/55 text-slate-100 shadow-[0_0_0_1px_rgba(129,140,248,0.25)]"
                                      : "bg-tint-subtle hover:bg-tint border-line text-slate-200"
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
                                    <MarkdownBlock
                                      content={opt.label}
                                      density="quote"
                                      tone="inherit"
                                      inline
                                      disableLinks
                                      className="text-[12px] font-medium leading-tight"
                                    />
                                  </div>
                                  {opt.description && (
                                    <MarkdownBlock
                                      content={opt.description}
                                      density="quote"
                                      tone="inherit"
                                      inline
                                      disableLinks
                                      className="mt-1 pl-5.5 text-[11px] text-slate-400 leading-snug block"
                                    />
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
                              setOtherTextByApproval((prev) => ({
                                ...prev,
                                [currentId]: {
                                  ...(prev[currentId] ?? {}),
                                  [q.id]: v,
                                },
                              }));
                              if (!q.multiSelect && v.trim()) {
                                setSelectedByApproval((prev) => ({
                                  ...prev,
                                  [currentId]: {
                                    ...(prev[currentId] ?? {}),
                                    [q.id]: [],
                                  },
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
                            className="w-full rounded-lg bg-canvas border border-line focus:border-indigo-400/55 px-2.5 py-1.5 text-[12px] text-slate-100 placeholder:text-slate-500 focus:outline-none"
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
                    className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-slate-300 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer disabled:opacity-45"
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
                  <pre className="rounded-lg bg-canvas border border-line-subtle px-2.5 py-2 text-[11.5px] leading-[1.5] font-mono text-slate-200 max-h-24 overflow-y-auto whitespace-pre-wrap break-all select-text">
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
