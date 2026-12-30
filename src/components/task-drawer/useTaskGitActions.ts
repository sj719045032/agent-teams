import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  CreatePrResult,
  DiffResult,
  Task,
  TaskGitContext,
} from "../../types";
import { api } from "../../lib/api";
import { appStoreActions, useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { isTaskDone, isTaskRunning, isTaskStandby } from "../../utils/status";
import {
  isFeatureBranchIsolation,
  taskHasCodeDiff,
} from "../../utils/closureSafety";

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
  const teamMembers = useAppStore((s) =>
    task.teamId
      ? s.teams.find((tm) => tm.team.id === task.teamId)?.members
      : undefined
  );
  // Resolve authoritative writable owner when inspecting a `shared` / `read_only` team member
  // so Git context, Diff, PR, Merge, and Cleanup actions remain available and target the owner.
  const effectiveTask = useMemo(() => {
    if (
      task.isolationType !== "shared" &&
      task.accessMode !== "read_only"
    ) {
      return task;
    }
    if (!teamMembers || teamMembers.length === 0) return task;
    const norm = task.workdir.trim().replace(/\/+$/, "");
    const sameDirOwner = teamMembers.find(
      (m) =>
        m.id !== task.id &&
        m.accessMode !== "read_only" &&
        isFeatureBranchIsolation(m.isolationType) &&
        m.workdir.trim().replace(/\/+$/, "") === norm
    );
    if (sameDirOwner) return sameDirOwner;
    const sameDirWritable = teamMembers.find(
      (m) =>
        m.id !== task.id &&
        m.accessMode !== "read_only" &&
        m.workdir.trim().replace(/\/+$/, "") === norm
    );
    if (sameDirWritable) return sameDirWritable;
    return task;
  }, [task, teamMembers]);

  const targetTaskId = effectiveTask.id;
  const targetIsRunning =
    effectiveTask.id === task.id ? isRunning : isTaskRunning(effectiveTask);
  const targetIsStandby =
    effectiveTask.id === task.id ? isStandby : isTaskStandby(effectiveTask);
  const targetIsDone =
    effectiveTask.id === task.id ? isDone : isTaskDone(effectiveTask);
  const targetHasDiff =
    effectiveTask.id === task.id ? hasDiff : taskHasCodeDiff(effectiveTask);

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
  const prevTaskIdRef = useRef(targetTaskId);

  const loadGitContext = useCallback(async () => {
    const reqSeq = ++gitCtxReqSeqRef.current;
    try {
      const ctx = await api.getTaskGitContext(targetTaskId);
      if (reqSeq !== gitCtxReqSeqRef.current) return;
      setGitCtx(ctx);
    } catch {
      if (reqSeq !== gitCtxReqSeqRef.current) return;
      setGitCtx(null);
    }
  }, [targetTaskId]);

  const loadDiff = useCallback(async () => {
    const reqSeq = ++diffReqSeqRef.current;
    setDiffLoading(true);
    try {
      const res = await api.getTaskDiff(targetTaskId);
      if (reqSeq !== diffReqSeqRef.current) return;
      setDiff(res);
    } catch {
      if (reqSeq !== diffReqSeqRef.current) return;
      setDiff(null);
    } finally {
      if (reqSeq === diffReqSeqRef.current) setDiffLoading(false);
    }
  }, [targetTaskId]);

  useEffect(() => {
    if (prevTaskIdRef.current !== targetTaskId) {
      prevTaskIdRef.current = targetTaskId;
      diffReqSeqRef.current += 1;
      setDiff(null);
      setDiffLoading(false);
      setPrResult(null);
      setGitCtx(null);
    }
  }, [targetTaskId]);

  useEffect(() => {
    void loadGitContext();
  }, [loadGitContext, effectiveTask.status, effectiveTask.prUrl]);

  useEffect(() => {
    if (activeDiffTab) void loadDiff();
  }, [activeDiffTab, loadDiff, effectiveTask.status]);

  const effectiveBaseBranch =
    effectiveTask.baseBranch || gitCtx?.defaultBaseBranch || "HEAD";
  const hasRemote = gitCtx ? gitCtx.hasRemote : true;
  const activePrUrl =
    prResult && !prResult.usedFallbackUrl
      ? prResult.prUrl
      : effectiveTask.prUrl || null;
  const isPrMerged = gitCtx?.prState === "merged";
  const isBranchMerged = gitCtx
    ? Boolean(gitCtx.branchMerged)
    : diff?.scope === "merged_branch";
  const isLocallyMerged = !isPrMerged && isBranchMerged;

  const hasFeatureBranch = Boolean(
    effectiveTask.branchName && effectiveTask.branchName !== effectiveBaseBranch
  );
  const hasAnyChanges = targetHasDiff || (diff?.files?.length ?? 0) > 0;
  const hasUnmergedChanges = hasAnyChanges && !isBranchMerged && !isPrMerged;
  const ownsFeatureBranch = isFeatureBranchIsolation(effectiveTask.isolationType);
  const canCreatePr =
    ownsFeatureBranch &&
    !targetIsRunning &&
    !isBranchMerged &&
    !isPrMerged &&
    hasFeatureBranch &&
    (hasUnmergedChanges || targetIsDone);
  const canMerge =
    ownsFeatureBranch &&
    !targetIsRunning &&
    hasUnmergedChanges;
  const canDirectPush =
    hasRemote &&
    !targetIsRunning &&
    !targetIsStandby &&
    !canCreatePr &&
    effectiveTask.isolationType === "direct";
  const pushTargetBranch = effectiveTask.branchName || effectiveBaseBranch;

  const handleDirectPush = async () => {
    setPushing(true);
    setFeedback(null);
    try {
      const res = await api.pushTaskBranch(targetTaskId);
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
      const res = await api.createTaskPr(targetTaskId, {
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
      const res = await api.updateTaskPr(targetTaskId, commitMessage);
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
      await onQuickMerge(targetTaskId);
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
      const outcome = await api.deliverTask(
        targetTaskId,
        "merge_and_cleanup",
        true
      );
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
      const msg = await api.cleanupTaskWorktree(targetTaskId, true);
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
