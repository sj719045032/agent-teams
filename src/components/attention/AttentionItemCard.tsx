import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  Archive,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  CornerDownLeft,
  FileDiff,
  GitBranch,
  GitMerge,
  HelpCircle,
  Loader2,
  Play,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Users,
  X,
  XCircle,
} from "lucide-react";
import type {
  ApprovalDecisionAction,
  AttentionItem,
  DeliveryAction,
  InteractionQuestion,
  PendingApproval,
  Task,
} from "../../types";
import {
  isAttentionPendingApproval,
  isAttentionQuestion,
  isAttentionReadyForDelivery,
  isAttentionVerificationExhausted,
  isAttentionWorkflowGate,
} from "../../store/attentionSelectors";
import { useI18n } from "../../i18n";
import { trackUiAction } from "../../lib/uiActionTracker";
import { ProviderBadge } from "../ProviderBadge";
import { WorkflowGateCard } from "../WorkflowGateCard";
import { ApprovalQuestionBody } from "../approval/ApprovalQuestionBody";
import {
  RowOverflowMenu,
  type RowOverflowMenuItem,
} from "../RowOverflowMenu";
import type { ArtifactTab } from "../TaskArtifactDrawer";

export interface AttentionItemCardProps {
  item: AttentionItem;
  linkedApproval?: PendingApproval;
  linkedTask?: Task;
  onResolveApproval: (
    approvalId: string,
    decision: ApprovalDecisionAction,
    reason?: string,
    answers?: Record<string, string[]>,
    overrides?: Record<string, unknown>
  ) => Promise<void>;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard: (teamId: string) => void;
  onRunVerification: (taskId: string) => Promise<void>;
  onDeliverTask: (taskId: string, action: DeliveryAction) => Promise<void>;
  onResumeTask: (task: Task) => void;
  onArchiveTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
}

