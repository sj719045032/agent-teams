import type {
  MasterMessage,
  Project,
  SkillDef,
  Task,
  TeamDetail,
} from "../../types";
import type { WidgetContext } from "../widgets/WidgetRegistry";

export interface MessageRowComparableProps {
  msg: MasterMessage;
  projects: Project[];
  allTasks: Task[];
  allTeams: TeamDetail[];
  skills?: SkillDef[];
  taskMap: Map<string, Task>;
  teamMap: Map<string, TeamDetail>;
  widgetContext: WidgetContext;
  latestSingletonOwners?: Record<string, string>;
  latestEntityOwners?: Record<string, string>;
  highlighted?: boolean;
}

export function areMasterMessageRowPropsEqual(
  prev: MessageRowComparableProps,
  next: MessageRowComparableProps
): boolean {
  if (prev.msg !== next.msg || prev.highlighted !== next.highlighted) {
    return false;
  }
  if (prev.msg.role === "user") {
    const mayContainRef =
      prev.msg.relatedTaskIds.length > 0 ||
      prev.msg.content.includes("@") ||
      prev.msg.content.includes("/") ||
      prev.msg.content.includes("「") ||
      prev.msg.content.includes("《") ||
      prev.msg.content.includes('"');
    if (!mayContainRef) return true;
    return (
      prev.projects === next.projects &&
      prev.allTeams === next.allTeams &&
      prev.allTasks === next.allTasks &&
      prev.skills === next.skills
    );
  }
  if (
    ((prev.msg.uiCards?.length ?? 0) > 0 ||
      prev.msg.content.toLowerCase().includes("<ui_cards>")) &&
    (prev.widgetContext !== next.widgetContext ||
      prev.latestSingletonOwners !== next.latestSingletonOwners)
  ) {
    return false;
  }
  if (prev.msg.relatedTaskIds.length === 0) return true;
  const msgId = prev.msg.id;
  return prev.msg.relatedTaskIds.every((id) => {
    if (id.startsWith("team:")) {
      const teamId = id.slice(5);
      const key = `team:${teamId}`;
      const prevIsOwner =
        !prev.latestEntityOwners ||
        !prev.latestEntityOwners[key] ||
        prev.latestEntityOwners[key] === msgId;
      const nextIsOwner =
        !next.latestEntityOwners ||
        !next.latestEntityOwners[key] ||
        next.latestEntityOwners[key] === msgId;
      if (prevIsOwner !== nextIsOwner) return false;
      const prevTeam = prev.teamMap.get(teamId);
      const nextTeam = next.teamMap.get(teamId);
      if (!nextIsOwner) {
        return prevTeam?.team.title === nextTeam?.team.title;
      }
      return prevTeam === nextTeam;
    }
    const prevTask = prev.taskMap.get(id);
    const nextTask = next.taskMap.get(id);
    const teamId = prevTask?.teamId ?? nextTask?.teamId;
    if (teamId) {
      const key = `team:${teamId}`;
      const prevIsOwner =
        !prev.latestEntityOwners ||
        !prev.latestEntityOwners[key] ||
        prev.latestEntityOwners[key] === msgId;
      const nextIsOwner =
        !next.latestEntityOwners ||
        !next.latestEntityOwners[key] ||
        next.latestEntityOwners[key] === msgId;
      if (prevIsOwner !== nextIsOwner) return false;
      const prevTeam = prev.teamMap.get(teamId);
      const nextTeam = next.teamMap.get(teamId);
      if (!nextIsOwner) {
        return prevTeam?.team.title === nextTeam?.team.title;
      }
      return prevTeam === nextTeam;
    }
    const key = `task:${id}`;
    const prevIsOwner =
      !prev.latestEntityOwners ||
      !prev.latestEntityOwners[key] ||
      prev.latestEntityOwners[key] === msgId;
    const nextIsOwner =
      !next.latestEntityOwners ||
      !next.latestEntityOwners[key] ||
      next.latestEntityOwners[key] === msgId;
    if (prevIsOwner !== nextIsOwner) return false;
    if (!nextIsOwner) {
      return (
        prevTask?.title === nextTask?.title &&
        prevTask?.projectName === nextTask?.projectName &&
        (prev.msg.role !== "system_event" ||
          prevTask?.status === nextTask?.status)
      );
    }
    return prevTask === nextTask;
  });
}
