import React from "react";
import type {
  AppSettings,
  ModelInfo,
  Project,
  ProviderBinaryStatus,
  Task,
} from "../../types";
import type { ArtifactTab } from "../TaskArtifactDrawer";
import type { UiCardSpec } from "./widgetDirectives";

export interface WidgetContext {
  tasks: Task[];
  projects: Project[];
  settings: AppSettings;
  models: ModelInfo[];
  providers?: ProviderBinaryStatus[];
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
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

