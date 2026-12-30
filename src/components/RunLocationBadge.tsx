import React, { useMemo } from "react";
import { Folder, GitBranch } from "lucide-react";
import type { Task } from "../types";
import { isWorkspaceTask, useAppStore } from "../store/appStore";
import { useI18n } from "../i18n";
import type { TranslateFn } from "../i18n/types";

export type RunLocationKind = "direct" | "worktree" | "workspace";

export type RunLocationTaskLike = Pick<
  Task,
  "projectId" | "isolationType" | "workdir" | "branchName" | "baseBranch"
>;

export type PeerLocationTaskLike = Pick<
  Task,
  "id" | "isolationType" | "workdir" | "branchName" | "baseBranch"
>;

export interface ResolvedRunLocation {
  kind: RunLocationKind;
  isShared: boolean;
  branch: string | null;
  baseBranch: string | null;
  workdir: string;
}

export interface TeamRunLocationGroup {
  key: string;
  location: ResolvedRunLocation;
  memberNames: string[];
  representativeTask: Task;
}

/**
 * Normalizes filesystem paths for equality checks across trailing slashes and separators.
 */
export function normalizeWorkdirPath(raw: string): string {
  const trimmed = (raw || "").trim().replace(/\\/g, "/");
  if (!trimmed) return "";
  if (trimmed === "/") return "/";
  return trimmed.replace(/\/+$/, "");
}

/**
 * Formats a working directory path compactly for subtitles by collapsing
 * macOS/Linux home prefixes (`/Users/<name>/...`, `/home/<name>/...`) to `~/...`.
 * Always keep the exact raw path in tooltips and copy actions.
 */
export function formatCompactWorkdir(workdir: string): string {
  const trimmed = (workdir || "").trim();
  if (!trimmed) return "";
  return trimmed.replace(/^\/(?:Users|home)\/[^/]+(?=\/|$)/, "~");
}

/**
 * Single source of truth for classifying where a task executes:
 * - `worktree`: isolated git worktree on a dedicated feature branch
 * - `direct`: main project directory (in-place)
 * - `workspace`: built-in general non-git workspace (`__workspace__`)
 *
 * Also accurately resolves `isolationType === "shared"` (used when a team member
 * shares another member's workdir or a downstream task inherits an upstream workdir)
 * against the project's main path or sibling tasks.
 */
export function resolveTaskRunLocation(
  task: RunLocationTaskLike,
  options?: {
    projectPath?: string | null;
    peerTasks?: readonly PeerLocationTaskLike[];
  }
): ResolvedRunLocation {
  const rawIso = (task.isolationType || "").trim().toLowerCase();
  const workdir = (task.workdir || "").trim();
  const baseBranch = task.baseBranch?.trim() || null;
  const rawBranch = task.branchName?.trim() || null;

  if (isWorkspaceTask(task)) {
    return {
      kind: "workspace",
      isShared: rawIso === "shared",
      branch: rawBranch,
      baseBranch,
      workdir,
    };
  }

  if (rawIso === "worktree") {
    return {
      kind: "worktree",
      isShared: false,
      branch: rawBranch,
      baseBranch,
      workdir,
    };
  }

  if (rawIso === "main_branch") {
    return {
      kind: "direct",
      isShared: false,
      branch: rawBranch || baseBranch,
      baseBranch,
      workdir,
    };
  }

  if (rawIso === "shared") {
    const normWorkdir = normalizeWorkdirPath(workdir);
    const normProjectPath = normalizeWorkdirPath(options?.projectPath ?? "");
    let kind: RunLocationKind | null = null;

    if (normProjectPath && normWorkdir) {
      kind = normWorkdir === normProjectPath ? "direct" : "worktree";
    }

    if (!kind && normWorkdir && options?.peerTasks) {
      for (const peer of options.peerTasks) {
        const peerIso = (peer.isolationType || "").trim().toLowerCase();
        if (
          peerIso !== "worktree" &&
          peerIso !== "main_branch" &&
          peerIso !== "direct"
        ) {
          continue;
        }
        if (normalizeWorkdirPath(peer.workdir) === normWorkdir) {
          kind = peerIso === "worktree" ? "worktree" : "direct";
          break;
        }
      }
    }

    if (!kind) {
      if (rawBranch && baseBranch && rawBranch !== baseBranch) {
        kind = "worktree";
      } else if (/[\\/]worktrees[\\/]/i.test(workdir)) {
        kind = "worktree";
      } else {
        kind = "direct";
      }
    }

    const branch = rawBranch || (kind === "direct" ? baseBranch : null);
    return {
      kind,
      isShared: true,
      branch,
      baseBranch,
      workdir,
    };
  }

  const branch = rawBranch || baseBranch;
  return {
    kind: "direct",
    isShared: false,
    branch,
    baseBranch,
    workdir,
  };
}

