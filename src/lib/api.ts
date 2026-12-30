import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { LogicalSize, getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { trackIpcInvoke } from "./frontendTelemetry";
import type {
  AppSettings,
  ApprovalDecisionAction,
  ApprovalResolvedEvent,
  ArchiveTaskOutcome,
  AttachContinuationResult,
  Attachment,
  AttentionInboxSnapshot,
  AutonomyLevel,
  BacklogItem,
  BacklogPriority,
  BacklogStatus,
  BatchArchiveReport,
  BatchDisbandTeamsReport,
  ContinuationUpdateMode,
  CreatePrResult,
  DeliveryAction,
  DeliveryOutcome,
  DeliveryPolicy,
  DiagnosticExportResult,
  DiffResult,
  DisbandTeamOutcome,
  HealthStatus,
  LocalFilePreview,
  MasterBusyEvent,
  MasterContextUsage,
  MasterMessage,
  MasterRuntimeState,
  MasterSession,
  MasterStreamEvent,
  MasterTraceEvent,
  MergeResult,
  ModelInfo,
  NativeMultiAgentSnapshot,
  PendingApproval,
  PendingContinuation,
  Project,
  ProjectRunbook,
  ProviderBinaryStatus,
  PushBranchResult,
  QueuedTaskFollowup,
  ResumeInterruptedResult,
  ScaffoldSkillResult,
  SchedulerSnapshot,
  SkillDef,
  StartupRecoveryState,
  SystemProfile,
  Task,
  TaskArchivePreflight,
  TaskCiState,
  TaskCiUpdatedEvent,
  TaskEvent,
  TaskGitContext,
  TaskQueuedFollowupsEvent,
  TaskStreamEvent,
  TaskVerificationUpdatedEvent,
  Team,
  TeamDetail,
  TeamDisbandPreflight,
  TeamMessage,
  TeamPage,
  TelemetrySummary,
  UiActionEvent,
  UiActionStat,
  VerificationReceipt,
  WorkflowRun,
  WorkflowRunUpdatedEvent,
  WorkspaceDeliverable,
  WorktreeGcReport,
} from "../types";

function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return trackIpcInvoke(cmd, () => tauriInvoke<T>(cmd, args));
}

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
  getTaskNativeSwarm: (taskId: string) =>
    invoke<NativeMultiAgentSnapshot | null>("get_task_native_swarm", {
      taskId,
    }),
  dispatchTask: (input: {
    projectId: string;
    title: string;
    prompt: string;
    isolation?: string;
    mode?: string;
    model?: string;
    provider?: string;
    attachmentIds?: string[];
    dependsOn?: string[];
    nativeTeam?: boolean;
  }) =>
    invoke<Task>("dispatch_task", {
      input: {
        ...input,
        attachmentIds: input.attachmentIds ?? [],
        dependsOn: input.dependsOn ?? [],
      },
    }),
  sendToTask: (
    taskId: string,
    message: string,
    overrideMode?: string,
    forceSkipPermissions?: boolean,
    overrideModel?: string,
    attachmentIds?: string[],
    overrideProvider?: string
  ) =>
    invoke<Task>("send_to_task", {
      taskId,
      message,
      overrideMode: overrideMode ?? null,
      overrideModel: overrideModel ?? null,
      overrideProvider: overrideProvider ?? null,
      forceSkipPermissions: forceSkipPermissions ?? false,
      attachmentIds: attachmentIds ?? [],
    }),
  listQueuedTaskFollowups: (taskId: string) =>
    invoke<QueuedTaskFollowup[]>("list_queued_task_followups", { taskId }),
  queueTaskFollowup: (
    taskId: string,
    message: string,
    attachmentIds?: string[]
  ) =>
    invoke<QueuedTaskFollowup[]>("queue_task_followup", {
      taskId,
      message,
      attachmentIds: attachmentIds ?? [],
    }),
  cancelQueuedTaskFollowup: (taskId: string, followupId: string) =>
    invoke<QueuedTaskFollowup[]>("cancel_queued_task_followup", {
      taskId,
      followupId,
    }),
  sendQueuedTaskFollowupNow: (taskId: string, followupId?: string | null) =>
    invoke<Task>("send_queued_task_followup_now", {
      taskId,
      followupId: followupId ?? null,
    }),
  listPendingApprovals: () =>
    invoke<PendingApproval[]>("list_pending_approvals"),
  getAttentionInbox: () =>
    invoke<AttentionInboxSnapshot>("get_attention_inbox"),
  resolveTaskApproval: (
    approvalId: string,
    decision: ApprovalDecisionAction,
    reason?: string | null,
    answers?: Record<string, string[]> | null,
    overrides?: Record<string, unknown> | null
  ) =>
    invoke<PendingApproval>("resolve_task_approval", {
      approvalId,
      decision,
      reason: reason ?? null,
      answers: answers ?? null,
      overrides: overrides ?? null,
    }),
  listTeams: () => invoke<TeamDetail[]>("list_teams"),
  listDisbandedTeams: (options?: {
    limit?: number;
    offset?: number;
    search?: string | null;
  }) =>
    invoke<TeamPage>("list_disbanded_teams", {
      limit: options?.limit ?? null,
      offset: options?.offset ?? null,
      search: options?.search ?? null,
    }),
  getTeamDetail: (teamId: string) =>
    invoke<TeamDetail>("get_team_detail", { teamId }),
  getTeamWorkspaces: (teamId: string) =>
    invoke<WorkspaceDeliverable[]>("get_team_workspaces", { teamId }),
  getTaskWorkspaces: (taskId: string) =>
    invoke<WorkspaceDeliverable[]>("get_task_workspaces", { taskId }),
  postTeamMessage: (
    teamId: string,
    content: string,
    mentions?: string[] | null,
    attachmentIds?: string[]
  ) =>
    invoke<TeamMessage>("post_team_message", {
      teamId,
      content,
      mentions: mentions ?? null,
      attachmentIds: attachmentIds ?? [],
    }),
  disbandTeam: (teamId: string) =>
    invoke<Team>("disband_team", { teamId }),
  notifyWindowFocused: () => invoke<void>("notify_window_focused"),
  preflightDisbandTeam: (teamId: string) =>
    invoke<TeamDisbandPreflight>("preflight_disband_team", { teamId }),
  disbandTeamSafe: (teamId: string, force?: boolean) =>
    invoke<DisbandTeamOutcome>("disband_team_safe", {
      teamId,
      force: force ?? false,
    }),
  disbandCompletedTeams: (options?: {
    teamIds?: string[] | null;
    project?: string | null;
  }) =>
    invoke<BatchDisbandTeamsReport>("disband_completed_teams", {
      teamIds: options?.teamIds ?? null,
      project: options?.project ?? null,
    }),
  resumeTeam: (teamId: string) =>
    invoke<TeamDetail>("resume_team", { teamId }),
  restoreTeam: (teamId: string) =>
    invoke<TeamDetail>("restore_team", { teamId }),
  getStartupRecovery: () =>
    invoke<StartupRecoveryState | null>("get_startup_recovery"),
  resumeInterruptedWork: () =>
    invoke<ResumeInterruptedResult>("resume_interrupted_work"),
  dismissStartupRecovery: () => invoke<void>("dismiss_startup_recovery"),
  resumeTask: (
    taskId: string,
    options?: {
      message?: string | null;
      provider?: string | null;
      model?: string | null;
    }
  ) =>
    invoke<Task>("resume_task", {
      taskId,
      message: options?.message ?? null,
      provider: options?.provider ?? null,
      model: options?.model ?? null,
    }),
  renameTask: (taskId: string, title: string) =>
    invoke<Task>("rename_task", { taskId, title }),
  updateTaskMode: (taskId: string, mode: string) =>
    invoke<Task>("update_task_mode", { taskId, mode }),
  updateTaskModel: (taskId: string, model: string) =>
    invoke<Task>("update_task_model", { taskId, model }),
  updateTaskProvider: (taskId: string, provider: string) =>
    invoke<Task>("update_task_provider", { taskId, provider }),
  setMasterModel: (model: string) =>
    invoke<AppSettings>("set_master_model", { model }),
  listAvailableModels: (forceRefresh = false, provider?: string) =>
    invoke<ModelInfo[]>("list_available_models", {
      forceRefresh,
      provider: provider ?? null,
    }),
  detectProviders: () => invoke<ProviderBinaryStatus[]>("detect_providers"),
  setDefaultWorkerMode: (mode: string, applyToExistingProjects = true) =>
    invoke<AppSettings>("set_default_worker_mode", {
      mode,
      applyToExistingProjects,
    }),
  setDefaultAutonomyLevel: (level: AutonomyLevel) =>
    invoke<AppSettings>("set_default_autonomy_level", { level }),
  runTaskVerification: (taskId: string) =>
    invoke<VerificationReceipt>("run_task_verification", { taskId }),
  listTaskVerifications: (taskId: string) =>
    invoke<VerificationReceipt[]>("list_task_verifications", { taskId }),
  getTaskCiState: (taskId: string) =>
    invoke<TaskCiState | null>("get_task_ci_state", { taskId }),
  listTaskCiStates: () => invoke<TaskCiState[]>("list_task_ci_states"),
  deliverTask: (
    taskId: string,
    action: DeliveryAction,
    requireVerification = true
  ) =>
    invoke<DeliveryOutcome>("deliver_task", {
      taskId,
      action,
      requireVerification,
    }),
  detectProjectVerifyCommand: (projectId: string) =>
    invoke<string | null>("detect_project_verify_command", { projectId }),
  updateProjectAutonomySettings: (params: {
    projectId: string;
    verifyCommand?: string | null;
    deliveryPolicy: DeliveryPolicy;
    autonomyOverride?: AutonomyLevel | null;
  }) =>
    invoke<Project>("update_project_autonomy_settings", {
      projectId: params.projectId,
      verifyCommand: params.verifyCommand ?? null,
      deliveryPolicy: params.deliveryPolicy,
      autonomyOverride: params.autonomyOverride ?? null,
    }),
  listWorkflowRuns: (projectId?: string | null) =>
    invoke<WorkflowRun[]>("list_workflow_runs", {
      projectId: projectId ?? null,
    }),
  getWorkflowRun: (workflowRunId: string) =>
    invoke<WorkflowRun | null>("get_workflow_run", { workflowRunId }),
  pauseWorkflowRun: (workflowRunId: string) =>
    invoke<WorkflowRun>("pause_workflow_run", { workflowRunId }),
  resumeWorkflowRun: (workflowRunId: string) =>
    invoke<WorkflowRun>("resume_workflow_run", { workflowRunId }),
  cancelWorkflowRun: (workflowRunId: string) =>
    invoke<WorkflowRun>("cancel_workflow_run", { workflowRunId }),
  listProjectRunbooks: (projectId: string) =>
    invoke<ProjectRunbook[]>("list_project_runbooks", { projectId }),
  discoverProjectRunbooks: (projectId: string) =>
    invoke<ProjectRunbook[]>("discover_project_runbooks", { projectId }),
  authorizeProjectRunbook: (runbookId: string, authorized: boolean) =>
    invoke<ProjectRunbook>("authorize_project_runbook", {
      runbookId,
      authorized,
    }),
  startProjectRunbook: (
    projectId: string,
    runbookId: string,
    params?: Record<string, unknown> | null
  ) =>
    invoke<WorkflowRun>("start_project_runbook", {
      projectId,
      runbookId,
      params: params ?? null,
    }),
  stopTask: (taskId: string) => invoke<void>("stop_task", { taskId }),
  archiveTask: (taskId: string) => invoke<void>("archive_task", { taskId }),
  preflightArchiveTask: (taskId: string) =>
    invoke<TaskArchivePreflight>("preflight_archive_task", { taskId }),
  preflightArchiveTasks: (taskIds?: string[] | null) =>
    invoke<TaskArchivePreflight[]>("preflight_archive_tasks", {
      taskIds: taskIds ?? null,
    }),
  archiveTaskSafe: (taskId: string, force?: boolean) =>
    invoke<ArchiveTaskOutcome>("archive_task_safe", {
      taskId,
      force: force ?? false,
    }),
  archiveCompletedTasks: (options?: {
    taskIds?: string[] | null;
    project?: string | null;
    includeUnmerged?: boolean;
  }) =>
    invoke<BatchArchiveReport>("archive_completed_tasks", {
      taskIds: options?.taskIds ?? null,
      project: options?.project ?? null,
      includeUnmerged: options?.includeUnmerged ?? false,
    }),
  unarchiveTask: (taskId: string) => invoke<void>("unarchive_task", { taskId }),
  deleteTask: (taskId: string) => invoke<void>("delete_task", { taskId }),
  getTaskDiff: (taskId: string) =>
    invoke<DiffResult>("get_task_diff", { taskId }),
  createTaskPr: (
    taskId: string,
    options?: {
      title?: string;
      body?: string;
      draft?: boolean;
      baseBranch?: string;
    }
  ) =>
    invoke<CreatePrResult>("create_task_pr", {
      taskId,
      title: options?.title ?? null,
      body: options?.body ?? null,
      draft: options?.draft ?? false,
      baseBranch: options?.baseBranch ?? null,
    }),
  updateTaskPr: (taskId: string, commitMessage?: string) =>
    invoke<PushBranchResult>("update_task_pr", {
      taskId,
      commitMessage: commitMessage ?? null,
    }),
  getTaskGitContext: (taskId: string) =>
    invoke<TaskGitContext>("get_task_git_context", { taskId }),
  pushTaskBranch: (taskId: string) =>
    invoke<PushBranchResult>("push_task_branch", { taskId }),
  openExternalUrl: (url: string) =>
    invoke<void>("open_external_url", { url }),
  mergeTaskWorktree: (taskId: string) =>
    invoke<MergeResult>("merge_task_worktree", { taskId }),
  cleanupTaskWorktree: (taskId: string, deleteBranch = true) =>
    invoke<string>("cleanup_task_worktree", { taskId, deleteBranch }),

  listMasterMessages: () => invoke<MasterMessage[]>("list_master_messages"),
  listSkills: () => invoke<SkillDef[]>("list_skills"),
  reloadSkills: () => invoke<SkillDef[]>("reload_skills"),
  openSkillsDir: () => invoke<string>("open_skills_dir"),
  createSkillOverride: (skillId: string) =>
    invoke<ScaffoldSkillResult>("create_skill_override", { skillId }),
  sendMasterMessage: (
    content: string,
    attachmentIds?: string[],
    skillId?: string | null,
    clientMessageId?: string | null,
    quotedMessageId?: string | null,
    relatedTaskIds?: string[]
  ) =>
    invoke<MasterMessage>("send_master_message", {
      content,
      attachmentIds: attachmentIds ?? [],
      skillId: skillId ?? null,
      clientMessageId: clientMessageId ?? null,
      quotedMessageId: quotedMessageId ?? null,
      relatedTaskIds: relatedTaskIds ?? [],
    }),
  getMasterRuntimeState: () =>
    invoke<MasterRuntimeState>("get_master_runtime_state"),
  cancelMasterTurn: () => invoke<boolean>("cancel_master_turn"),
  resetMasterContext: () => invoke<void>("reset_master_context"),
  compactMasterContext: () => invoke<MasterMessage>("compact_master_context"),

  getSettings: () => invoke<AppSettings>("get_settings"),
  saveSettings: (settings: AppSettings) =>
    invoke<AppSettings>("save_settings", { settings }),
  sendTestNotification: () => invoke<void>("send_test_notification"),
  checkHealth: () => invoke<HealthStatus>("check_health"),

  exportDiagnostics: () =>
    invoke<DiagnosticExportResult>("export_diagnostics"),
  getTelemetrySummary: (sinceMs?: number | null) =>
    invoke<TelemetrySummary>("get_telemetry_summary", {
      sinceMs: sinceMs ?? null,
    }),
  getSchedulerSnapshot: () =>
    invoke<SchedulerSnapshot>("get_scheduler_snapshot"),
  getSystemProfile: () => invoke<SystemProfile>("get_system_profile"),
  listMasterSessions: (includeArchived = false) =>
    invoke<MasterSession[]>("list_master_sessions", { includeArchived }),
  createMasterSession: (title?: string | null) =>
    invoke<MasterSession>("create_master_session", { title: title ?? null }),
  switchMasterSession: (sessionId: string) =>
    invoke<MasterSession>("switch_master_session", { sessionId }),
  restorePastSession: (sessionId: string) =>
    invoke<{ sessionId: string; title: string; messageCount: number }>(
      "restore_past_session",
      { sessionId }
    ),
  listBacklogItems: (projectId?: string | null, includeClosed = true) =>
    invoke<BacklogItem[]>("list_backlog_items", {
      projectId: projectId ?? null,
      includeClosed,
    }),
  createBacklogItem: (params: {
    projectId: string;
    title: string;
    description?: string | null;
    priority?: BacklogPriority | null;
    userCommitment?: string | null;
  }) =>
    invoke<BacklogItem>("create_backlog_item", {
      projectId: params.projectId,
      title: params.title,
      description: params.description ?? null,
      priority: params.priority ?? null,
      userCommitment: params.userCommitment ?? null,
    }),
  updateBacklogItem: (params: {
    itemId: string;
    title?: string | null;
    description?: string | null;
    status?: BacklogStatus | null;
    priority?: BacklogPriority | null;
    linkedTaskId?: string | null;
    linkedTeamId?: string | null;
  }) =>
    invoke<BacklogItem>("update_backlog_item", {
      itemId: params.itemId,
      title: params.title ?? null,
      description: params.description ?? null,
      status: params.status ?? null,
      priority: params.priority ?? null,
      linkedTaskId: params.linkedTaskId ?? null,
      linkedTeamId: params.linkedTeamId ?? null,
    }),
  deleteBacklogItem: (itemId: string) =>
    invoke<boolean>("delete_backlog_item", { itemId }),
  listPendingContinuations: () =>
    invoke<PendingContinuation[]>("list_pending_continuations"),
  attachContinuationGoal: (params: {
    targets: string[];
    goal: string;
    mode?: ContinuationUpdateMode | null;
    backlogItemId?: string | null;
  }) =>
    invoke<AttachContinuationResult>("attach_continuation_goal", {
      targets: params.targets,
      goal: params.goal,
      mode: params.mode ?? null,
      backlogItemId: params.backlogItemId ?? null,
    }),
  clearContinuationGoal: (params: {
    continuationId?: string | null;
    target?: string | null;
  }) =>
    invoke<number>("clear_continuation_goal", {
      continuationId: params.continuationId ?? null,
      target: params.target ?? null,
    }),
  runWorktreeGc: (dryRun = false, minAgeSecs = 3600) =>
    invoke<WorktreeGcReport>("run_worktree_gc", { dryRun, minAgeSecs }),
  logUpdaterEvent: (level: string, stage: string, message: string) =>
    invoke<void>("log_updater_event", { level, stage, message }),
  recordUiActionClick: (actionId: string, surface: string) =>
    invoke<void>("record_ui_action_click", { actionId, surface }),
  listUiActionStats: () => invoke<UiActionStat[]>("list_ui_action_stats"),
  clearUiActionStats: () => invoke<number>("clear_ui_action_stats"),

  saveAttachmentBytes: (bytes: number[], fileName?: string) =>
    invoke<Attachment>("save_attachment_bytes", {
      bytes,
      fileName: fileName ?? null,
    }),
  saveAttachmentPath: (path: string) =>
    invoke<Attachment>("save_attachment_path", { path }),
  readAttachmentDataUrl: (attachmentId: string) =>
    invoke<string>("read_attachment_data_url", { attachmentId }),
  classifyDroppedPaths: (paths: string[]) =>
    invoke<{ directories: string[]; images: string[]; files: string[] }>(
      "classify_dropped_paths",
      { paths }
    ),

  openInTerminal: (path: string) => invoke<void>("open_in_terminal", { path }),
  openInIde: (path: string) => invoke<void>("open_in_ide", { path }),
  readLocalFilePreview: (path: string, baseDir?: string | null) =>
    invoke<LocalFilePreview>("read_local_file_preview", {
      path,
      baseDir: baseDir ?? null,
    }),
  readLocalImageDataUrl: (path: string, baseDir?: string | null) =>
    invoke<string>("read_local_image_data_url", {
      path,
      baseDir: baseDir ?? null,
    }),

  pickDirectory: async (): Promise<string | null> => {
    const selected = await openDialog({
      directory: true,
      multiple: false,
      title: "选择本地项目目录",
    });
    if (typeof selected === "string") return selected;
    return null;
  },

  pickImages: async (): Promise<string[]> => {
    const selected = await openDialog({
      directory: false,
      multiple: true,
      title: "选择图片或文件附件",
    });
    if (typeof selected === "string") return [selected];
    if (Array.isArray(selected)) return selected;
    return [];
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
  onTaskUpdated: (cb: (task: Task) => void): Promise<UnlistenFn> =>
    listen<Task>("task-updated", (e) => cb(e.payload)),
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
  onMasterTrace: (cb: (evt: MasterTraceEvent) => void): Promise<UnlistenFn> =>
    listen<MasterTraceEvent>("master-trace", (e) => cb(e.payload)),
  onMasterContextUsage: (
    cb: (usage: MasterContextUsage) => void
  ): Promise<UnlistenFn> =>
    listen<MasterContextUsage>("master-context-usage", (e) => cb(e.payload)),
  onHealthUpdated: (cb: (h: HealthStatus) => void): Promise<UnlistenFn> =>
    listen<HealthStatus>("health-updated", (e) => cb(e.payload)),
  onSettingsUpdated: (cb: (s: AppSettings) => void): Promise<UnlistenFn> =>
    listen<AppSettings>("settings-updated", (e) => cb(e.payload)),
  onTaskEvent: (cb: (evt: TaskEvent) => void): Promise<UnlistenFn> =>
    listen<TaskEvent>("task-event", (e) => cb(e.payload)),
  onTaskStream: (cb: (evt: TaskStreamEvent) => void): Promise<UnlistenFn> =>
    listen<TaskStreamEvent>("task-stream", (e) => cb(e.payload)),
  onTaskQueuedFollowups: (
    cb: (evt: TaskQueuedFollowupsEvent) => void
  ): Promise<UnlistenFn> =>
    listen<TaskQueuedFollowupsEvent>("task-queued-followups", (e) =>
      cb(e.payload)
    ),
  onApprovalRequested: (
    cb: (approval: PendingApproval) => void
  ): Promise<UnlistenFn> =>
    listen<PendingApproval>("approval-requested", (e) => cb(e.payload)),
  onApprovalResolved: (
    cb: (evt: ApprovalResolvedEvent) => void
  ): Promise<UnlistenFn> =>
    listen<ApprovalResolvedEvent>("approval-resolved", (e) => cb(e.payload)),
  onAttentionInboxUpdated: (
    cb: (snapshot: AttentionInboxSnapshot) => void
  ): Promise<UnlistenFn> =>
    listen<AttentionInboxSnapshot>("attention-inbox-updated", (e) =>
      cb(e.payload)
    ),
  onStartupRecoveryChanged: (
    cb: (state: StartupRecoveryState | null) => void
  ): Promise<UnlistenFn> =>
    listen<StartupRecoveryState | null>("startup-recovery-changed", (e) =>
      cb(e.payload)
    ),
  onStartupRecoveryAutoResumed: (
    cb: (res: ResumeInterruptedResult) => void
  ): Promise<UnlistenFn> =>
    listen<ResumeInterruptedResult>("startup-recovery-auto-resumed", (e) =>
      cb(e.payload)
    ),
  onTeamsUpdated: (cb: (teams: TeamDetail[]) => void): Promise<UnlistenFn> =>
    listen<TeamDetail[]>("teams-updated", (e) => cb(e.payload)),
  onSkillsChanged: (cb: (skills: SkillDef[]) => void): Promise<UnlistenFn> =>
    listen<SkillDef[]>("skills-changed", (e) => cb(e.payload)),
  onTaskVerificationUpdated: (
    cb: (evt: TaskVerificationUpdatedEvent) => void
  ): Promise<UnlistenFn> =>
    listen<TaskVerificationUpdatedEvent>("task-verification-updated", (e) =>
      cb(e.payload)
    ),
  onTaskCiUpdated: (
    cb: (evt: TaskCiUpdatedEvent) => void
  ): Promise<UnlistenFn> =>
    listen<TaskCiUpdatedEvent>("task-ci-updated", (e) => cb(e.payload)),
  onWorkflowRunUpdated: (
    cb: (evt: WorkflowRunUpdatedEvent) => void
  ): Promise<UnlistenFn> =>
    listen<WorkflowRunUpdatedEvent>("workflow-run-updated", (e) =>
      cb(e.payload)
    ),
  onBacklogUpdated: (
    cb: (items: BacklogItem[]) => void
  ): Promise<UnlistenFn> =>
    listen<BacklogItem[]>("backlog-updated", (e) => cb(e.payload)),
  onContinuationsUpdated: (
    cb: (items: PendingContinuation[]) => void
  ): Promise<UnlistenFn> =>
    listen<PendingContinuation[]>("continuations-updated", (e) => cb(e.payload)),
  onUiAction: (cb: (evt: UiActionEvent) => void): Promise<UnlistenFn> =>
    listen<UiActionEvent>("ui-action", (e) => cb(e.payload)),
};
