import React from "react";
import type { TeamDetail } from "../types";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { TeamWorkDrawerView } from "./work-drawer/TeamWorkDrawerView";

interface TeamBoardDrawerProps {
  teams: TeamDetail[];
  activeTeamId: string | null;
  stacked?: boolean;
  isTopLayer?: boolean;
  pinned?: boolean;
  nativeDropEnabled?: boolean;
  onTogglePin?: () => void;
  onSelectTeam: (teamId: string) => void;
  onClose: () => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onPostMessage: (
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
 * Thin compatibility wrapper around the unified [`TeamWorkDrawerView`] so existing
 * imports and tests continue to work without maintaining a duplicate drawer shell.
 */
export const TeamBoardDrawer: React.FC<TeamBoardDrawerProps> = ({
  teams,
  activeTeamId,
  stacked = false,
  isTopLayer = true,
  pinned = false,
  nativeDropEnabled = true,
  onTogglePin,
  onClose,
  onPostMessage,
  onResumeTeam,
  onRestoreTeam,
  onDisbandTeam,
}) => (
  <TeamWorkDrawerView
    teams={teams}
    teamId={activeTeamId}
    stacked={stacked}
    isTopLayer={isTopLayer}
    pinned={pinned}
    nativeDropEnabled={nativeDropEnabled}
    onTogglePin={onTogglePin}
    onClose={onClose}
    onPostMessage={onPostMessage}
    onResumeTeam={onResumeTeam}
    onRestoreTeam={onRestoreTeam}
    onDisbandTeam={onDisbandTeam}
    onQuickMerge={async () => {}}
  />
);
