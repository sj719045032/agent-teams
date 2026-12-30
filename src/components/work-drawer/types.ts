import type {
  CreatePrResult,
  DiffResult,
  Task,
  TaskGitContext,
  TeamDetail,
  WorkspaceDeliverable,
  WorkspaceParticipant,
} from "../../types";
import {
  isTaskDone,
  isTaskRunning,
  isTaskStandby,
  isTeamActive,
} from "../../utils/status";
import { isTeamRunning } from "../../store/appStore";

export type WorkDrawerTab = "summary" | "board" | "timeline" | "swarm" | "diff";

export type ActiveWorkDrawer =
  | { kind: "task"; taskId: string; tab?: WorkDrawerTab; navSeq?: number }
  | {
      kind: "team";
      teamId: string;
      memberId?: string | null;
      tab?: WorkDrawerTab;
      navSeq?: number;
    }
  | null;

/**
 * Single shared fallback policy for selecting the default team member when `memberId`
 * is unset (used by both `App.tsx` event fetching and `TeamWorkDrawerView` timeline).
 */
export function resolveDefaultTeamMemberId(members: Task[]): string | null {
  if (members.length === 0) return null;
  const running = members.find((m) => isTaskRunning(m));
  return (running ?? members[0]).id;
}

/**
 * Computes the initial tab when explicitly opening a team in `WorkDrawer`.
 */
export function resolveDefaultTeamTab(
  teamDetail: TeamDetail | null,
  initialTab?: WorkDrawerTab,
  initialMemberId?: string | null
): WorkDrawerTab {
  if (initialTab) return initialTab;
  if (initialMemberId) return "timeline";
  if (teamDetail) {
    const hasConclusion =
      Boolean(teamDetail.team.conclusionMarkdown?.trim()) &&
      Boolean(teamDetail.team.conclusionSource) &&
      teamDetail.team.conclusionSource !== "none";
    if (hasConclusion || (!isTeamRunning(teamDetail) && !isTeamActive(teamDetail))) {
      return "summary";
    }
  }
  return "board";
}

/**
 * Pure tab transition rule when switching between Overview (`null`) and a specific member
 * inside `TeamWorkDrawerView`:
 * - Switching to a member from `board` / `summary` navigates to `timeline`; staying on `diff`
 *   (or `timeline`/`swarm`) preserves the user's current tab.
 * - Switching to Overview (`null`) from `timeline` / `swarm` returns to `summary`; staying on
 *   `board` / `diff` / `summary` preserves the user's current tab.
 */
export function computeTabOnMemberSwitch(
  currentTab: WorkDrawerTab,
  nextMemberId: string | null
): WorkDrawerTab {
  if (nextMemberId) {
    return currentTab === "board" || currentTab === "summary"
      ? "timeline"
      : currentTab;
  }
  return currentTab === "timeline" || currentTab === "swarm"
    ? "summary"
    : currentTab;
}

export interface DeliverableGitCapabilities {
  effectiveBaseBranch: string;
  hasRemote: boolean;
  activePrUrl: string | null;
  isPrMerged: boolean;
  isBranchMerged: boolean;
  isLocallyMerged: boolean;
  hasFeatureBranch: boolean;
  hasAnyChanges: boolean;
  hasUnmergedChanges: boolean;
  canCreatePr: boolean;
  canMerge: boolean;
  canDirectPush: boolean;
  pushTargetBranch: string;
}

/**
 * Pure single-source-of-truth capability calculator for a [`WorkspaceDeliverable`].
 * Operates strictly on the authoritative workspace owner (`ownerTaskId`, `isolationType`,
 * `branchName`, `prUrl`, `ownerStatus`), never disabled just because the user is currently
 * inspecting a `shared` or `read_only` team member.
 */
export function computeDeliverableGitCapabilities(
  deliverable: WorkspaceDeliverable,
  opts?: {
    gitCtx?: TaskGitContext | null;
    diff?: DiffResult | null;
    prResult?: CreatePrResult | null;
  }
): DeliverableGitCapabilities {
  const gitCtx = opts?.gitCtx ?? deliverable.gitContext ?? null;
  const diff = opts?.diff ?? null;
  const prResult = opts?.prResult ?? null;

  const ownerStatusLike = { status: deliverable.ownerStatus };
  const isRunning = isTaskRunning(ownerStatusLike);
  const isStandby = isTaskStandby(ownerStatusLike);
  const isDone = isTaskDone(ownerStatusLike);

  const effectiveBaseBranch =
    deliverable.baseBranch || gitCtx?.defaultBaseBranch || "HEAD";
  const hasRemote = gitCtx ? gitCtx.hasRemote : true;
  const activePrUrl =
    prResult && !prResult.usedFallbackUrl
      ? prResult.prUrl
      : deliverable.prUrl || null;
  const isPrMerged = gitCtx?.prState === "merged";
  const isBranchMerged = gitCtx
    ? Boolean(gitCtx.branchMerged)
    : diff?.scope === "merged_branch";
  const isLocallyMerged = !isPrMerged && isBranchMerged;

  const hasFeatureBranch = Boolean(
    deliverable.branchName && deliverable.branchName !== effectiveBaseBranch
  );
  const hasPersistedDiff =
    deliverable.diffFilesCount > 0 ||
    deliverable.diffAdditions > 0 ||
    deliverable.diffDeletions > 0;
  const hasAnyChanges = hasPersistedDiff || (diff?.files?.length ?? 0) > 0;
  const hasUnmergedChanges = hasAnyChanges && !isBranchMerged && !isPrMerged;

  const canCreatePr =
    deliverable.isolationType === "worktree" &&
    !isRunning &&
    !isBranchMerged &&
    !isPrMerged &&
    hasFeatureBranch &&
    (hasUnmergedChanges || isDone);

  const canMerge =
    deliverable.isolationType === "worktree" &&
    !isRunning &&
    hasUnmergedChanges;

  const canDirectPush =
    hasRemote &&
    !isRunning &&
    !isStandby &&
    !canCreatePr &&
    deliverable.isolationType === "direct";

  const pushTargetBranch = deliverable.branchName || effectiveBaseBranch;

  return {
    effectiveBaseBranch,
    hasRemote,
    activePrUrl,
    isPrMerged,
    isBranchMerged,
    isLocallyMerged,
    hasFeatureBranch,
    hasAnyChanges,
    hasUnmergedChanges,
    canCreatePr,
    canMerge,
    canDirectPush,
    pushTargetBranch,
  };
}

