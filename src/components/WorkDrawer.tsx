import React from "react";
import type {
  ProviderBinaryStatus,
  Task,
  TaskEvent,
  TeamDetail,
} from "../types";
import type { ArtifactTab } from "./task-drawer/taskDrawerUtils";
import { TaskArtifactDrawer } from "./TaskArtifactDrawer";
import { TeamWorkDrawerView } from "./work-drawer/TeamWorkDrawerView";
import type { ActiveWorkDrawer, WorkDrawerTab } from "./work-drawer/types";

export type { ActiveWorkDrawer, WorkDrawerTab };

interface WorkDrawerProps {
  active: ActiveWorkDrawer;
  tasks: Task[];
  teams: TeamDetail[];
  inspectedEvents: TaskEvent[];
  stacked?: boolean;
  isTopLayer?: boolean;
  pinned?: boolean;
  nativeDropEnabled?: boolean;
  providers?: ProviderBinaryStatus[];
  onTogglePin?: () => void;
  onClose: () => void;
  onSelectTeamMember?: (teamId: string, memberId: string | null) => void;
  onSelectTab?: (tab: WorkDrawerTab) => void;
  onOpenTeamBoard?: (teamId: string) => void;
  onRefreshEvents: (taskId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onChangeTaskProvider?: (taskId: string, provider: string) => Promise<void> | void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onArchiveTask: (
    taskId: string,
    force?: boolean
  ) => void | boolean | Promise<boolean | void>;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task, hint?: string) => void;
  onQuoteTeamToMaster?: (detail: TeamDetail) => void;
  onPostTeamMessage: (
    teamId: string,
    content: string,
    attachmentIds?: string[]
  ) => Promise<void>;
  onResumeTeam?: (teamId: string) => Promise<void> | void;
  onRestoreTeam?: (teamId: string) => Promise<void> | void;
  onDisbandTeam: (
    teamId: string,
    force?: boolean
  ) => Promise<boolean | void>;
}

/**
 * Unified Work Drawer (`AGENTS.md §1.1, §1.8`):
 * Single drawer surface replacing the legacy stacked `TeamBoardDrawer` + `TaskArtifactDrawer`
 * pair. Handles standalone tasks, single-repo write-review teams, and cross-repo multi-workspace
 * teams seamlessly in place.
 */
export const WorkDrawer: React.FC<WorkDrawerProps> = ({
  active,
  tasks,
  teams,
  inspectedEvents,
  stacked = false,
  isTopLayer = true,
  pinned = false,
  nativeDropEnabled = true,
  providers = [],
  onTogglePin,
  onClose,
  onSelectTeamMember,
  onSelectTab,
  onOpenTeamBoard,
  onRefreshEvents,
  onStopTask,
  onResumeTask,
  onChangeTaskProvider,
  onQuickApprove,
  onQuickMerge,
  onArchiveTask,
  onUnarchiveTask,
  onDeleteTask,
  onQuoteTaskToMaster,
  onQuoteTeamToMaster,
  onPostTeamMessage,
  onResumeTeam,
  onRestoreTeam,
  onDisbandTeam,
}) => {
  if (!active) return null;

  if (active.kind === "team") {
    return (
      <TeamWorkDrawerView
        key={`team-${active.teamId}`}
        teams={teams}
        teamId={active.teamId}
        initialMemberId={active.memberId ?? null}
        initialTab={active.tab}
        navSeq={active.navSeq}
        eventsByTaskId={inspectedEvents}
        inspectedMemberId={active.memberId ?? null}
        onSelectMemberId={(memberId) =>
          onSelectTeamMember?.(active.teamId, memberId)
        }
        onSelectTab={onSelectTab}
        stacked={stacked}
        isTopLayer={isTopLayer}
        pinned={pinned}
        nativeDropEnabled={nativeDropEnabled}
        providers={providers}
        onTogglePin={onTogglePin}
        onClose={onClose}
        onRefreshEvents={onRefreshEvents}
        onPostMessage={onPostTeamMessage}
        onResumeTeam={onResumeTeam}
        onRestoreTeam={onRestoreTeam}
        onDisbandTeam={onDisbandTeam}
        onStopTask={onStopTask}
        onResumeTask={onResumeTask}
        onChangeTaskProvider={onChangeTaskProvider}
        onQuickApprove={onQuickApprove}
        onQuickMerge={onQuickMerge}
        onQuoteTeamToMaster={onQuoteTeamToMaster}
      />
    );
  }

  const task = tasks.find((item) => item.id === active.taskId) ?? null;
  if (!task) return null;

  const taskTab: ArtifactTab | undefined =
    active.tab && active.tab !== "board"
      ? (active.tab as ArtifactTab)
      : undefined;

  return (
    <TaskArtifactDrawer
      key={`${task.id}-${taskTab ?? "auto"}`}
      task={task}
      events={inspectedEvents}
      initialTab={taskTab}
      stacked={stacked}
      pinned={pinned}
      nativeDropEnabled={nativeDropEnabled}
      onTogglePin={onTogglePin}
      providers={providers}
      onClose={onClose}
      onOpenTeamBoard={onOpenTeamBoard}
      onRefreshEvents={onRefreshEvents}
      onStopTask={onStopTask}
      onResumeTask={onResumeTask}
      onChangeTaskProvider={onChangeTaskProvider}
      onQuickApprove={onQuickApprove}
      onQuickMerge={onQuickMerge}
      onArchiveTask={onArchiveTask}
      onUnarchiveTask={onUnarchiveTask}
      onDeleteTask={onDeleteTask}
      onQuoteToMaster={onQuoteTaskToMaster}
    />
  );
};
