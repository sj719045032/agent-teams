import type {
  AttentionApprovalKind as AttentionApprovalKindType,
  AttentionCategory as AttentionCategoryType,
  AttentionCounts,
  AttentionInboxSnapshot,
  AttentionItem,
  AttentionPrimaryAction as AttentionPrimaryActionType,
  PendingApproval,
} from "../types";
import type { AppState } from "./appStoreTypes";

/**
 * Strongly-typed enum constants & canonical selectors for the backend-computed
 * Needs Attention inbox (`AGENTS.md §1.2, §1.6`).
 */
export const AttentionCategory = {
  PendingApproval: "pending_approval",
  VerificationExhausted: "verification_exhausted",
  ReadyForDelivery: "ready_for_delivery",
} as const satisfies Record<string, AttentionCategoryType>;

export type AttentionCategory =
  (typeof AttentionCategory)[keyof typeof AttentionCategory];

export const AttentionApprovalKind = {
  Approval: "approval",
  Question: "question",
  WorkflowGate: "workflow_gate",
} as const satisfies Record<string, AttentionApprovalKindType>;

export type AttentionApprovalKind =
  (typeof AttentionApprovalKind)[keyof typeof AttentionApprovalKind];

export const AttentionPrimaryAction = {
  ResolveApproval: "resolve_approval",
  InspectVerification: "inspect_verification",
  ReviewAndDeliver: "review_and_deliver",
} as const satisfies Record<string, AttentionPrimaryActionType>;

export type AttentionPrimaryAction =
  (typeof AttentionPrimaryAction)[keyof typeof AttentionPrimaryAction];

export type AttentionFilter = "all" | AttentionCategory;

export const EMPTY_ATTENTION_COUNTS: AttentionCounts = Object.freeze({
  total: 0,
  pendingApprovals: 0,
  verificationExhausted: 0,
  readyForDelivery: 0,
});

export const EMPTY_ATTENTION_INBOX: AttentionInboxSnapshot = Object.freeze({
  counts: EMPTY_ATTENTION_COUNTS,
  items: [],
});

export function isAttentionPendingApproval(
  item: Pick<AttentionItem, "category">
): boolean {
  return item.category === AttentionCategory.PendingApproval;
}

export function isAttentionVerificationExhausted(
  item: Pick<AttentionItem, "category">
): boolean {
  return item.category === AttentionCategory.VerificationExhausted;
}

export function isAttentionReadyForDelivery(
  item: Pick<AttentionItem, "category">
): boolean {
  return item.category === AttentionCategory.ReadyForDelivery;
}

export function isAttentionWorkflowGate(
  item: Pick<AttentionItem, "approvalKind">
): boolean {
  return item.approvalKind === AttentionApprovalKind.WorkflowGate;
}

export function isAttentionQuestion(
  item: Pick<AttentionItem, "approvalKind">
): boolean {
  return item.approvalKind === AttentionApprovalKind.Question;
}

export function isAttentionPermissionApproval(
  item: Pick<AttentionItem, "approvalKind">
): boolean {
  return item.approvalKind === AttentionApprovalKind.Approval;
}

function classifyFallbackApprovalKind(
  approval: PendingApproval
): AttentionApprovalKind {
  if (
    approval.interactionType === "workflow_gate" ||
    approval.kind === "workflow_gate"
  ) {
    return AttentionApprovalKind.WorkflowGate;
  }
  if (
    approval.interactionType === "question" ||
    approval.kind === "question"
  ) {
    return AttentionApprovalKind.Question;
  }
  return AttentionApprovalKind.Approval;
}

