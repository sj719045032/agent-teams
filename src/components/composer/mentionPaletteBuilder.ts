import { selectActiveTeams, selectStandaloneTasks } from "../../store/appStore";
import {
  getTaskSortRank,
  getTeamSortRank,
  isTaskUnarchived,
} from "../../utils/status";
import {
  mentionKey,
  projectToMention,
  taskToMention,
  teamToMention,
  type BuildMentionPaletteOptions,
  type MentionPaletteEntry,
  type MentionPaletteGroup,
} from "./mentionTypes";

/**
 * Builds grouped `@` candidate sections in active-first order:
 * Active Teams -> Active Standalone Tasks -> Projects (sorted by recent task activity).
 *
 * When unfiltered (`query === ""` and `categoryFilter === "all"`), caps each section
 * cleanly so 50+ projects never bury active tasks; typing any query or picking a
 * category tab lifts the cap to show all matching items.
 * Excludes disbanded teams, team-member sub-tasks, archived tasks, and already-selected chips.
 */
export function buildMentionPaletteGroups({
  projects,
  teams,
  tasks,
  query,
  selectedMentions = [],
  categoryFilter = "all",
  limits,
}: BuildMentionPaletteOptions): MentionPaletteGroup[] {
  const q = query.trim().toLowerCase();
  const selectedKeys = new Set(selectedMentions.map(mentionKey));
  const isUnfilteredAll = !q && categoryFilter === "all";
  const maxTeams =
    limits?.teams ?? (isUnfilteredAll ? 4 : Number.POSITIVE_INFINITY);
  const maxTasks =
    limits?.tasks ?? (isUnfilteredAll ? 5 : Number.POSITIVE_INFINITY);
  const maxProjects =
    limits?.projects ?? (isUnfilteredAll ? 5 : Number.POSITIVE_INFINITY);

  // Rank projects by most recent task activity so actively worked repos float to the top
  const latestActivityByProject = new Map<string, number>();
  for (const task of tasks) {
    if (!task.projectId) continue;
    const prev = latestActivityByProject.get(task.projectId) ?? 0;
    if (task.lastActivityAt > prev) {
      latestActivityByProject.set(task.projectId, task.lastActivityAt);
    }
  }
  const sortedProjects = [...projects].sort((a, b) => {
    const actA = latestActivityByProject.get(a.id) ?? 0;
    const actB = latestActivityByProject.get(b.id) ?? 0;
    if (actA !== actB) return actB - actA;
    return b.createdAt - a.createdAt;
  });

  const allMatchingProjects: MentionPaletteEntry[] = [];
  if (categoryFilter === "all" || categoryFilter === "project") {
    for (const project of sortedProjects) {
      const key = `project:${project.id}`;
      if (selectedKeys.has(key)) continue;
      if (
        !q ||
        project.name.toLowerCase().includes(q) ||
        project.description.toLowerCase().includes(q)
      ) {
        allMatchingProjects.push({
          kind: "project",
          key,
          mention: projectToMention(project),
          project,
        });
      }
    }
  }

  const activeTeams = [...selectActiveTeams(teams)].sort((a, b) => {
    const rankDiff = getTeamSortRank(a) - getTeamSortRank(b);
    return rankDiff !== 0 ? rankDiff : b.team.updatedAt - a.team.updatedAt;
  });
  const allMatchingTeams: MentionPaletteEntry[] = [];
  if (categoryFilter === "all" || categoryFilter === "team") {
    for (const teamDetail of activeTeams) {
      const key = `team:${teamDetail.team.id}`;
      if (selectedKeys.has(key)) continue;
      const matches =
        !q ||
        teamDetail.team.title.toLowerCase().includes(q) ||
        teamDetail.team.goal.toLowerCase().includes(q) ||
        teamDetail.members.some(
          (m) =>
            (m.memberName ?? "").toLowerCase().includes(q) ||
            m.projectName.toLowerCase().includes(q)
        );
      if (matches) {
        allMatchingTeams.push({
          kind: "team",
          key,
          mention: teamToMention(teamDetail),
          teamDetail,
        });
      }
    }
  }

  const standaloneActiveTasks = [
    ...selectStandaloneTasks(tasks).filter(isTaskUnarchived),
  ].sort((a, b) => {
    const rankDiff = getTaskSortRank(a) - getTaskSortRank(b);
    return rankDiff !== 0 ? rankDiff : b.lastActivityAt - a.lastActivityAt;
  });
  const allMatchingTasks: MentionPaletteEntry[] = [];
  if (categoryFilter === "all" || categoryFilter === "task") {
    for (const task of standaloneActiveTasks) {
      const key = `task:${task.id}`;
      if (selectedKeys.has(key)) continue;
      if (
        !q ||
        task.title.toLowerCase().includes(q) ||
        task.projectName.toLowerCase().includes(q)
      ) {
        allMatchingTasks.push({
          kind: "task",
          key,
          mention: taskToMention(task),
          task,
        });
      }
    }
  }

  const groups: MentionPaletteGroup[] = [];
  if (allMatchingTeams.length > 0) {
    groups.push({
      kind: "team",
      items: allMatchingTeams.slice(0, maxTeams),
      totalCount: allMatchingTeams.length,
    });
  }
  if (allMatchingTasks.length > 0) {
    groups.push({
      kind: "task",
      items: allMatchingTasks.slice(0, maxTasks),
      totalCount: allMatchingTasks.length,
    });
  }
  if (allMatchingProjects.length > 0) {
    groups.push({
      kind: "project",
      items: allMatchingProjects.slice(0, maxProjects),
      totalCount: allMatchingProjects.length,
    });
  }
  return groups;
}

export function flattenMentionGroups(
  groups: MentionPaletteGroup[]
): MentionPaletteEntry[] {
  const flat: MentionPaletteEntry[] = [];
  for (const group of groups) {
    for (const item of group.items) {
      flat.push(item);
    }
  }
  return flat;
}