/**
 * Deduplicates run locations across all members of a collaboration team so
 * shared-worktree teams show a single crisp location badge while cross-repo or
 * mixed-mode teams surface each distinct location clearly.
 */
export function summarizeTeamRunLocations(
  members: readonly Task[],
  projectPathById?: ReadonlyMap<string, string>
): TeamRunLocationGroup[] {
  const groups: TeamRunLocationGroup[] = [];
  const indexByKey = new Map<string, number>();

  for (const member of members) {
    const location = resolveTaskRunLocation(member, {
      projectPath: projectPathById?.get(member.projectId),
      peerTasks: members,
    });
    const normPath = normalizeWorkdirPath(location.workdir);
    const key = `${location.kind}::${location.branch ?? ""}::${normPath}`;
    const roleLabel = member.memberName
      ? `@${member.memberName}`
      : `@${member.id.slice(0, 6)}`;

    const existingIdx = indexByKey.get(key);
    if (existingIdx !== undefined) {
      const group = groups[existingIdx];
      if (!group.memberNames.includes(roleLabel)) {
        group.memberNames.push(roleLabel);
      }
      // Prefer the non-shared owner as representative task if present.
      if (group.location.isShared && !location.isShared) {
        group.location = location;
        group.representativeTask = member;
      }
    } else {
      indexByKey.set(key, groups.length);
      groups.push({
        key,
        location,
        memberNames: [roleLabel],
        representativeTask: member,
      });
    }
  }

  return groups;
}

export function getRunLocationKindLabel(
  kind: RunLocationKind,
  t: TranslateFn
): string {
  switch (kind) {
    case "worktree":
      return t("common.runLocation.worktree");
    case "workspace":
      return t("common.runLocation.workspace");
    default:
      return t("common.runLocation.direct");
  }
}

export function formatRunLocationLabel(
  location: ResolvedRunLocation,
  t: TranslateFn
): string {
  const base = getRunLocationKindLabel(location.kind, t);
  if (location.branch && location.kind !== "workspace") {
    return `${base} · ${location.branch}`;
  }
  return base;
}

export function buildRunLocationTooltip(
  location: ResolvedRunLocation,
  t: TranslateFn,
  prefix?: string
): string {
  const lines: string[] = [];
  if (prefix?.trim()) {
    lines.push(prefix.trim());
  }
  const modeLine =
    location.kind === "worktree"
      ? t("common.runLocation.tooltipWorktree")
      : location.kind === "workspace"
      ? t("common.runLocation.tooltipWorkspace")
      : t("common.runLocation.tooltipDirect");
  lines.push(
    location.isShared
      ? `${modeLine}${t("common.runLocation.tooltipSharedSuffix")}`
      : modeLine
  );
  if (location.branch) {
    lines.push(t("common.runLocation.tooltipBranch", { branch: location.branch }));
  }
  if (location.workdir) {
    lines.push(t("common.runLocation.tooltipPath", { path: location.workdir }));
  }
  return lines.join("\n");
}

const LOCATION_STYLE: Record<RunLocationKind, string> = {
  worktree:
    "bg-violet-500/15 text-violet-200 border-violet-400/35",
  direct:
    "bg-amber-500/12 text-amber-200 border-amber-400/30",
  workspace:
    "bg-teal-500/14 text-teal-200 border-teal-400/30",
};

export interface RunLocationBadgeProps {
  task: RunLocationTaskLike;
  peerTasks?: readonly PeerLocationTaskLike[];
  tooltipPrefix?: string;
  compact?: boolean;
  branchMaxWidthClass?: string;
  className?: string;
}

