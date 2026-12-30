import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Inbox,
  PanelRight,
  RefreshCw,
  ShieldAlert,
  X,
} from "lucide-react";
import type {
  ApprovalDecisionAction,
  AttentionInboxSnapshot,
  AttentionItem,
  DeliveryAction,
  PendingApproval,
  Task,
} from "../types";
import {
  AttentionCategory,
  selectAttentionGroups,
  selectAttentionItemsByCategory,
  type AttentionFilter,
} from "../store/attentionSelectors";
import { useI18n } from "../i18n";
import { SlideDrawer } from "./SlideDrawer";
import { AttentionItemCard } from "./attention/AttentionItemCard";
import type { ArtifactTab } from "./TaskArtifactDrawer";

export interface AttentionInboxDrawerProps {
  inbox: AttentionInboxSnapshot;
  pendingApprovals: PendingApproval[];
  tasks: Task[];
  isTopLayer?: boolean;
  pinned?: boolean;
  onTogglePin?: () => void;
  onClose: () => void;
  onRefresh: () => Promise<void> | void;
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

export const AttentionInboxDrawer: React.FC<AttentionInboxDrawerProps> = ({
  inbox,
  pendingApprovals,
  tasks,
  isTopLayer = true,
  pinned = false,
  onTogglePin,
  onClose,
  onRefresh,
  onResolveApproval,
  onInspectTask,
  onOpenTeamBoard,
  onRunVerification,
  onDeliverTask,
  onResumeTask,
  onArchiveTask,
  onQuoteTaskToMaster,
}) => {
  const { t } = useI18n();
  const [filter, setFilter] = useState<AttentionFilter>("all");
  const [refreshing, setRefreshing] = useState(false);

  const approvalById = useMemo(() => {
    const map = new Map<string, PendingApproval>();
    for (const a of pendingApprovals) map.set(a.approvalId, a);
    return map;
  }, [pendingApprovals]);

  const taskById = useMemo(() => {
    const map = new Map<string, Task>();
    for (const task of tasks) map.set(task.id, task);
    return map;
  }, [tasks]);

  const visibleItems = useMemo(
    () => selectAttentionItemsByCategory(inbox.items, filter),
    [inbox.items, filter]
  );

  const grouped = useMemo(
    () => selectAttentionGroups(visibleItems),
    [visibleItems]
  );

  const handleRefresh = async () => {
    if (refreshing) return;
    setRefreshing(true);
    try {
      await onRefresh();
    } finally {
      setRefreshing(false);
    }
  };

  const renderCard = (item: AttentionItem) => (
    <AttentionItemCard
      key={item.id}
      item={item}
      linkedApproval={
        item.approvalId ? approvalById.get(item.approvalId) : undefined
      }
      linkedTask={item.taskId ? taskById.get(item.taskId) : undefined}
      onResolveApproval={onResolveApproval}
      onInspectTask={onInspectTask}
      onOpenTeamBoard={onOpenTeamBoard}
      onRunVerification={onRunVerification}
      onDeliverTask={onDeliverTask}
      onResumeTask={onResumeTask}
      onArchiveTask={onArchiveTask}
      onQuoteTaskToMaster={onQuoteTaskToMaster}
    />
  );

  const sections: Array<{
    key: string;
    icon: React.ReactNode;
    title: string;
    items: AttentionItem[];
  }> = [
    {
      key: AttentionCategory.PendingApproval,
      icon: <ShieldAlert className="w-3.5 h-3.5 text-amber-300 shrink-0" />,
      title: t("attentionInbox.sectionApprovals"),
      items: grouped.pendingApprovals,
    },
    {
      key: AttentionCategory.VerificationExhausted,
      icon: <AlertTriangle className="w-3.5 h-3.5 text-rose-300 shrink-0" />,
      title: t("attentionInbox.sectionVerification"),
      items: grouped.verificationExhausted,
    },
    {
      key: AttentionCategory.ReadyForDelivery,
      icon: <CheckCircle2 className="w-3.5 h-3.5 text-emerald-300 shrink-0" />,
      title: t("attentionInbox.sectionDelivery"),
      items: grouped.readyForDelivery,
    },
  ].filter((sec) => sec.items.length > 0);

  return (
    <SlideDrawer
      width={pinned ? "46vw" : "min(680px, 56vw)"}
      pinned={pinned}
      covered={!isTopLayer}
      isTopLayer={isTopLayer}
      onClose={onClose}
    >
      {({ requestClose }) => (
        <div
          data-testid="attention-inbox-drawer"
          className="flex flex-col flex-1 min-h-0"
        >
          {/* Header */}
          <div className="px-4 py-3 border-b border-line-subtle bg-card flex items-center justify-between gap-3 shrink-0">
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <Inbox className="w-4 h-4 text-indigo-400 shrink-0" />
                <h3 className="text-[13.5px] font-semibold text-slate-100 truncate">
                  {t("attentionInbox.title")}
                </h3>
                <span
                  data-testid="attention-inbox-total-pill"
                  className={`px-1.5 py-0.2 rounded-full text-[11px] font-semibold tabular-nums border ${
                    inbox.counts.pendingApprovals > 0 ||
                    inbox.counts.verificationExhausted > 0
                      ? "bg-rose-500/20 text-rose-200 border-rose-400/35"
                      : inbox.counts.readyForDelivery > 0
                      ? "bg-emerald-500/18 text-emerald-200 border-emerald-400/35"
                      : "bg-tint text-slate-400 border-line-subtle"
                  }`}
                >
                  {inbox.counts.total}
                </span>
              </div>
              <p className="text-[11px] text-slate-400 mt-0.5 truncate">
                {t("attentionInbox.subtitle")}
              </p>
            </div>

            <div className="flex items-center gap-1 shrink-0">
              <button
                type="button"
                onClick={() => void handleRefresh()}
                disabled={refreshing}
                title={t("attentionInbox.refreshTitle")}
                aria-label={t("attentionInbox.refreshTitle")}
                className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong transition-colors cursor-pointer disabled:opacity-45"
              >
                <RefreshCw
                  className={`w-3.5 h-3.5 ${refreshing ? "animate-spin" : ""}`}
                />
              </button>

              {onTogglePin && (
                <button
                  type="button"
                  onClick={onTogglePin}
                  title={
                    pinned
                      ? t("attentionInbox.unpinDrawerTitle")
                      : t("attentionInbox.pinDrawerTitle")
                  }
                  aria-label={
                    pinned
                      ? t("attentionInbox.unpinDrawerTitle")
                      : t("attentionInbox.pinDrawerTitle")
                  }
                  className={`p-1.5 rounded-lg transition-colors cursor-pointer ${
                    pinned
                      ? "text-indigo-300 bg-indigo-500/20"
                      : "text-slate-400 hover:text-slate-100 hover:bg-tint-strong"
                  }`}
                >
                  <PanelRight className="w-3.5 h-3.5" />
                </button>
              )}

              <button
                type="button"
                onClick={requestClose}
                title={t("common.actions.closeEsc")}
                aria-label={t("common.actions.close")}
                className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong transition-colors cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
          </div>

          {/* Filter Tab Bar */}
          <div className="px-4 py-2 border-b border-line-subtle bg-chrome flex items-center gap-1.5 flex-wrap shrink-0">
            {(
              [
                {
                  key: "all" as AttentionFilter,
                  label: t("attentionInbox.tabAll", {
                    count: inbox.counts.total,
                  }),
                },
                {
                  key: AttentionCategory.PendingApproval as AttentionFilter,
                  label: t("attentionInbox.tabApprovals", {
                    count: inbox.counts.pendingApprovals,
                  }),
                },
                {
                  key: AttentionCategory.VerificationExhausted as AttentionFilter,
                  label: t("attentionInbox.tabVerification", {
                    count: inbox.counts.verificationExhausted,
                  }),
                },
                {
                  key: AttentionCategory.ReadyForDelivery as AttentionFilter,
                  label: t("attentionInbox.tabDelivery", {
                    count: inbox.counts.readyForDelivery,
                  }),
                },
              ] as const
            ).map((tab) => {
              const active = filter === tab.key;
              return (
                <button
                  key={tab.key}
                  type="button"
                  onClick={() => setFilter(tab.key)}
                  className={`px-2.5 py-1 rounded-lg text-[11.5px] font-medium transition-colors cursor-pointer tabular-nums ${
                    active
                      ? "bg-indigo-500/22 text-indigo-100 border border-indigo-400/35"
                      : "text-slate-400 hover:text-slate-200 hover:bg-tint border border-transparent"
                  }`}
                >
                  {tab.label}
                </button>
              );
            })}
          </div>

          {/* Content List */}
          <div className="flex-1 min-h-0 overflow-y-auto px-4 py-3.5 space-y-4 scroll-stable">
            {visibleItems.length === 0 ? (
              <div
                data-testid="attention-inbox-empty"
                className="py-16 flex flex-col items-center justify-center text-center gap-2"
              >
                <div className="w-10 h-10 rounded-2xl bg-emerald-500/12 border border-emerald-400/25 flex items-center justify-center">
                  <CheckCircle2 className="w-5 h-5 text-emerald-400" />
                </div>
                <p className="text-[13.5px] font-semibold text-slate-100">
                  {t("attentionInbox.emptyAllTitle")}
                </p>
                <p className="text-[12px] text-slate-400 max-w-xs leading-relaxed">
                  {filter === "all"
                    ? t("attentionInbox.emptyAllDesc")
                    : t("attentionInbox.emptyCategoryDesc")}
                </p>
              </div>
            ) : filter === "all" ? (
              sections.map((section) => (
                <section key={section.key} className="space-y-2">
                  <div className="flex items-center gap-1.5 px-0.5">
                    {section.icon}
                    <h4 className="text-[11.5px] font-semibold text-slate-300 tracking-wide">
                      {section.title}
                    </h4>
                    <span className="text-[10.5px] font-mono text-slate-500 tabular-nums">
                      ({section.items.length})
                    </span>
                  </div>
                  <div className="space-y-2">
                    {section.items.map(renderCard)}
                  </div>
                </section>
              ))
            ) : (
              <div className="space-y-2">{visibleItems.map(renderCard)}</div>
            )}
          </div>
        </div>
      )}
    </SlideDrawer>
  );
};
