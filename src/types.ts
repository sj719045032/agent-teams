export type WorkerMode = "turbo" | "auto" | string;

export type AgentCliProviderId = "agy" | "codex" | "claude" | string;

export type AutonomyLevel = "supervised" | "milestone" | "hands_free";

export type DeliveryPolicy =
  | "keep_worktree_for_review"
  | "create_draft_pr"
  | "create_ready_pr"
  | "local_merge_and_cleanup";

export type DeliveryAction =
  | "merge_and_cleanup"
  | "create_draft_pr"
  | "create_ready_pr";

export interface DeliveryOutcome {
  action: DeliveryAction;
  merged: boolean;
  cleanedUp: boolean;
  teamDisbanded: boolean;
  archived: boolean;
  prUrl: string | null;
  downgradedReason: string | null;
  receiptId: string | null;
}

export interface VerificationReceipt {
  id: string;
  taskId: string;
  workdir: string;
  headCommitSha: string;
  worktreeTreeHash: string;
  command: string;
  passed: boolean;
  exitCode: number;
  durationMs: number;
  outputTail: string;
  createdAt: number;
}

export interface TaskVerificationUpdatedEvent {
  taskId: string;
  receipt: VerificationReceipt;
}

export type CiStatus = "pending" | "passing" | "failing" | "unknown";

export interface TaskCiState {
  taskId: string;
  prUrl: string | null;
  headSha: string;
  status: CiStatus;
  totalChecks: number;
  passedChecks: number;
  failedChecks: number;
  pendingChecks: number;
  failedCheckNames: string[];
  failureSummary: string;
  runId: string | null;
  healBlockedReason: string | null;
  healAttemptsForSha: number;
  lastHealedSha: string | null;
  checkedAt: number;
  updatedAt: number;
}

export interface TaskCiUpdatedEvent {
  taskId: string;
  ciState: TaskCiState | null;
}

export interface WorkflowRunUpdatedEvent {
  workflowRun: WorkflowRun;
}

export type BacklogStatus =
  | "pending"
  | "in_progress"
  | "blocked"
  | "done"
  | "cancelled";

export type BacklogPriority = "p0" | "p1" | "p2";

export interface BacklogItem {
  id: string;
  projectId: string;
  projectName: string;
  title: string;
  description: string;
  status: BacklogStatus;
  priority: BacklogPriority;
  userCommitment: string;
  linkedTaskId: string | null;
  linkedTeamId: string | null;
  linkedWorkflowRunId: string | null;
  sortOrder: number;
  createdAt: number;
  updatedAt: number;
  completedAt: number | null;
}

export type ContinuationUpdateMode = "append" | "replace";

export type AttachContinuationOutcome =
  | "attached"
  | "updated"
  | "already_settled";

