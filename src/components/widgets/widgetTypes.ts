import React from "react";
import type { AppSettings, Task } from "../../types";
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
  onDisbandTeam: (teamId: string) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onArchiveAllDone: (doneTasks: Task[]) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onOpenProjectDiff: (
    projectId: string,
    scope?: string,
    commitRef?: string | null
  ) => void;
  onDeleteProject: (projectId: string) => void;
  onPromptMaster: (text: string, autoSend?: boolean) => void;
  onSaveSettings: (next: AppSettings) => Promise<void> | void;
  onRegisterRepo: (repo: { name: string; path: string }) => Promise<void>;
}

export type WidgetRenderer = React.FC<{
  card: UiCardSpec;
  ctx: WidgetContext;
}>;