function buildFallbackPendingApprovalItems(
  approvals: PendingApproval[]
): AttentionInboxSnapshot {
  if (approvals.length === 0) return EMPTY_ATTENTION_INBOX;
  const items: AttentionItem[] = [...approvals]
    .sort((a, b) => a.createdAt - b.createdAt)
    .map((a) => ({
      id: `approval:${a.approvalId}`,
      category: AttentionCategory.PendingApproval,
      priority: 0,
      primaryAction: AttentionPrimaryAction.ResolveApproval,
      approvalId: a.approvalId,
      approvalKind: classifyFallbackApprovalKind(a),
      taskId: a.taskId || null,
      teamId: null,
      teamTitle: null,
      memberName: null,
      workflowRunId: a.workflowRunId ?? null,
      workflowStepId: a.workflowStepId ?? null,
      projectId: "",
      projectName: a.projectName,
      title: a.taskTitle,
      summary: a.title,
      detail: a.detail && a.detail !== a.title ? a.detail : null,
      provider: a.provider || null,
      branchName: null,
      prUrl: null,
      diffFilesCount: 0,
      diffAdditions: 0,
      diffDeletions: 0,
      verifyRetriesUsed: 0,
      maxAutoVerifyRetries: 0,
      latestReceiptPassed: null,
      latestReceiptExitCode: null,
      latestReceiptCommand: null,
      hasVerifyCommand: false,
      canMergeLocally: false,
      canCreatePr: false,
      createdAt: a.createdAt,
      updatedAt: a.createdAt,
    }));
  return {
    counts: {
      total: items.length,
      pendingApprovals: items.length,
      verificationExhausted: 0,
      readyForDelivery: 0,
    },
    items,
  };
}

/**
 * Selects the canonical Needs Attention inbox snapshot.
 * Uses the backend single-source-of-truth `state.attentionInbox` whenever hydrated,
 * falling back to live `pendingApprovals` only during initial pre-hydration boot.
 */
export function selectAttentionInbox(state: AppState): AttentionInboxSnapshot {
  if (state.attentionInbox !== null) {
    return state.attentionInbox;
  }
  return buildFallbackPendingApprovalItems(state.pendingApprovals);
}

export function selectAttentionItems(state: AppState): AttentionItem[] {
  return selectAttentionInbox(state).items;
}

export function selectAttentionCounts(state: AppState): AttentionCounts {
  return selectAttentionInbox(state).counts;
}

export function selectAttentionBadgeCount(state: AppState): number {
  return selectAttentionInbox(state).counts.total;
}

export function selectHasUrgentAttention(counts: AttentionCounts): boolean {
  return counts.pendingApprovals > 0 || counts.verificationExhausted > 0;
}

export function selectAttentionItemsByCategory(
  items: AttentionItem[],
  filter: AttentionFilter
): AttentionItem[] {
  if (filter === "all") return items;
  return items.filter((item) => item.category === filter);
}

export interface GroupedAttentionItems {
  pendingApprovals: AttentionItem[];
  verificationExhausted: AttentionItem[];
  readyForDelivery: AttentionItem[];
}

export function selectAttentionGroups(
  items: AttentionItem[]
): GroupedAttentionItems {
  const pendingApprovals: AttentionItem[] = [];
  const verificationExhausted: AttentionItem[] = [];
  const readyForDelivery: AttentionItem[] = [];

  for (const item of items) {
    if (isAttentionPendingApproval(item)) {
      pendingApprovals.push(item);
    } else if (isAttentionVerificationExhausted(item)) {
      verificationExhausted.push(item);
    } else if (isAttentionReadyForDelivery(item)) {
      readyForDelivery.push(item);
    }
  }

  return {
    pendingApprovals,
    verificationExhausted,
    readyForDelivery,
  };
}

/** Recomputes category counts from an item list (used by optimistic store removals). */
export function computeAttentionCounts(items: AttentionItem[]): AttentionCounts {
  let pendingApprovals = 0;
  let verificationExhausted = 0;
  let readyForDelivery = 0;
  for (const item of items) {
    if (isAttentionPendingApproval(item)) pendingApprovals++;
    else if (isAttentionVerificationExhausted(item)) verificationExhausted++;
    else if (isAttentionReadyForDelivery(item)) readyForDelivery++;
  }
  return {
    total: items.length,
    pendingApprovals,
    verificationExhausted,
    readyForDelivery,
  };
}