export interface PendingContinuation {
  id: string;
  sessionId: string;
  triggerIds: string[];
  goal: string;
  backlogItemId: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface AttachContinuationResult {
  outcome: AttachContinuationOutcome;
  continuationId: string | null;
  activeTriggers: string[];
  alreadySettledTriggers: string[];
  goal: string;
  backlogItemId: string | null;
  immediateWakeupDispatched: boolean;
}

export type WorkflowRunStatus =
  | "running"
  | "verifying"
  | "awaiting_gate"
  | "delivering"
  | "paused"
  | "completed"
  | "cancelled";

export type WorkflowStepKind =
  | "research"
  | "implement"
  | "team_review"
  | "verify_gate"
  | "deliver"
  | "release_checkpoint";

export type WorkflowStepStatus =
  | "pending"
  | "running"
  | "passed"
  | "failed"
  | "awaiting_gate"
  | "skipped"
  | "cancelled";

export type WorkflowFailurePolicy = "retry" | "escalate" | "pause";

export interface WorkflowStep {
  id: string;
  workflowRunId: string;
  stepIndex: number;
  name: string;
  kind: WorkflowStepKind;
  status: WorkflowStepStatus;
  linkedTaskId: string | null;
  linkedTeamId: string | null;
  verificationReceiptId: string | null;
  onFailure: WorkflowFailurePolicy;
  retriesUsed: number;
  maxRetries: number;
  command: string | null;
  irreversible: boolean;
  summary: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface WorkflowRun {
  id: string;
  projectId: string;
  sessionId: string | null;
  goal: string;
  autonomyLevel: AutonomyLevel;
  status: WorkflowRunStatus;
  currentStepIndex: number;
  maxHops: number;
  hopsUsed: number;
  checkpointPolicy: string;
  runbookId: string | null;
  createdAt: number;
  updatedAt: number;
  steps: WorkflowStep[];
}

export interface RunbookPrepareStep {
  name: string;
  command: string;
  description: string;
}

export interface RunbookCommitStep {
  name: string;
  command: string;
  description: string;
  irreversible: boolean;
}

export interface ProjectRunbook {
  id: string;
  projectId: string;
  name: string;
  description: string;
  prepareSteps: RunbookPrepareStep[];
  commitStep: RunbookCommitStep;
  authorizedByUser: boolean;
  authorizedAt: number | null;
  sourcePath: string | null;
  createdAt: number;
  updatedAt: number;
}

export type WorkflowGateDecision =
  | "approve"
  | { edit_and_continue: { overrides: Record<string, unknown> } }
  | "cancel";

export interface AgentProviderCapabilities {
  supportsMcp: boolean;
  supportsSessionResume: boolean;
  supportsImages: boolean;
  supportsModelList: boolean;
  supportsPermissionModes: boolean;
  supportsAcp: boolean;
}

export interface ProviderBinaryStatus {
  providerId: string;
  kind: string | Record<string, string>;
  displayName: string;
  installed: boolean;
  resolvedPath: string | null;
  version: string | null;
  capabilities: AgentProviderCapabilities;
  warning: string | null;
}

export interface Project {
  id: string;
  name: string;
  path: string;
  description: string;
  defaultMode: WorkerMode;
  initScript: string | null;
  defaultInstructions: string;
  kind?: "user" | "workspace" | string;
  verifyCommand?: string | null;
  deliveryPolicy?: DeliveryPolicy;
  autonomyOverride?: AutonomyLevel | null;
  createdAt: number;
}

export type TaskStatus =
  | "queued"
  | "standby"
  | "running"
  | "waiting_input"
  | "done"
  | "error"
  | "stopped"
  | "archived";

export type TaskStepKind = "step" | "thinking";

export type TeamConclusionSource =
  | "none"
  | "explicit_board"
  | "auto_synthesized";

export type WorkspaceAccessMode = "read_write" | "read_only";

export type WorkspaceParticipantAccess =
  | "owner_rw"
  | "shared_rw"
  | "mounted_ro";

export interface WorkspaceParticipant {
  taskId: string;
  memberName: string;
  provider: AgentCliProviderId;
  status: TaskStatus;
  access: WorkspaceParticipantAccess;
}

export interface WorkspaceDeliverable {
  workspaceKey: string;
  projectId: string;
  projectName: string;
  projectPath: string;
  ownerTaskId: string;
  ownerMemberName: string;
  ownerStatus: TaskStatus;
  isolationType: "direct" | "worktree" | "shared" | "worktree_cleaned" | string;
  workdir: string;
  branchName: string | null;
  baseBranch: string | null;
  prUrl: string | null;
  diffFilesCount: number;
  diffAdditions: number;
  diffDeletions: number;
  gitContext: TaskGitContext | null;
  latestVerification: VerificationReceipt | null;
  ciState: TaskCiState | null;
  participants: WorkspaceParticipant[];
}

export interface Task {
  id: string;
  projectId: string;
  projectName: string;
  title: string;
  prompt: string;
  status: TaskStatus;
  mode: WorkerMode;
  model: string;
  provider?: AgentCliProviderId;
  isolationType: "direct" | "worktree" | "shared" | "worktree_cleaned" | string;
  workdir: string;
  branchName: string | null;
  baseBranch: string | null;
  prUrl?: string | null;
  mergedPrHeadSha?: string | null;
  agyConversationId: string | null;
  latestStepText: string;
  latestStepKind?: TaskStepKind;
  finalSummary: string | null;
  errorMessage: string | null;
  waitingReason: string | null;
  totalTokens: number;
  diffFilesCount: number;
  diffAdditions: number;
  diffDeletions: number;
  teamId?: string | null;
  memberName?: string;
  verifyRetriesUsed?: number;
  inheritWorkdirFrom?: string | null;
  workflowRunId?: string | null;
  workflowStepId?: string | null;
  accessMode?: WorkspaceAccessMode;
  mountedTaskIds?: string[];
  lastActivityAt: number;
  createdAt: number;
  updatedAt: number;
}

export interface Attachment {
  id: string;
  fileName: string;
  mimeType: string;
  storagePath: string;
  byteSize: number;
  createdAt: number;
}

export interface HealthStatus {
  agyFound: boolean;
  agyPath: string;
  mcpReady: boolean;
  masterConnected: boolean;
  logFile: string;
  warnings: string[];
}

export interface TaskEvent {
  id: number;
  taskId: string;
  eventType: string;
  stepIndex: number | null;
  stepType: string | null;
  content: string;
  attachments?: Attachment[];
  createdAt: number;
}

export interface NextActionChip {
  label: string;
  prompt: string;
  send: boolean;
}

export interface UiCardSpec {
  type: string;
  [key: string]: unknown;
}

export interface MasterMessage {
  id: string;
  role: "user" | "assistant" | "system_event";
  content: string;
  relatedTaskIds: string[];
  attachments?: Attachment[];
  uiCards?: UiCardSpec[];
  nextActions?: NextActionChip[];
  quotedMessageId?: string | null;
  createdAt: number;
}

export interface AppSettings {
  masterConversationId: string | null;
  stallTimeoutMinutes: number;
  notificationsEnabled: boolean;
  autoResumeInterrupted?: boolean;
  ideCommand: string;
  terminalCommand?: string;
  agyPath: string;
  defaultWorkerMode: WorkerMode;
  masterModel: string;
  workerModel: string;
  language?: string;
  defaultWorkerProvider?: AgentCliProviderId;
  masterProvider?: AgentCliProviderId;
  providerPaths?: Record<string, string>;
  maxConcurrentWorkers?: number;
  maxConcurrentWorkersAuto?: boolean;
  defaultAutonomyLevel?: AutonomyLevel;
  maxAutoVerifyRetries?: number;
  maxAutoOrchestratorHops?: number;
  autoSettleStalledTools?: boolean;
}

export interface SystemProfile {
  logicalCpus: number;
  totalMemoryBytes: number;
  totalMemoryGb: number;
  recommendedMaxConcurrentWorkers: number;
  minConcurrency: number;
  maxConcurrency: number;
}

export interface DiffFile {
  path: string;
  status: string;
  additions: number;
  deletions: number;
}

export type DiffScope =
  | "working"
  | "merged_branch"
  | "committed_direct"
  | "not_tracked";

export interface DiffResult {
  files: DiffFile[];
  rawDiff: string;
  totalAdditions: number;
  totalDeletions: number;
  branch: string;
  isGitRepo: boolean;
  scope?: DiffScope;
  baseRef?: string | null;
}

export interface CreatePrResult {
  prUrl: string;
  branchName: string;
  baseBranch: string;
  created: boolean;
  usedFallbackUrl: boolean;
  message: string;
}

export interface PushBranchResult {
  branchName: string;
  remoteName: string;
  pushedCommits: number;
  message: string;
}

export interface TaskGitContext {
  hasRemote: boolean;
  defaultBaseBranch: string;
  targetBranches: string[];
  prState: "open" | "merged" | "closed" | null;
  branchMerged?: boolean;
}

export interface UiActionEvent {
  kind: "open_task" | "open_settings" | "toast" | string;
  payload: Record<string, unknown>;
}

export interface MergeResult {
  success: boolean;
  message: string;
  hasConflicts: boolean;
  conflictedFiles: string[];
}

export interface MasterBusyEvent {
  busy: boolean;
  statusText: string;
}

export interface ModelInfo {
  id: string;
  label: string;
}

export interface MasterStreamEvent {
  active: boolean;
  role: "assistant" | "system_event" | string;
  text: string;
}

export type MasterTraceStepStatus = "running" | "done" | "error";

export interface MasterTraceStep {
  id: string;
  title: string;
  status: MasterTraceStepStatus | string;
}

export interface MasterTraceEvent {
  active: boolean;
  steps: MasterTraceStep[];
}

export interface MasterContextUsage {
  usedTokens: number | null;
  contextWindow: number | null;
  usageRatio: number | null;
  isExact: boolean;
  autoCompactRatioThreshold: number;
  autoCompactTokenCap: number;
  activeMessageCount: number;
  shouldAutoCompact: boolean;
}

export interface MasterRuntimeState {
  busy: boolean;
  statusText: string;
  stream: MasterStreamEvent;
  trace: MasterTraceEvent;
  contextUsage?: MasterContextUsage;
}

export interface TaskStreamEvent {
  taskId: string;
  active: boolean;
  text: string;
}

export interface QueuedTaskFollowup {
  id: string;
  taskId: string;
  message: string;
  attachmentIds: string[];
  createdAt: number;
}

export interface TaskQueuedFollowupsEvent {
  taskId: string;
  items: QueuedTaskFollowup[];
}

export type ApprovalDecisionAction =
  | "allow_once"
  | "allow_task"
  | "answer"
  | "approve"
  | "edit"
  | "cancel"
  | "approve_gate"
  | "edit_and_continue"
  | "cancel_gate"
  | "deny";

export interface QuestionOption {
  id: string;
  label: string;
  description: string;
}

export interface InteractionQuestion {
  id: string;
  header: string;
  question: string;
  options: QuestionOption[];
  multiSelect: boolean;
  allowOther: boolean;
  isSecret: boolean;
}

export interface PendingApproval {
  approvalId: string;
  taskId: string;
  projectName: string;
  taskTitle: string;
  provider: AgentCliProviderId;
  taskMode?: string;
  toolName: string;
  kind:
    | "command"
    | "file_edit"
    | "permissions"
    | "tool"
    | "question"
    | "workflow_gate"
    | string;
  interactionType?:
    | "approval"
    | "question"
    | "workflow_gate"
    | string;
  workflowRunId?: string | null;
  workflowStepId?: string | null;
  gateMetadata?: Record<string, unknown> | null;
  title: string;
  detail: string;
  questions?: InteractionQuestion[];
  createdAt: number;
}

export interface ApprovalResolvedEvent {
  approvalId: string;
  taskId: string;
  allowed: boolean;
  allowTask: boolean;
}

export type AttentionCategory =
  | "pending_approval"
  | "verification_exhausted"
  | "ready_for_delivery";

export type AttentionApprovalKind = "approval" | "question" | "workflow_gate";

export type AttentionPrimaryAction =
  | "resolve_approval"
  | "inspect_verification"
  | "review_and_deliver";

export interface AttentionItem {
  id: string;
  category: AttentionCategory;
  priority: number;
  primaryAction: AttentionPrimaryAction;
  approvalId?: string | null;
  approvalKind?: AttentionApprovalKind | null;
  taskId?: string | null;
  teamId?: string | null;
  teamTitle?: string | null;
  memberName?: string | null;
  workflowRunId?: string | null;
  workflowStepId?: string | null;
  projectId: string;
  projectName: string;
  title: string;
  summary: string;
  detail?: string | null;
  provider?: AgentCliProviderId | null;
  branchName?: string | null;
  prUrl?: string | null;
  diffFilesCount: number;
  diffAdditions: number;
  diffDeletions: number;
  verifyRetriesUsed: number;
  maxAutoVerifyRetries: number;
  latestReceiptPassed?: boolean | null;
  latestReceiptExitCode?: number | null;
  latestReceiptCommand?: string | null;
  hasVerifyCommand: boolean;
  canMergeLocally: boolean;
  canCreatePr: boolean;
  createdAt: number;
  updatedAt: number;
}

export interface AttentionCounts {
  total: number;
  pendingApprovals: number;
  verificationExhausted: number;
  readyForDelivery: number;
}

export interface AttentionInboxSnapshot {
  counts: AttentionCounts;
  items: AttentionItem[];
}

export type TeamStatus = "active" | "paused" | "completed" | "disbanded";

export interface Team {
  id: string;
  title: string;
  goal: string;
  status: TeamStatus;
  maxHandoffRounds: number;
  handoffRoundsUsed: number;
  conclusionMarkdown?: string;
  conclusionSource?: TeamConclusionSource;
  conclusionAuthor?: string;
  conclusionUpdatedAt?: number | null;
  createdAt: number;
  updatedAt: number;
}

export interface TeamMessage {
  seq: number;
  teamId: string;
  senderTaskId: string | null;
  senderName: string;
  mentions: string[];
  content: string;
  artifactSummary: string;
  attachments?: Attachment[];
  isConclusion?: boolean;
  createdAt: number;
}

export interface TeamDetail {
  team: Team;
  members: Task[];
  messages: TeamMessage[];
}

export interface TeamPage {
  items: TeamDetail[];
  total: number;
  hasMore: boolean;
}

export type NativeMultiAgentEngine =
  | "agy_swarm"
  | "codex_multi_agent"
  | "claude_subagents"
  | string;

export type NativeSubAgentRole = "coordinator" | "worker" | "subagent" | string;

export type NativeSubAgentStatus =
  | "running"
  | "waiting"
  | "completed"
  | "stopped"
  | string;

export interface NativeSubAgentStep {
  label: string;
  detail: string;
  status: "running" | "done" | "error" | string;
}

export interface NativeSubAgentInfo {
  name: string;
  role: NativeSubAgentRole;
  model: string;
  status: NativeSubAgentStatus;
  detail: string;
  steps: NativeSubAgentStep[];
  output: string;
}

export interface NativeBoardMessage {
  seq: number;
  agent: string;
  text: string;
  time: string;
  kind: string;
}

export interface NativeMultiAgentSnapshot {
  engine: NativeMultiAgentEngine;
  title: string;
  agents: NativeSubAgentInfo[];
  boardMessages: NativeBoardMessage[];
}

export interface LocalFilePreview {
  path: string;
  fileName: string;
  language: string;
  isMarkdown: boolean;
  content: string;
  truncated: boolean;
  sizeBytes: number;
  lineStart: number | null;
  lineEnd: number | null;
}

export interface SchedulerConfig {
  maxGlobalConcurrent: number;
  maxPerProjectConcurrent: number;
}

export type TaskPriority = "low" | "normal" | "high" | "urgent" | string;

export interface QueuedTask {
  taskId: string;
  projectId: string;
  priority: TaskPriority;
  enqueuedSeq: number;
  enqueuedAt: number;
}

export interface RunningTask {
  taskId: string;
  projectId: string;
  startedAt: number;
}

export interface ProjectConcurrencyStats {
  projectId: string;
  runningCount: number;
  queuedCount: number;
  shareOfGlobalLimit: number;
  shareOfRunning: number;
  perProjectUtilization: number;
}

export interface SchedulerSnapshot {
  config: SchedulerConfig;
  runningCount: number;
  queuedCount: number;
  runningTasks: RunningTask[];
  perProjectRunning: Record<string, number>;
  perProjectStats: ProjectConcurrencyStats[];
  queue: QueuedTask[];
}

export interface TelemetryBreakdown {
  key: string;
  runCount: number;
  successCount: number;
  errorCount: number;
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
  totalDurationMs: number;
  avgDurationMs: number;
}

export interface WorkerTelemetryStats {
  totalRuns: number;
  successRuns: number;
  errorRuns: number;
  stoppedRuns: number;
  failureRate: number;
  totalDurationMs: number;
  avgDurationMs: number;
  maxDurationMs: number;
  totalStalls: number;
  stalledRuns: number;
  autoSettledRuns: number;
  totalRetries: number;
  retriedRuns: number;
}

export interface MasterTelemetryStats {
  totalTurns: number;
  successTurns: number;
  errorTurns: number;
  cancelledTurns: number;
  failureRate: number;
  totalTokens: number;
  totalDurationMs: number;
  avgDurationMs: number;
  maxDurationMs: number;
  totalRetries: number;
}

export interface McpToolTelemetryBreakdown {
  plane: string;
  toolName: string;
  callCount: number;
  successCount: number;
  errorCount: number;
  validationErrorCount: number;
  failureRate: number;
  totalDurationMs: number;
  avgDurationMs: number;
  maxDurationMs: number;
}

export interface McpTelemetryStats {
  totalCalls: number;
  successCalls: number;
  errorCalls: number;
  validationErrorCalls: number;
  failureRate: number;
  totalDurationMs: number;
  avgDurationMs: number;
  maxDurationMs: number;
  byTool: McpToolTelemetryBreakdown[];
}

export interface TelemetrySummary {
  totalRuns: number;
  successRuns: number;
  errorRuns: number;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalTokens: number;
  totalDurationMs: number;
  avgDurationMs: number;
  byProject: TelemetryBreakdown[];
  byProvider: TelemetryBreakdown[];
  byModel: TelemetryBreakdown[];
  worker: WorkerTelemetryStats;
  master: MasterTelemetryStats;
  mcpTools: McpTelemetryStats;
}

export interface UiActionStat {
  actionId: string;
  surface: string;
  clickCount: number;
  lastClickedAt: number;
}

export interface SystemInfo {
  os: string;
  arch: string;
  family: string;
  appVersion: string;
  generatedAt: string;
}

export interface DbTableStats {
  tableName: string;
  rowCount: number;
}

export interface DbDiagnosticStats {
  schemaVersion: number;
  tables: DbTableStats[];
  taskStatusCounts: Record<string, number>;
}

export interface ProviderTelemetryStat {
  provider: string;
  runCount: number;
  totalTokens: number;
  totalDurationMs: number;
}

export interface TelemetryDiagnosticStats {
  totalRuns: number;
  successRuns: number;
  errorRuns: number;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalTokens: number;
  totalDurationMs: number;
  avgDurationMs: number;
  byProvider: ProviderTelemetryStat[];
  worker: WorkerTelemetryStats;
  master: MasterTelemetryStats;
  mcpTools: McpTelemetryStats;
}

export interface DiagnosticBundle {
  system: SystemInfo;
  database: DbDiagnosticStats;
  telemetry: TelemetryDiagnosticStats;
  providers: unknown;
  recentLogs: string[];
  logSource: string;
  logTotalLinesRead: number;
}

export interface DiagnosticExportResult {
  markdownPath: string;
  jsonPath: string;
  bundle: DiagnosticBundle;
}

export interface MasterSession {
  id: string;
  title: string;
  summary: string;
  conversationId: string | null;
  archived: boolean;
  createdAt: number;
  updatedAt: number;
}

export interface WorktreeGcReport {
  worktreesRoot: string;
  dryRun: boolean;
  minAgeSecs: number;
  scannedCount: number;
  eligibleOrphans: string[];
  removedPaths: string[];
  skipped: Array<{
    path: string;
    reason: { kind: string; ageSecs?: number };
  }>;
  estimatedReclaimableBytes: number;
  reclaimedBytes: number;
  errors: string[];
}

export type SkillCategory = "orchestrate" | "inspect" | "ship" | "workspace";

export type SkillExecutionMode =
  | "playbook"
  | "direct_action"
  | "direct_or_playbook"
  | "prompt_seed";

export type SkillSource = "builtin" | "user" | "workspace";

export type SkillTarget = "master" | "worker" | "both";

export type DirectActionKind = "open_onboarding" | "open_settings";

export interface SkillDef {
  id: string;
  cmd: string;
  category: SkillCategory;
  categoryLabel: string;
  label: string;
  desc: string;
  placeholder: string;
  icon: string;
  executionMode: SkillExecutionMode;
  source: SkillSource;
  target: SkillTarget;
  projectName: string | null;
  requiresTarget: boolean;
  autoSend: boolean;
  directAction: DirectActionKind | null;
  promptSeed: string | null;
  aliases: string[];
}

export interface ScaffoldSkillResult {
  path: string;
  created: boolean;
}

export interface StartupRecoveryState {
  standaloneTaskIds: string[];
  teamIds: string[];
  workflowRunIds?: string[];
  awaitingGateWorkflowIds?: string[];
  repairedWorktreeTaskIds?: string[];
  blockedWorktreeTaskIds?: string[];
}

export interface ResumeInterruptedResult {
  resumedTasks: number;
  resumedTeams: number;
  resumedWorkflows?: number;
  failed: number;
}

// ============================================================================
// Orthogonal Task / Team Business-Closure & Archive/Disband Safety Models
// ============================================================================

export type TaskClosureStage =
  | "in_progress"
  | "orchestration_active"
  | "pending_acceptance"
  | "needs_attention"
  | "closed"
  | "archived";

export type TeamClosureStage =
  | "in_progress"
  | "orchestration_active"
  | "pending_acceptance"
  | "needs_attention"
  | "closed"
  | "disbanded";

export type ArchiveRiskLevel = "safe" | "high_risk" | "protected";

export type TaskArchiveRiskReason =
  | "active_workflow"
  | "pending_continuation"
  | "waiting_input"
  | "standby"
  | "running_or_queued"
  | "unmerged_worktree"
  | "open_pr"
  | "unreviewed_changes";

export interface TaskArchivePreflight {
  taskId: string;
  taskTitle: string;
  status: TaskStatus;
  closureStage: TaskClosureStage;
  riskLevel: ArchiveRiskLevel;
  safeForBatchArchive: boolean;
  requiresConfirmation: boolean;
  reasons: TaskArchiveRiskReason[];
  activeWorkflowIds: string[];
  pendingContinuationIds: string[];
  detail: string;
}

export interface ArchiveTaskOutcome {
  archived: boolean;
  forced: boolean;
  preflight: TaskArchivePreflight;
}

export interface SkippedArchiveTaskItem {
  taskId: string;
  project: string;
  title: string;
  status: TaskStatus;
  closureStage: TaskClosureStage;
  riskLevel: ArchiveRiskLevel;
  reasons: TaskArchiveRiskReason[];
  detail: string;
}

export interface BatchArchiveReport {
  archivedCount: number;
  skippedCount: number;
  protectedSkippedCount: number;
  unmergedSkippedCount: number;
  archivedIds: string[];
  skipped: SkippedArchiveTaskItem[];
}

export type TeamDisbandRiskReason =
  | "active_workflow"
  | "pending_continuation"
  | "active_members"
  | "waiting_input_members"
  | "standby_members"
  | "unmerged_worktree"
  | "open_pr"
  | "unreviewed_changes";

export interface TeamDisbandMemberRisk {
  taskId: string;
  memberName: string;
  status: TaskStatus;
  branchName?: string | null;
  prUrl?: string | null;
  reasons: TaskArchiveRiskReason[];
}

export interface TeamDisbandPreflight {
  teamId: string;
  teamTitle: string;
  status: TeamStatus;
  closureStage: TeamClosureStage;
  riskLevel: ArchiveRiskLevel;
  safeForBatchCleanup: boolean;
  requiresHighRiskConfirmation: boolean;
  reasons: TeamDisbandRiskReason[];
  activeWorkflowIds: string[];
  pendingContinuationIds: string[];
  affectedMembers: TeamDisbandMemberRisk[];
  detail: string;
}

export interface DisbandTeamOutcome {
  disbanded: boolean;
  forced: boolean;
  team?: Team | null;
  preflight: TeamDisbandPreflight;
}

export interface SkippedDisbandTeamItem {
  teamId: string;
  title: string;
  status: TeamStatus;
  closureStage: TeamClosureStage;
  riskLevel: ArchiveRiskLevel;
  reasons: TeamDisbandRiskReason[];
  detail: string;
}

export interface BatchDisbandTeamsReport {
  disbandedCount: number;
  skippedCount: number;
  protectedSkippedCount: number;
  unmergedSkippedCount: number;
  disbandedIds: string[];
  skipped: SkippedDisbandTeamItem[];
}