function normalizeWorkdirKey(raw: string): string {
  return raw.trim().replace(/\/+$/, "");
}

function ownerPriorityRank(task: Task): number {
  const isRo = task.accessMode === "read_only";
  if (!isRo && task.isolationType === "worktree") return 0;
  if (!isRo && task.isolationType === "direct") return 1;
  if (!isRo) return 2;
  return 3;
}

/**
 * Synchronous deterministic mirror of backend `WorkspaceDeliverableService` used for
 * immediate initial render & SSR tests before `api.getTeamWorkspaces` resolves.
 */
export function deriveDeliverablesFromTasks(
  members: Task[]
): WorkspaceDeliverable[] {
  if (members.length === 0) return [];
  const hasWritable = members.some((m) => m.accessMode !== "read_only");
  const primary = hasWritable
    ? members.filter((m) => m.accessMode !== "read_only")
    : members;
  const roOnly = hasWritable
    ? members.filter((m) => m.accessMode === "read_only")
    : [];

  const order: string[] = [];
  const groups = new Map<string, Task[]>();
  for (const m of primary) {
    const key = `${m.projectId}::${normalizeWorkdirKey(m.workdir)}`;
    if (!groups.has(key)) {
      order.push(key);
      groups.set(key, []);
    }
    groups.get(key)!.push(m);
  }

  return order.map((key) => {
    const group = [...(groups.get(key) ?? [])].sort((a, b) => {
      const rDiff = ownerPriorityRank(a) - ownerPriorityRank(b);
      if (rDiff !== 0) return rDiff;
      return a.createdAt - b.createdAt;
    });
    const owner = group[0];
    const groupIds = new Set(group.map((t) => t.id));
    const ownerDirKey = normalizeWorkdirKey(owner.workdir);

    const mountedRo = roOnly.filter((ro) => {
      if (ro.mountedTaskIds && ro.mountedTaskIds.length > 0) {
        return ro.mountedTaskIds.some((id) => groupIds.has(id));
      }
      const roDirKey = normalizeWorkdirKey(ro.workdir);
      return (
        (ownerDirKey !== "" && roDirKey === ownerDirKey) ||
        ro.isolationType !== "worktree"
      );
    });

    const seen = new Set<string>();
    const participants: WorkspaceParticipant[] = [];
    for (const t of group) {
      if (seen.has(t.id)) continue;
      seen.add(t.id);
      participants.push({
        taskId: t.id,
        memberName: t.memberName?.trim() || t.title,
        provider: t.provider || "agy",
        status: t.status,
        access:
          t.accessMode === "read_only"
            ? "mounted_ro"
            : t.id === owner.id
            ? "owner_rw"
            : "shared_rw",
      });
    }
    for (const ro of mountedRo) {
      if (seen.has(ro.id)) continue;
      seen.add(ro.id);
      participants.push({
        taskId: ro.id,
        memberName: ro.memberName?.trim() || ro.title,
        provider: ro.provider || "agy",
        status: ro.status,
        access: "mounted_ro",
      });
    }

    return {
      workspaceKey: key,
      projectId: owner.projectId,
      projectName: owner.projectName,
      projectPath: owner.workdir,
      ownerTaskId: owner.id,
      ownerMemberName: owner.memberName?.trim() || owner.title,
      ownerStatus: owner.status,
      isolationType: owner.isolationType,
      workdir: owner.workdir,
      branchName: owner.branchName,
      baseBranch: owner.baseBranch,
      prUrl: owner.prUrl ?? null,
      diffFilesCount: owner.diffFilesCount,
      diffAdditions: owner.diffAdditions,
      diffDeletions: owner.diffDeletions,
      gitContext: null,
      latestVerification: null,
      ciState: null,
      participants,
    };
  });
}
