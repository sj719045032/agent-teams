import { useCallback, useEffect, useRef, useState } from "react";
import type {
  CreatePrResult,
  DiffResult,
  Task,
  TaskGitContext,
} from "../../types";
import { api } from "../../lib/api";
import { appStoreActions } from "../../store/appStore";
import { useI18n } from "../../i18n";

interface UseTaskGitActionsParams {
  task: Task;
  isRunning: boolean;
  isStandby: boolean;
  isDone: boolean;
  hasDiff: boolean;
  activeDiffTab: boolean;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  setFeedback: (fb: { type: "ok" | "err"; text: string } | null) => void;
}

export function useTaskGitActions({
  task,
  isRunning,
  isStandby,
  isDone,
  hasDiff,
  activeDiffTab,
  onQuickMerge,
  setFeedback,
}: UseTaskGitActionsParams) {
  const { t } = useI18n();
  const [diff, setDiff] = useState<DiffResult | null>(null);
  const [diffLoading, setDiffLoading] = useState(false);
  const [creatingPr, setCreatingPr] = useState(false);
  const [updatingPr, setUpdatingPr] = useState(false);
  const [prResult, setPrResult] = useState<CreatePrResult | null>(null);
  const [gitCtx, setGitCtx] = useState<TaskGitContext | null>(null);
  const [merging, setMerging] = useState(false);
  const [delivering, setDelivering] = useState(false);
  const [pushing, setPushing] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const gitCtxReqSeqRef = useRef(0);
  const diffReqSeqRef = useRef(0);
  const prevTaskIdRef = useRef(task.id);

  const loadGitContext = useCallback(async () => {
    const reqSeq = ++gitCtxReqSeqRef.current;
    try {
      const ctx = await api.getTaskGitContext(task.id);
      if (reqSeq !== gitCtxReqSeqRef.current) return;
      setGitCtx(ctx);
    } catch {
      if (reqSeq !== gitCtxReqSeqRef.current) return;
      setGitCtx(null);
    }
  }, [task.id]);

  const loadDiff = useCallback(async () => {
    const reqSeq = ++diffReqSeqRef.current;
    setDiffLoading(true);
    try {
      const res = await api.getTaskDiff(task.id);
      if (reqSeq !== diffReqSeqRef.current) return;
      setDiff(res);
    } catch {
      if (reqSeq !== diffReqSeqRef.current) return;
      setDiff(null);
    } finally {
      if (reqSeq === diffReqSeqRef.current) setDiffLoading(false);
    }
  }, [task.id]);

  useEffect(() => {
    if (prevTaskIdRef.current !== task.id) {
      prevTaskIdRef.current = task.id;
      diffReqSeqRef.current += 1;
      setDiff(null);
      setDiffLoading(false);
      setPrResult(null);
      setGitCtx(null);
    }
  }, [task.id]);

  useEffect(() => {
    void loadGitContext();
  }, [loadGitContext, task.status, task.prUrl]);

  useEffect(() => {
    if (activeDiffTab) void loadDiff();
  }, [activeDiffTab, loadDiff, task.status]);

  const effectiveBaseBranch =
    task.baseBranch || gitCtx?.defaultBaseBranch || "HEAD";
  const hasRemote = gitCtx ? gitCtx.hasRemote : true;
  const activePrUrl =
    prResult && !prResult.usedFallbackUrl
      ? prResult.prUrl
      : task.prUrl || null;
  const isPrMerged = gitCtx?.prState === "merged";
  const isBranchMerged = gitCtx
    ? Boolean(gitCtx.branchMerged)
    : diff?.scope === "merged_branch";
  const isLocallyMerged = !isPrMerged && isBranchMerged;

  const hasFeatureBranch = Boolean(
    task.branchName && task.branchName !== effectiveBaseBranch
  );
  const hasAnyChanges = hasDiff || (diff?.files?.length ?? 0) > 0;
  const hasUnmergedChanges = hasAnyChanges && !isBranchMerged && !isPrMerged;
  const canCreatePr =
    task.isolationType === "worktree" &&
    !isRunning &&
    !isBranchMerged &&
    !isPrMerged &&
    hasFeatureBranch &&
    (hasUnmergedChanges || isDone);
  const canMerge =
    task.isolationType === "worktree" && !isRunning && hasUnmergedChanges;
  const canDirectPush =
    hasRemote &&
    !isRunning &&
    !isStandby &&
    !canCreatePr &&
    task.isolationType === "direct";
  const pushTargetBranch = task.branchName || effectiveBaseBranch;

  const handleDirectPush = async () => {
    setPushing(true);
    setFeedback(null);
    try {
      const res = await api.pushTaskBranch(task.id);
      setFeedback({ type: "ok", text: res.message });
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setPushing(false);
    }
  };

  const handleCreatePr = async (options: {
    title: string;
    draft: boolean;
    baseBranch: string;
  }) => {
    setCreatingPr(true);
    setFeedback(null);
    try {
      const res = await api.createTaskPr(task.id, {
        title: options.title,
        draft: options.draft,
        baseBranch:
          options.baseBranch && options.baseBranch !== "HEAD"
            ? options.baseBranch
            : undefined,
      });
      setPrResult(res);
      if (res.prUrl) api.openExternalUrl(res.prUrl).catch(() => {});
      void loadDiff();
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setCreatingPr(false);
    }
  };

  const handleUpdatePr = async (commitMessage?: string) => {
    setUpdatingPr(true);
    setFeedback(null);
    try {
      const res = await api.updateTaskPr(task.id, commitMessage);
      setFeedback({ type: "ok", text: res.message });
      void loadDiff();
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setUpdatingPr(false);
    }
  };

  const handleMerge = async () => {
    setMerging(true);
    setFeedback(null);
    try {
      await onQuickMerge(task.id);
      void loadDiff();
      void loadGitContext();
    } finally {
      setMerging(false);
    }
  };

  const handleAtomicMergeAndCleanup = async () => {
    if (delivering) return;
    setDelivering(true);
    setFeedback(null);
    try {
      const outcome = await api.deliverTask(task.id, "merge_and_cleanup", true);
      if (outcome.downgradedReason) {
        const msg = t("delivery.downgradedNotice", {
          reason: outcome.downgradedReason,
        });
        setFeedback({ type: "err", text: msg });
        appStoreActions.pushToast({ type: "info", text: msg });
      } else if (outcome.merged) {
        const msg = outcome.cleanedUp
          ? t("delivery.mergedAndCleanedToast")
          : t("delivery.mergedOnlyToast");
        setFeedback({ type: "ok", text: msg });
        appStoreActions.pushToast({ type: "success", text: msg });
      }
      void loadDiff();
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
      appStoreActions.pushToast({ type: "error", text: String(e) });
    } finally {
      setDelivering(false);
    }
  };

  const handleCleanupWorktree = async () => {
    setCleaning(true);
    setFeedback(null);
    try {
      const msg = await api.cleanupTaskWorktree(task.id, true);
      setFeedback({ type: "ok", text: msg });
      void loadDiff();
      void loadGitContext();
    } catch (e) {
      setFeedback({ type: "err", text: String(e) });
    } finally {
      setCleaning(false);
    }
  };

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
    effectiveBaseBranch,
    hasRemote,
    activePrUrl,
    isPrMerged,
    isBranchMerged,
    isLocallyMerged,
    canCreatePr,
    canMerge,
    canDirectPush,
    pushTargetBranch,
    loadGitContext,
    loadDiff,
    handleDirectPush,
    handleCreatePr,
    handleUpdatePr,
    handleMerge,
    handleAtomicMergeAndCleanup,
    handleCleanupWorktree,
  };
}