export const AttentionItemCard: React.FC<AttentionItemCardProps> = ({
  item,
  linkedApproval,
  linkedTask,
  onResolveApproval,
  onInspectTask,
  onOpenTeamBoard,
  onRunVerification,
  onDeliverTask,
  onResumeTask,
  onArchiveTask,
  onQuoteTaskToMaster,
}) => {
  const { t, formatRelativeTime } = useI18n();
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [expandedInline, setExpandedInline] = useState(
    () => isAttentionWorkflowGate(item) || isAttentionQuestion(item)
  );
  const [selectedMap, setSelectedMap] = useState<Record<string, string[]>>({});
  const [otherTextMap, setOtherTextMap] = useState<Record<string, string>>({});

  const isApproval = isAttentionPendingApproval(item);
  const isVerifyExhausted = isAttentionVerificationExhausted(item);
  const isDelivery = isAttentionReadyForDelivery(item);
  const isGate = isApproval && isAttentionWorkflowGate(item);
  const isQuestion = isApproval && isAttentionQuestion(item);

  const questions: InteractionQuestion[] = useMemo(
    () => linkedApproval?.questions ?? [],
    [linkedApproval]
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
    if (!isQuestion || questions.length === 0) return false;
    return questions.every((q) => (compiledAnswers[q.id]?.length ?? 0) > 0);
  }, [isQuestion, questions, compiledAnswers]);

  const runAction = async (key: string, fn: () => Promise<void>) => {
    if (busyAction) return;
    setBusyAction(key);
    try {
      await fn();
    } finally {
      setBusyAction(null);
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

  const handleChangeOtherText = (q: InteractionQuestion, value: string) => {
    setOtherTextMap((prev) => ({ ...prev, [q.id]: value }));
    if (!q.multiSelect && value.trim()) {
      setSelectedMap((prev) => ({ ...prev, [q.id]: [] }));
    }
  };

  const cardToneClass = isGate
    ? "border-violet-400/35 bg-violet-500/[0.06]"
    : isQuestion
    ? "border-indigo-400/35 bg-indigo-500/[0.06]"
    : isApproval
    ? "border-amber-400/35 bg-amber-500/[0.06]"
    : isVerifyExhausted
    ? "border-rose-400/35 bg-rose-500/[0.06]"
    : "border-emerald-400/30 bg-emerald-500/[0.04]";

  const badge = (() => {
    if (isGate) {
      return {
        icon: <ShieldAlert className="w-3 h-3 text-violet-300 shrink-0" />,
        label: t("attentionInbox.badgeWorkflowGate"),
        cls: "bg-violet-500/20 text-violet-200 border-violet-400/35",
      };
    }
    if (isQuestion) {
      return {
        icon: <HelpCircle className="w-3 h-3 text-indigo-300 shrink-0" />,
        label: t("attentionInbox.badgeQuestion"),
        cls: "bg-indigo-500/20 text-indigo-200 border-indigo-400/35",
      };
    }
    if (isApproval) {
      return {
        icon: <ShieldAlert className="w-3 h-3 text-amber-300 shrink-0" />,
        label: t("attentionInbox.badgeApproval"),
        cls: "bg-amber-500/20 text-amber-200 border-amber-400/35",
      };
    }
    if (isVerifyExhausted) {
      return {
        icon: <AlertTriangle className="w-3 h-3 text-rose-300 shrink-0" />,
        label: t("attentionInbox.badgeVerifyExhausted", {
          used: item.verifyRetriesUsed,
          max: item.maxAutoVerifyRetries,
        }),
        cls: "bg-rose-500/20 text-rose-200 border-rose-400/35",
      };
    }
    return {
      icon: <CheckCircle2 className="w-3 h-3 text-emerald-300 shrink-0" />,
      label: t("attentionInbox.badgeReadyDelivery"),
      cls: "bg-emerald-500/18 text-emerald-200 border-emerald-400/35",
    };
  })();

  const hasDiff =
    item.diffFilesCount > 0 || item.diffAdditions > 0 || item.diffDeletions > 0;
  const isBusy = busyAction !== null;

  const inspectDefaultTab: ArtifactTab = isVerifyExhausted
    ? "diff"
    : isApproval
    ? "timeline"
    : "summary";

  const overflowItems: RowOverflowMenuItem[] = [];
  if (linkedTask) {
    overflowItems.push({
      id: "attention.quote_to_master",
      label: t("attentionInbox.actionQuoteToMaster"),
      icon: <CornerDownLeft className="w-3.5 h-3.5 text-indigo-300" />,
      onSelect: () => onQuoteTaskToMaster(linkedTask),
    });
  }
  if (isDelivery && item.taskId) {
    overflowItems.push({
      id: "attention.archive",
      dividerBefore: overflowItems.length > 0,
      label: t("attentionInbox.actionArchive"),
      icon: <Archive className="w-3.5 h-3.5 text-slate-400" />,
      disabled: isBusy,
      onSelect: () => onArchiveTask(item.taskId!),
    });
  }

  return (
    <article
      data-testid={`attention-item-${item.category}`}
      data-attention-id={item.id}
      className={`rounded-xl border overflow-hidden transition-colors ${cardToneClass}`}
    >
      <div className="px-3.5 py-2.5 space-y-2">
        {/* Meta strip */}
        <div className="flex items-center justify-between gap-2 flex-wrap">
          <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
            <span
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10.5px] font-medium border ${badge.cls}`}
            >
              {badge.icon}
              <span>{badge.label}</span>
            </span>

            {item.projectName && (
              <span className="text-[11px] font-medium text-indigo-300/90 truncate max-w-[160px]">
                {item.projectName}
              </span>
            )}

            {item.provider && <ProviderBadge provider={item.provider} />}

            {item.teamId && item.teamTitle && (
              <button
                type="button"
                data-testid={`attention-open-team-${item.id}`}
                onClick={() => {
                  trackUiAction("attention.open_team", "attention_card");
                  onOpenTeamBoard(item.teamId!);
                }}
                title={t("attentionInbox.actionOpenTeam")}
                className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-violet-500/12 hover:bg-violet-500/24 border border-violet-400/25 text-[10.5px] text-violet-200 transition-colors cursor-pointer"
              >
                <Users className="w-2.5 h-2.5 shrink-0" />
                <span className="truncate max-w-[140px]">
                  {item.memberName
                    ? `@${item.memberName} · ${item.teamTitle}`
                    : item.teamTitle}
                </span>
              </button>
            )}

            {item.branchName && (
              <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-tint border border-line-subtle text-[10.5px] font-mono text-slate-300 max-w-[140px]">
                <GitBranch className="w-2.5 h-2.5 text-slate-400 shrink-0" />
                <span className="truncate">{item.branchName}</span>
              </span>
            )}
          </div>

          <span className="text-[10.5px] text-slate-500 tabular-nums shrink-0">
            {formatRelativeTime(item.updatedAt || item.createdAt)}
          </span>
        </div>

        {/* Title & Summary */}
        <div className="space-y-1">
          <div className="flex items-start justify-between gap-2">
            {item.taskId ? (
              <button
                type="button"
                data-testid={`attention-inspect-task-${item.id}`}
                onClick={() => {
                  trackUiAction("attention.inspect_task", "attention_card");
                  onInspectTask(item.taskId!, inspectDefaultTab);
                }}
                title={t("attentionInbox.actionInspectTask")}
                className="text-left text-[13px] font-semibold text-slate-100 hover:text-indigo-200 leading-snug break-words transition-colors cursor-pointer"
              >
                {item.title}
              </button>
            ) : (
              <h4 className="text-[13px] font-semibold text-slate-100 leading-snug break-words">
                {item.title}
              </h4>
            )}

            {isDelivery && item.hasVerifyCommand && (
              <span
                className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] font-medium border shrink-0 ${
                  item.latestReceiptPassed === true
                    ? "bg-emerald-500/15 text-emerald-300 border-emerald-400/30"
                    : item.latestReceiptPassed === false
                    ? "bg-rose-500/15 text-rose-300 border-rose-400/30"
                    : "bg-tint text-slate-400 border-line-subtle"
                }`}
              >
                {item.latestReceiptPassed === true ? (
                  <CheckCircle2 className="w-3 h-3 shrink-0" />
                ) : item.latestReceiptPassed === false ? (
                  <XCircle className="w-3 h-3 shrink-0" />
                ) : (
                  <ShieldCheck className="w-3 h-3 shrink-0 opacity-70" />
                )}
                <span>
                  {item.latestReceiptPassed === true
                    ? t("attentionInbox.verifiedPassedTag")
                    : item.latestReceiptPassed === false
                    ? t("attentionInbox.verifiedFailedTag")
                    : t("attentionInbox.unverifiedTag")}
                </span>
              </span>
            )}
          </div>

          {item.summary && (
            <p className="text-[12px] text-slate-300 leading-relaxed line-clamp-2 break-words">
              {isVerifyExhausted ? (
                <code className="font-mono text-[11.5px] text-rose-200/95">
                  {item.summary}
                </code>
              ) : (
                item.summary
              )}
            </p>
          )}

          {isVerifyExhausted && item.latestReceiptExitCode != null && (
            <div className="flex items-center gap-2 text-[11px]">
              <span className="px-1.5 py-0.5 rounded bg-rose-500/15 text-rose-200 font-mono">
                {t("attentionInbox.exitCodeLabel", {
                  code: item.latestReceiptExitCode,
                })}
              </span>
            </div>
          )}

          {!isGate && !isQuestion && item.detail && (
            <pre className="rounded-lg bg-canvas border border-line-subtle px-2.5 py-1.5 text-[11px] font-mono text-slate-300 max-h-24 overflow-y-auto whitespace-pre-wrap break-all">
              {item.detail}
            </pre>
          )}

          {hasDiff && (
            <div className="text-[11px] font-mono text-slate-400">
              {t("attentionInbox.diffSummary", {
                files: item.diffFilesCount,
                add: item.diffAdditions,
                del: item.diffDeletions,
              })}
            </div>
          )}
        </div>

        {/* Action Row */}
        <div className="flex items-center justify-between gap-2 flex-wrap pt-1">
          {/* Primary Direct Actions */}
          <div className="flex items-center gap-1.5 flex-wrap">
            {isApproval && !isGate && !isQuestion && item.approvalId && (
              <>
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => {
                    trackUiAction("attention.allow_once", "attention_card");
                    void runAction("allow_once", () =>
                      onResolveApproval(item.approvalId!, "allow_once")
                    );
                  }}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-semibold bg-emerald-500/20 hover:bg-emerald-500/30 text-emerald-100 border border-emerald-400/35 transition-colors cursor-pointer disabled:opacity-45"
                >
                  {busyAction === "allow_once" ? (
                    <Loader2 className="w-3 h-3 animate-spin" />
                  ) : (
                    <Check className="w-3 h-3" />
                  )}
                  <span>{t("attentionInbox.actionAllowOnce")}</span>
                </button>
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => {
                    trackUiAction("attention.allow_task", "attention_card");
                    void runAction("allow_task", () =>
                      onResolveApproval(item.approvalId!, "allow_task")
                    );
                  }}
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] font-medium bg-indigo-500/18 hover:bg-indigo-500/28 text-indigo-100 border border-indigo-400/30 transition-colors cursor-pointer disabled:opacity-45"
                >
                  <ShieldCheck className="w-3 h-3" />
                  <span>{t("attentionInbox.actionAllowTask")}</span>
                </button>
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => {
                    trackUiAction("attention.deny", "attention_card");
                    void runAction("deny", () =>
                      onResolveApproval(item.approvalId!, "deny")
                    );
                  }}
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] font-medium bg-rose-500/15 hover:bg-rose-500/25 text-rose-200 border border-rose-400/30 transition-colors cursor-pointer disabled:opacity-45"
                >
                  <X className="w-3 h-3" />
                  <span>{t("attentionInbox.actionDeny")}</span>
                </button>
              </>
            )}

            {(isGate || isQuestion) && linkedApproval && (
              <button
                type="button"
                onClick={() => setExpandedInline((v) => !v)}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium bg-tint hover:bg-tint-strong text-slate-200 border border-line transition-colors cursor-pointer"
              >
                {expandedInline ? (
                  <ChevronUp className="w-3 h-3" />
                ) : (
                  <ChevronDown className="w-3 h-3" />
                )}
                <span>
                  {expandedInline
                    ? t("attentionInbox.collapseDetails")
                    : t("attentionInbox.expandDetails")}
                </span>
              </button>
            )}

            {isVerifyExhausted && item.taskId && (
              <>
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => {
                    trackUiAction("attention.reverify", "attention_card");
                    void runAction("reverify", () =>
                      onRunVerification(item.taskId!)
                    );
                  }}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-semibold bg-amber-500/20 hover:bg-amber-500/30 text-amber-100 border border-amber-400/35 transition-colors cursor-pointer disabled:opacity-45"
                >
                  <RefreshCw
                    className={`w-3 h-3 ${
                      busyAction === "reverify" ? "animate-spin" : ""
                    }`}
                  />
                  <span>{t("attentionInbox.actionReverify")}</span>
                </button>
                {linkedTask && (
                  <button
                    type="button"
                    disabled={isBusy}
                    onClick={() => {
                      trackUiAction("attention.resume_fix", "attention_card");
                      onResumeTask(linkedTask);
                    }}
                    className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium bg-sky-500/18 hover:bg-sky-500/28 text-sky-100 border border-sky-400/30 transition-colors cursor-pointer disabled:opacity-45"
                  >
                    <Play className="w-3 h-3 fill-current" />
                    <span>{t("attentionInbox.actionResumeFix")}</span>
                  </button>
                )}
              </>
            )}

            {isDelivery && item.taskId && (
              <>
                <button
                  type="button"
                  onClick={() => {
                    trackUiAction("attention.inspect_diff", "attention_card");
                    onInspectTask(item.taskId!, "diff");
                  }}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-semibold bg-indigo-500/20 hover:bg-indigo-500/30 text-indigo-100 border border-indigo-400/35 transition-colors cursor-pointer"
                >
                  <FileDiff className="w-3 h-3" />
                  <span>{t("attentionInbox.actionInspectDiff")}</span>
                </button>
                {item.canMergeLocally && item.latestReceiptPassed === true && (
                  <button
                    type="button"
                    disabled={isBusy}
                    onClick={() => {
                      trackUiAction(
                        "attention.merge_and_cleanup",
                        "attention_card"
                      );
                      void runAction("deliver", () =>
                        onDeliverTask(item.taskId!, "merge_and_cleanup")
                      );
                    }}
                    className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-semibold bg-emerald-500/20 hover:bg-emerald-500/30 text-emerald-100 border border-emerald-400/35 transition-colors cursor-pointer disabled:opacity-45"
                  >
                    {busyAction === "deliver" ? (
                      <Loader2 className="w-3 h-3 animate-spin" />
                    ) : (
                      <GitMerge className="w-3 h-3" />
                    )}
                    <span>{t("attentionInbox.actionMergeAndCleanup")}</span>
                  </button>
                )}
                {item.hasVerifyCommand && item.latestReceiptPassed !== true && (
                  <button
                    type="button"
                    disabled={isBusy}
                    onClick={() => {
                      trackUiAction("attention.verify_now", "attention_card");
                      void runAction("verify", () =>
                        onRunVerification(item.taskId!)
                      );
                    }}
                    className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] font-medium bg-tint hover:bg-tint-strong text-slate-200 border border-line transition-colors cursor-pointer disabled:opacity-45"
                  >
                    <RefreshCw
                      className={`w-3 h-3 ${
                        busyAction === "verify" ? "animate-spin" : ""
                      }`}
                    />
                    <span>{t("attentionInbox.actionVerifyNow")}</span>
                  </button>
                )}
              </>
            )}
          </div>

          {/* Overflow Actions */}
          {overflowItems.length > 0 && (
            <div className="flex items-center gap-1 shrink-0">
              <RowOverflowMenu
                items={overflowItems}
                testId={`attention-overflow-${item.id}`}
                title={t("artifactDrawer.git.moreActions")}
                telemetrySurface="attention_card"
              />
            </div>
          )}
        </div>
      </div>

      {/* Inline shared WorkflowGateCard / ApprovalQuestionBody (Single Source of Truth — AGENTS.md §1.9) */}
      {isGate && linkedApproval && expandedInline && (
        <div className="border-t border-violet-400/20 bg-elevated">
          <WorkflowGateCard
            approval={linkedApproval}
            isBusy={isBusy}
            onDecide={(decision, overrides) =>
              runAction(`gate:${decision}`, () =>
                onResolveApproval(
                  linkedApproval.approvalId,
                  decision,
                  undefined,
                  undefined,
                  overrides
                )
              )
            }
          />
        </div>
      )}

      {isQuestion &&
        linkedApproval &&
        questions.length > 0 &&
        expandedInline && (
          <div className="border-t border-indigo-400/20 bg-elevated">
            <ApprovalQuestionBody
              questions={questions}
              selectedMap={selectedMap}
              otherTextMap={otherTextMap}
              isBusy={isBusy}
              canSubmit={canSubmitQuestion}
              onToggleOption={toggleOption}
              onChangeOtherText={handleChangeOtherText}
              onCancel={() =>
                void runAction("deny_question", () =>
                  onResolveApproval(linkedApproval.approvalId, "deny")
                )
              }
              onSubmit={() =>
                void runAction("answer_question", () =>
                  onResolveApproval(
                    linkedApproval.approvalId,
                    "answer",
                    undefined,
                    compiledAnswers
                  )
                )
              }
            />
          </div>
        )}
    </article>
  );
};
