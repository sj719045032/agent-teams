import React from "react";
import type { Project, Task, TeamDetail } from "../../types";
import type { ComposerPrefill } from "../composer/mentionHelpers";
import type { ArtifactTab } from "../TaskArtifactDrawer";
import type { UiCardSpec } from "./widgetDirectives";

/**
 * Stable action-only context shared across all inline chat widgets.
 * Live domain slices (`tasks`, `projects`, `settings`, `models`, `providers`)
 * are deliberately NOT placed here — each live widget subscribes directly to
 * `useAppStore(...)` so high-frequency task progress never forces historical
 * message rows or snapshot widgets to re-render.
 */
export interface WidgetContext {
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard: (teamId: string) => void;
  onResumeTeam?: (teamId: string) => void;
  onRestoreTeam?: (teamId: string) => void;
  onDisbandTeam: (teamId: string, force?: boolean) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onRunTaskVerification?: (taskId: string) => Promise<void> | void;
  onArchiveTask: (taskId: string, force?: boolean) => void;
  onUnarchiveTask?: (taskId: string) => void;
  onArchiveAllDone: (doneTasks: Task[]) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onQuoteTeamToMaster?: (detail: TeamDetail) => void;
  onQuoteProjectToMaster: (project: Project) => void;
  onApplyComposerPrefill?: (prefill: ComposerPrefill) => void;
  onDeleteProject: (projectId: string) => void;
  onPromptMaster: (text: string, autoSend?: boolean) => void;
  onRegisterRepo: (repo: { name: string; path: string }) => Promise<void>;
}

export type WidgetRenderer = React.FC<{
  card: UiCardSpec;
  ctx: WidgetContext;
}>;