/**
 * Single shared badge component distinguishing main-directory (`direct`) vs
 * isolated worktree (`worktree`) execution across task cards, team rows, and drawers.
 */
export const RunLocationBadge: React.FC<RunLocationBadgeProps> = React.memo(
  ({
    task,
    peerTasks,
    tooltipPrefix,
    compact = false,
    branchMaxWidthClass,
    className = "",
  }) => {
    const { t } = useI18n();
    const projectPath = useAppStore(
      (s) => s.projects.find((p) => p.id === task.projectId)?.path ?? null
    );

    const location = useMemo(
      () => resolveTaskRunLocation(task, { projectPath, peerTasks }),
      [
        task.projectId,
        task.isolationType,
        task.workdir,
        task.branchName,
        task.baseBranch,
        projectPath,
        peerTasks,
      ]
    );

    const kindLabel = getRunLocationKindLabel(location.kind, t);
    const tooltip = buildRunLocationTooltip(location, t, tooltipPrefix);
    const iconCls = compact ? "w-2.5 h-2.5 shrink-0" : "w-3 h-3 shrink-0";
    const branchMaxW =
      branchMaxWidthClass ?? (compact ? "max-w-[110px]" : "max-w-[190px]");

    return (
      <span
        data-testid="run-location-badge"
        data-run-location={location.kind}
        title={tooltip}
        className={`inline-flex items-center gap-1 rounded border font-medium shrink-0 select-none ${
          compact
            ? "px-1.5 py-0.2 text-[10px] leading-[1.45]"
            : "px-1.5 py-0.5 text-[10.5px] leading-[1.35]"
        } ${LOCATION_STYLE[location.kind]} ${className}`}
      >
        {location.kind === "worktree" ? (
          <GitBranch className={iconCls} />
        ) : (
          <Folder className={iconCls} />
        )}
        <span className="shrink-0">{kindLabel}</span>
        {location.branch && location.kind !== "workspace" && (
          <>
            <span className="opacity-55 shrink-0">·</span>
            <span className={`font-mono truncate ${branchMaxW}`}>
              {location.branch}
            </span>
          </>
        )}
      </span>
    );
  }
);

interface TeamRunLocationBadgesProps {
  members: readonly Task[];
  compact?: boolean;
  maxVisible?: number;
  branchMaxWidthClass?: string;
}

/**
 * Renders deduplicated run-location badges for a collaboration team's members.
 */
export const TeamRunLocationBadges: React.FC<TeamRunLocationBadgesProps> =
  React.memo(
    ({
      members,
      compact = true,
      maxVisible = 2,
      branchMaxWidthClass = "max-w-[110px]",
    }) => {
      const { t } = useI18n();
      const projects = useAppStore((s) => s.projects);

      const groups = useMemo(() => {
        if (members.length === 0) return [];
        const pathMap = new Map<string, string>();
        for (const p of projects) {
          if (p.path) pathMap.set(p.id, p.path);
        }
        return summarizeTeamRunLocations(members, pathMap);
      }, [members, projects]);

      if (groups.length === 0) return null;

      const visible = groups.slice(0, maxVisible);
      const overflow = groups.slice(maxVisible);
      const overflowTooltip =
        overflow.length > 0
          ? overflow
              .map((g) =>
                buildRunLocationTooltip(
                  g.location,
                  t,
                  g.memberNames.join(", ")
                )
              )
              .join("\n\n")
          : "";

      return (
        <>
          {visible.map((group) => (
            <RunLocationBadge
              key={group.key}
              task={group.representativeTask}
              peerTasks={members}
              tooltipPrefix={group.memberNames.join(", ")}
              compact={compact}
              branchMaxWidthClass={branchMaxWidthClass}
            />
          ))}
          {overflow.length > 0 && (
            <span
              title={overflowTooltip}
              className="inline-flex items-center px-1.5 py-0.2 rounded border border-line bg-tint text-[10px] text-slate-300 shrink-0 select-none"
            >
              {t("common.runLocation.moreLocations", {
                count: overflow.length,
              })}
            </span>
          )}
        </>
      );
    }
  );
