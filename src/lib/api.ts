import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { LogicalSize, getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import type {
  AppSettings,
  DiffResult,
  MasterBusyEvent,
  MasterMessage,
  MasterStreamEvent,
  MergeResult,
  ModelInfo,
  Project,
  Task,
  TaskEvent,
  TaskStreamEvent,
} from "../types";

export const api = {
  listProjects: () => invoke<Project[]>("list_projects"),
  saveProject: (params: {
    id?: string | null;
    name: string;
    path: string;
    description: string;
    defaultMode: string;
    initScript?: string | null;
    defaultInstructions?: string;
  }) =>
    invoke<Project>("save_project", {
      id: params.id ?? null,
      name: params.name,
      path: params.path,
      description: params.description,
      defaultMode: params.defaultMode,
      initScript: params.initScript ?? null,
      defaultInstructions: params.defaultInstructions ?? "",
    }),
  deleteProject: (id: string) => invoke<void>("delete_project", { id }),

  listTasks: (includeArchived = true) =>
    invoke<Task[]>("list_tasks", { includeArchived }),
  getTaskEvents: (taskId: string) =>
    invoke<TaskEvent[]>("get_task_events", { taskId }),
  dispatchTask: (input: {
    projectId: string;
    title: string;
    prompt: string;
    isolation?: string;
    mode?: string;
    model?: string;
  }) => invoke<Task>("dispatch_task", { input }),
  sendToTask: (
    taskId: string,
    message: string,
    overrideMode?: string,
    forceSkipPermissions?: boolean,
    overrideModel?: string
  ) =>
    invoke<Task>("send_to_task", {
      taskId,
      message,
      overrideMode: overrideMode ?? null,
      overrideModel: overrideModel ?? null,
      forceSkipPermissions: forceSkipPermissions ?? false,
    }),
  updateTaskMode: (taskId: string, mode: string) =>
    invoke<Task>("update_task_mode", { taskId, mode }),
  updateTaskModel: (taskId: string, model: string) =>
    invoke<Task>("update_task_model", { taskId, model }),
  setMasterModel: (model: string) =>
    invoke<AppSettings>("set_master_model", { model }),
  listAvailableModels: (forceRefresh = false) =>
    invoke<ModelInfo[]>("list_available_models", { forceRefresh }),
  setDefaultWorkerMode: (mode: string, applyToExistingProjects = true) =>
    invoke<AppSettings>("set_default_worker_mode", {
      mode,
      applyToExistingProjects,
    }),
  stopTask: (taskId: string) => invoke<void>("stop_task", { taskId }),
  archiveTask: (taskId: string) => invoke<void>("archive_task", { taskId }),
  unarchiveTask: (taskId: string) => invoke<void>("unarchive_task", { taskId }),
  deleteTask: (taskId: string) => invoke<void>("delete_task", { taskId }),
  getTaskDiff: (taskId: string) =>
    invoke<DiffResult>("get_task_diff", { taskId }),
  mergeTaskWorktree: (taskId: string) =>
    invoke<MergeResult>("merge_task_worktree", { taskId }),
  cleanupTaskWorktree: (taskId: string, deleteBranch = true) =>
    invoke<string>("cleanup_task_worktree", { taskId, deleteBranch }),

  listMasterMessages: () => invoke<MasterMessage[]>("list_master_messages"),
  sendMasterMessage: (content: string) =>
    invoke<MasterMessage>("send_master_message", { content }),
  resetMasterContext: () => invoke<void>("reset_master_context"),

  getSettings: () => invoke<AppSettings>("get_settings"),
  saveSettings: (settings: AppSettings) =>
    invoke<AppSettings>("save_settings", { settings }),

  openInTerminal: (path: string) => invoke<void>("open_in_terminal", { path }),
  openInIde: (path: string) => invoke<void>("open_in_ide", { path }),

  pickDirectory: async (): Promise<string | null> => {
    const selected = await openDialog({
      directory: true,
      multiple: false,
      title: "选择本地项目目录",
    });
    if (typeof selected === "string") return selected;
    return null;
  },

  setCompactMode: async (compact: boolean) => {
    try {
      const win = getCurrentWindow();
      if (compact) {
        await win.setSize(new LogicalSize(430, 780));
        await win.setAlwaysOnTop(true);
      } else {
        await win.setAlwaysOnTop(false);
        await win.setSize(new LogicalSize(1280, 840));
      }
    } catch {
      // ignore if running in browser preview
    }
  },

  onTasksUpdated: (cb: (tasks: Task[]) => void): Promise<UnlistenFn> =>
    listen<Task[]>("tasks-updated", (e) => cb(e.payload)),
  onProjectsUpdated: (cb: (projects: Project[]) => void): Promise<UnlistenFn> =>
    listen<Project[]>("projects-updated", (e) => cb(e.payload)),
  onMasterMessagesUpdated: (
    cb: (msgs: MasterMessage[]) => void
  ): Promise<UnlistenFn> =>
    listen<MasterMessage[]>("master-messages-updated", (e) => cb(e.payload)),
  onMasterBusy: (cb: (evt: MasterBusyEvent) => void): Promise<UnlistenFn> =>
    listen<MasterBusyEvent>("master-busy", (e) => cb(e.payload)),
  onMasterStream: (cb: (evt: MasterStreamEvent) => void): Promise<UnlistenFn> =>
    listen<MasterStreamEvent>("master-stream", (e) => cb(e.payload)),
  onSettingsUpdated: (cb: (s: AppSettings) => void): Promise<UnlistenFn> =>
    listen<AppSettings>("settings-updated", (e) => cb(e.payload)),
  onTaskEvent: (cb: (evt: TaskEvent) => void): Promise<UnlistenFn> =>
    listen<TaskEvent>("task-event", (e) => cb(e.payload)),
  onTaskStream: (cb: (evt: TaskStreamEvent) => void): Promise<UnlistenFn> =>
    listen<TaskStreamEvent>("task-stream", (e) => cb(e.payload)),
};
