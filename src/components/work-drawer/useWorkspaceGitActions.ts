import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  CreatePrResult,
  DiffResult,
  TaskGitContext,
  WorkspaceDeliverable,
} from "../../types";
import { api } from "../../lib/api";
import { appStoreActions } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { computeDeliverableGitCapabilities } from "./types";

interface UseWorkspaceGitActionsParams {
  deliverable: WorkspaceDeliverable | null;
  activeDiffTab: boolean;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onRefreshDeliverables?: () => void;
  setFeedback?: (fb: { type: "ok" | "err"; text: string } | null) => void;
}

export function useWorkspaceGitActions({
  deliverable,
  activeDiffTab,
  onQuickMerge,
  onRefreshDeliverables,
  setFeedback,
}: UseWorkspaceGitActionsParams) {
  const { t } = useI18n();
  const ownerTaskId = deliverable?.ownerTaskId ?? null;
  const [diff, setDiff] = useState<DiffResult | null>(null);
  const [diffLoading, setDiffLoading] = useState(false);
  const [creatingPr, setCreatingPr] = useState(false);
  const [updatingPr, setUpdatingPr] = useState(false);
  const [prResult, setPrResult] = useState<CreatePrResult | null>(null);
  const [gitCtx, setGitCtx] = useState<TaskGitContext | null>(
    deliverable?.gitContext ?? null
  );
  const [merging, setMerging] = useState(false);
  const [delivering, setDelivering] = useState(false);
  const [pushing, setPushing] = useState(false);
  const [cleaning, setCleaning] = useState(false);

  const gitCtxReqSeqRef = useRef(0);
  const diffReqSeqRef = useRef(0);
  const prevOwnerIdRef = useRef(ownerTaskId);

  const reportFeedback = useCallback(
    (fb: { type: "ok" | "err"; text: string } | null) => {
      if (setFeedback) {
        setFeedback(fb);
      } else if (fb) {
        appStoreActions.pushToast({
          type: fb.type === "ok" ? "success" : "error",
          text: fb.text,
        });
      }
    },
    [setFeedback]
  );

  useEffect(() => {
    if (deliverable?.gitContext) {
      setGitCtx(deliverable.gitContext);
    }
  }, [deliverable?.gitContext]);

  const loadGitContext = useCallback(async () => {
    if (!ownerTaskId) return;
    const reqSeq = ++gitCtxReqSeqRef.current;
    try {
      const ctx = await api.getTaskGitContext(ownerTaskId);
      if (reqSeq !== gitCtxReqSeqRef.current) return;
      setGitCtx(ctx);
    } catch {
      if (reqSeq !== gitCtxReqSeqRef.current) return;
      setGitCtx(null);
    }
  }, [ownerTaskId]);

  const loadDiff = useCallback(async () => {
    if (!ownerTaskId) return;
    const reqSeq = ++diffReqSeqRef.current;
    setDiffLoading(true);
    try {
      const res = await api.getTaskDiff(ownerTaskId);
      if (reqSeq !== diffReqSeqRef.current) return;
      setDiff(res);
    } catch {
      if (reqSeq !== diffReqSeqRef.current) return;
      setDiff(null);
    } finally {
      if (reqSeq === diffReqSeqRef.current) setDiffLoading(false);
    }
  }, [ownerTaskId]);

  useEffect(() => {
    if (prevOwnerIdRef.current !== ownerTaskId) {
      prevOwnerIdRef.current = ownerTaskId;
      diffReqSeqRef.current += 1;
      setDiff(null);
      setDiffLoading(false);
      setPrResult(null);
      setGitCtx(deliverable?.gitContext ?? null);
    }
  }, [ownerTaskId, deliverable?.gitContext]);

  useEffect(() => {
    if (!ownerTaskId) return;
    void loadGitContext();
  }, [loadGitContext, ownerTaskId, deliverable?.ownerStatus, deliverable?.prUrl]);

  useEffect(() => {
    if (activeDiffTab && ownerTaskId) {
      void loadDiff();
    }
  }, [activeDiffTab, loadDiff, ownerTaskId, deliverable?.ownerStatus]);

  const caps = useMemo(() => {
    if (!deliverable) {
      return {
        effectiveBaseBranch: "HEAD",
        hasRemote: true,
        activePrUrl: null,
        isPrMerged: false,
        isBranchMerged: false,
        isLocallyMerged: false,
        hasFeatureBranch: false,
        hasAnyChanges: false,
        hasUnmergedChanges: false,
        canCreatePr: false,
        canMerge: false,
        canDirectPush: false,
        pushTargetBranch: "HEAD",
      };
    }
    return computeDeliverableGitCapabilities(deliverable, {
      gitCtx,
      diff,
      prResult,
    });
  }, [deliverable, gitCtx, diff, prResult]);

  const refreshAll = useCallback(() => {
    void loadDiff();
    void loadGitContext();
    onRefreshDeliverables?.();
  }, [loadDiff, loadGitContext, onRefreshDeliverables]);

  const handleDirectPush = useCallback(async () => {
    if (!ownerTaskId) return;
    setPushing(true);
    reportFeedback(null);
    try {
      const res = await api.pushTaskBranch(ownerTaskId);
      reportFeedback({ type: "ok", text: res.message });
      refreshAll();
    } catch (e) {
      reportFeedback({ type: "err", text: String(e) });
    } finally {
      setPushing(false);
    }
  }, [ownerTaskId, refreshAll, reportFeedback]);

  const handleCreatePr = useCallback(
    async (options: { title: string; draft: boolean; baseBranch: string }) => {
      if (!ownerTaskId) return;
      setCreatingPr(true);
      reportFeedback(null);
      try {
        const res = await api.createTaskPr(ownerTaskId, {
          title: options.title,
          draft: options.draft,
          baseBranch:
            options.baseBranch && options.baseBranch !== "HEAD"
              ? options.baseBranch
              : undefined,
        });
        setPrResult(res);
        if (res.prUrl) api.openExternalUrl(res.prUrl).catch(() => {});
        refreshAll();
      } catch (e) {
        reportFeedback({ type: "err", text: String(e) });
      } finally {
        setCreatingPr(false);
      }
    },
    [ownerTaskId, refreshAll, reportFeedback]
  );

  const handleUpdatePr = useCallback(
    async (commitMessage?: string) => {
      if (!ownerTaskId) return;
      setUpdatingPr(true);
      reportFeedback(null);
      try {
        const res = await api.updateTaskPr(ownerTaskId, commitMessage);
        reportFeedback({ type: "ok", text: res.message });
        refreshAll();
      } catch (e) {
        reportFeedback({ type: "err", text: String(e) });
      } finally {
        setUpdatingPr(false);
      }
    },
    [ownerTaskId, refreshAll, reportFeedback]
  );

  const handleMerge = useCallback(async () => {
    if (!ownerTaskId) return;
    setMerging(true);
    reportFeedback(null);
    try {
      await onQuickMerge(ownerTaskId);
      refreshAll();
    } finally {
      setMerging(false);
    }
  }, [ownerTaskId, onQuickMerge, refreshAll, reportFeedback]);

  const handleAtomicMergeAndCleanup = useCallback(async () => {
    if (!ownerTaskId || delivering) return;
    setDelivering(true);
    reportFeedback(null);
    try {
      const outcome = await api.deliverTask(
        ownerTaskId,
        "merge_and_cleanup",
        true
      );
      if (outcome.downgradedReason) {
        const msg = t("delivery.downgradedNotice", {
          reason: outcome.downgradedReason,
        });
        reportFeedback({ type: "err", text: msg });
        appStoreActions.pushToast({ type: "info", text: msg });
      } else if (outcome.merged) {
        const msg = outcome.cleanedUp
          ? t("delivery.mergedAndCleanedToast")
          : t("delivery.mergedOnlyToast");
        reportFeedback({ type: "ok", text: msg });
        appStoreActions.pushToast({ type: "success", text: msg });
      }
      refreshAll();
    } catch (e) {
      reportFeedback({ type: "err", text: String(e) });
      appStoreActions.pushToast({ type: "error", text: String(e) });
    } finally {
      setDelivering(false);
    }
  }, [delivering, ownerTaskId, refreshAll, reportFeedback, t]);

  const handleCleanupWorktree = useCallback(async () => {
    if (!ownerTaskId) return;
    setCleaning(true);
    reportFeedback(null);
    try {
      const msg = await api.cleanupTaskWorktree(ownerTaskId, true);
      reportFeedback({ type: "ok", text: msg });
      refreshAll();
    } catch (e) {
      reportFeedback({ type: "err", text: String(e) });
    } finally {
      setCleaning(false);
    }
  }, [ownerTaskId, refreshAll, reportFeedback]);

  return {
    diff,
    diffLoading,
    creatingPr,
    updatingPr,
    prResult,
    dismissPrResult: () => setPrResult(null),
    gitCtx,
    merging,
    delivering,
    pushing,
    cleaning,
    ...caps,
    loadDiff,
    loadGitContext,
    handleDirectPush,
    handleCreatePr,
    handleUpdatePr,
    handleMerge,
    handleAtomicMergeAndCleanup,
    handleCleanupWorktree,
  };
}
