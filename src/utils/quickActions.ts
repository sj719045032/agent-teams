import type { Locale } from "../i18n";
import type {
  AttentionInboxSnapshot,
  AttentionItem,
  PendingApproval,
  PendingContinuation,
  Project,
  Task,
  TaskArchivePreflight,
  TeamDetail,
  VerificationReceipt,
  WorkflowRun,
} from "../types";
import {
  selectActiveTeams,
  selectStandaloneTasks,
} from "../store/appStoreSelectors";
import {
  getTaskSortRank,
  getTeamSortRank,
  isTaskDone,
  isTaskUnarchived,
  isTeamCompleted,
} from "./status";
import {
  partitionBatchArchiveCandidates,
  partitionBatchDisbandTeams,
} from "./closureSafety";
import {
  resolvePromptTemplates,
  type ResolvedPromptTemplate,
} from "./promptTemplates";

export type QuickActionCategory =
  | "attention"
  | "templates"
  | "workspace"
  | "tasks"
  | "teams"
  | "projects";

export type QuickActionCategoryFilter = "all" | QuickActionCategory;

export type QuickActionItem =
  | {
      kind: "attention";
      id: string;
      category: "attention";
      title: string;
      subtitle: string;
      keywords: string[];
      item: AttentionItem;
      linkedTask?: Task;
    }
  | {
      kind: "template";
      id: string;
      category: "templates";
      title: string;
      subtitle: string;
      keywords: string[];
      template: ResolvedPromptTemplate;
    }
  | {
      kind: "workspace";
      id: string;
      category: "workspace";
      actionId:
        | "open_attention_inbox"
        | "archive_done_tasks"
        | "disband_completed_teams"
        | "run_status_check"
        | "run_clean_workspaces"
        | "scan_local_repos"
        | "pick_project_folder"
        | "new_master_session"
        | "cycle_theme"
        | "toggle_compact"
        | "open_settings"
        | "open_onboarding";
      title: string;
      subtitle: string;
      badge?: string;
      shortcut?: string;
      keywords: string[];
      disabled?: boolean;
    }
  | {
      kind: "task";
      id: string;
      category: "tasks";
      title: string;
      subtitle: string;
      keywords: string[];
      task: Task;
      project?: Project;
      latestVerification?: VerificationReceipt | null;
    }
  | {
      kind: "team";
      id: string;
      category: "teams";
      title: string;
      subtitle: string;
      keywords: string[];
      detail: TeamDetail;
    }
  | {
      kind: "project";
      id: string;
      category: "projects";
      title: string;
      subtitle: string;
      keywords: string[];
      project: Project;
    };

export interface QuickActionGroup {
  category: QuickActionCategory;
  items: QuickActionItem[];
  totalCount: number;
}

export interface BuildQuickActionGroupsInput {
  locale: Locale;
  query: string;
  categoryFilter: QuickActionCategoryFilter;
  attentionInbox: AttentionInboxSnapshot;
  tasks: Task[];
  teams: TeamDetail[];
  projects: Project[];
  workflowRuns: WorkflowRun[];
  pendingContinuations: PendingContinuation[];
  pendingApprovals: PendingApproval[];
  livePreflights?: Record<string, TaskArchivePreflight>;
  verificationsByTask: Record<string, VerificationReceipt[]>;
  hasMessages: boolean;
  isMasterWorking: boolean;
  compact: boolean;
  themeLabel: string;
  customTemplates?: ResolvedPromptTemplate[];
  pinnedTemplateIds?: string[];
  recentTemplateIds?: string[];
}

function matchesQuery(
  tokens: string[],
  fields: Array<string | undefined | null>
): boolean {
  if (tokens.length === 0) return true;
  const hay = fields
    .filter((f): f is string => Boolean(f))
    .join(" ")
    .toLowerCase();
  return tokens.every((tok) => hay.includes(tok));
}

export function buildQuickActionGroups(
  input: BuildQuickActionGroupsInput
): QuickActionGroup[] {
  const {
    locale,
    query,
    categoryFilter,
    attentionInbox,
    tasks,
    teams,
    projects,
    workflowRuns,
    pendingContinuations,
    pendingApprovals,
    livePreflights,
    verificationsByTask,
    hasMessages,
    isMasterWorking,
    compact,
    themeLabel,
  } = input;

  const isEn = locale === "en-US";
  const tokens = query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);

  const taskById = new Map<string, Task>();
  for (const t of tasks) taskById.set(t.id, t);
  const projectById = new Map<string, Project>();
  for (const p of projects) projectById.set(p.id, p);

  const safetyCtx = {
    workflowRuns,
    pendingContinuations,
    pendingApprovals,
    livePreflights,
  };

  // 1. Attention items
  const attentionItems: QuickActionItem[] = attentionInbox.items
    .map((item): QuickActionItem => {
      const linkedTask = item.taskId ? taskById.get(item.taskId) : undefined;
      return {
        kind: "attention",
        id: `attention:${item.id}`,
        category: "attention",
        title: item.title,
        subtitle: [item.projectName, item.summary].filter(Boolean).join(" · "),
        keywords: [
          item.category,
          item.projectName,
          item.teamTitle ?? "",
          item.branchName ?? "",
          "待处理",
          "审批",
          "attention",
          "approval",
          "verify",
          "delivery",
        ],
        item,
        linkedTask,
      };
    })
    .filter((entry) =>
      matchesQuery(tokens, [entry.title, entry.subtitle, ...entry.keywords])
    );

  // 2. Prompt Templates (shared SSOT with ComposerTemplateMenu)
  const templates =
    input.customTemplates ??
    resolvePromptTemplates(locale, {
      pinnedIds: input.pinnedTemplateIds,
      recentIds: input.recentTemplateIds,
    });
  const templateItems: QuickActionItem[] = templates
    .map(
      (tpl): QuickActionItem => ({
        kind: "template",
        id: `template:${tpl.id}`,
        category: "templates",
        title: tpl.title,
        subtitle: tpl.description || tpl.prompt,
        keywords: [
          tpl.category,
          tpl.skillId ?? "",
          tpl.prompt,
          ...(tpl.keywords ?? []),
          "模板",
          "template",
        ],
        template: tpl,
      })
    )
    .filter((entry) =>
      matchesQuery(tokens, [entry.title, entry.subtitle, ...entry.keywords])
    );

  // 3. Workspace & Batch Operations
  const standaloneTasks = selectStandaloneTasks(tasks);
  const activeStandaloneTasks = standaloneTasks
    .filter(isTaskUnarchived)
    .sort((a, b) => {
      const d = getTaskSortRank(a) - getTaskSortRank(b);
      return d !== 0 ? d : b.lastActivityAt - a.lastActivityAt;
    });
  const doneStandaloneTasks = activeStandaloneTasks.filter(isTaskDone);
  const donePartition = partitionBatchArchiveCandidates(
    doneStandaloneTasks,
    safetyCtx
  );

  const activeTeams = selectActiveTeams(teams).sort((a, b) => {
    const d = getTeamSortRank(a) - getTeamSortRank(b);
    return d !== 0 ? d : b.team.updatedAt - a.team.updatedAt;
  });
  const completedTeams = activeTeams.filter(isTeamCompleted);
  const completedTeamsPartition = partitionBatchDisbandTeams(
    completedTeams,
    safetyCtx
  );

  const workspaceCandidates: QuickActionItem[] = [
    {
      kind: "workspace",
      id: "ws:open_attention_inbox",
      category: "workspace",
      actionId: "open_attention_inbox",
      title: isEn ? "Open Needs Attention Inbox" : "打开「待我处理」收件箱",
      subtitle:
        attentionInbox.counts.total > 0
          ? isEn
            ? `${attentionInbox.counts.total} item(s) waiting for your action`
            : `当前有 ${attentionInbox.counts.total} 项审批、验证或交付待处理`
          : isEn
          ? "Review pending approvals, verification failures, and ready deliveries"
          : "集中处理待审批、验证耗尽与待验收交付事项",
      badge:
        attentionInbox.counts.total > 0
          ? String(attentionInbox.counts.total)
          : undefined,
      keywords: ["inbox", "attention", "待我处理", "收件箱", "审批", "验收"],
    },
    ...(doneStandaloneTasks.length > 0
      ? [
          {
            kind: "workspace" as const,
            id: "ws:archive_done_tasks",
            category: "workspace" as const,
            actionId: "archive_done_tasks" as const,
            title: isEn
              ? "Archive Safe Completed Tasks"
              : "一键归档安全已完成任务",
            subtitle:
              donePartition.safeToArchive.length === doneStandaloneTasks.length
                ? isEn
                  ? `Archive ${donePartition.safeToArchive.length} completed task(s)`
                  : `安全归档 ${donePartition.safeToArchive.length} 个已完成任务`
                : isEn
                ? `${donePartition.safeToArchive.length} safe to archive · ${doneStandaloneTasks.length - donePartition.safeToArchive.length} protected`
                : `可安全归档 ${donePartition.safeToArchive.length} 个 · 保护跳过 ${doneStandaloneTasks.length - donePartition.safeToArchive.length} 个`,
            badge: String(donePartition.safeToArchive.length),
            keywords: ["archive", "done", "归档", "清理", "已完成"],
          },
        ]
      : []),
    ...(completedTeams.length > 0
      ? [
          {
            kind: "workspace" as const,
            id: "ws:disband_completed_teams",
            category: "workspace" as const,
            actionId: "disband_completed_teams" as const,
            title: isEn
              ? "Clean Up Completed Teams"
              : "一键解散已完成协作小队",
            subtitle:
              completedTeamsPartition.safeToDisband.length ===
              completedTeams.length
                ? isEn
                  ? `Safely disband ${completedTeamsPartition.safeToDisband.length} completed team(s)`
                  : `安全解散 ${completedTeamsPartition.safeToDisband.length} 个已完成小队`
                : isEn
                ? `${completedTeamsPartition.safeToDisband.length} safe · ${completedTeams.length - completedTeamsPartition.safeToDisband.length} protected`
                : `可安全解散 ${completedTeamsPartition.safeToDisband.length} 个 · 保护跳过 ${completedTeams.length - completedTeamsPartition.safeToDisband.length} 个`,
            badge: String(completedTeamsPartition.safeToDisband.length),
            keywords: ["disband", "team", "解散", "小队", "清理"],
          },
        ]
      : []),
    {
      kind: "workspace",
      id: "ws:run_status_check",
      category: "workspace",
      actionId: "run_status_check",
      title: isEn ? "Run Global Status Check" : "执行全局进度巡检",
      subtitle: isEn
        ? "Ask Master to summarize active tasks, teams, and approvals"
        : "让总控一屏汇总所有活跃任务、协作小队与待审批事项",
      keywords: ["status", "巡检", "进度", "状态", "总览"],
      disabled: isMasterWorking,
    },
    {
      kind: "workspace",
      id: "ws:run_clean_workspaces",
      category: "workspace",
      actionId: "run_clean_workspaces",
      title: isEn ? "Inspect & Clean Workspaces" : "巡检并清理临时工作区",
      subtitle: isEn
        ? "Safely archive done tasks and inspect cleanable worktrees"
        : "安全归档已完成任务并回收无未合并改动的 Worktree",
      keywords: ["clean", "worktree", "清理", "回收", "归档"],
      disabled: isMasterWorking,
    },
    {
      kind: "workspace",
      id: "ws:scan_local_repos",
      category: "workspace",
      actionId: "scan_local_repos",
      title: isEn ? "Scan Local Git Repositories" : "扫描本地 Git 仓库",
      subtitle: isEn
        ? "Prefill prompt to discover and connect local repos"
        : "让总控扫描本地目录并发现可接入的 Git 仓库",
      keywords: ["scan", "repo", "git", "扫描", "仓库", "接入"],
    },
    {
      kind: "workspace",
      id: "ws:pick_project_folder",
      category: "workspace",
      actionId: "pick_project_folder",
      title: isEn ? "Connect Local Folder as Project" : "选择本地文件夹接入项目",
      subtitle: isEn
        ? "Open system folder picker to register a project"
        : "打开系统目录选择器，一键将本地目录接入项目列表",
      keywords: ["folder", "project", "add", "目录", "文件夹", "接入项目"],
    },
    ...(hasMessages
      ? [
          {
            kind: "workspace" as const,
            id: "ws:new_master_session",
            category: "workspace" as const,
            actionId: "new_master_session" as const,
            title: isEn ? "Start New Master Session" : "归档当前对话并开启新会话",
            subtitle: isEn
              ? "Archive current chat while preserving all projects and tasks"
              : "当前对话自动归档沉淀，所有项目与任务均完整保留",
            keywords: ["new", "session", "reset", "新会话", "重置", "清空"],
            disabled: isMasterWorking,
          },
        ]
      : []),
    {
      kind: "workspace",
      id: "ws:toggle_compact",
      category: "workspace",
      actionId: "toggle_compact",
      title: compact
        ? isEn
          ? "Expand Full Console View"
          : "展开完整总控台视图"
        : isEn
        ? "Switch to Mini Always-on-Top Mode"
        : "切换迷你置顶浮窗模式",
      subtitle: isEn
        ? "Toggle compact floating window mode"
        : "快速在完整视图与迷你置顶浮窗间切换",
      shortcut: "⌘M",
      keywords: ["compact", "mini", "浮窗", "迷你", "展开"],
    },
    {
      kind: "workspace",
      id: "ws:cycle_theme",
      category: "workspace",
      actionId: "cycle_theme",
      title: isEn ? "Cycle Appearance Theme" : "切换外观主题",
      subtitle: isEn
        ? `Current theme: ${themeLabel}`
        : `当前主题：${themeLabel}（点击切换深色 / 浅色 / 跟随系统）`,
      keywords: ["theme", "dark", "light", "主题", "深色", "浅色", "外观"],
    },
    {
      kind: "workspace",
      id: "ws:open_settings",
      category: "workspace",
      actionId: "open_settings",
      title: isEn ? "Open Global Settings" : "打开全局配置总览",
      subtitle: isEn
        ? "Configure CLI engines, models, safety policies, and diagnostics"
        : "管理 CLI 引擎、模型、权限安全上限与诊断信息",
      keywords: ["settings", "config", "model", "设置", "配置", "模型", "引擎"],
    },
    {
      kind: "workspace",
      id: "ws:open_onboarding",
      category: "workspace",
      actionId: "open_onboarding",
      title: isEn ? "Open Quickstart Guide" : "打开新手指引与功能导览",
      subtitle: isEn
        ? "Review setup checklist and interactive tour"
        : "查看环境检查清单与交互式功能导览",
      keywords: ["help", "onboarding", "guide", "新手", "指引", "帮助", "导览"],
    },
  ];

  const workspaceItems = workspaceCandidates.filter((entry) =>
    matchesQuery(tokens, [entry.title, entry.subtitle, ...entry.keywords])
  );

  // 4. Active Standalone Tasks
  const taskItems: QuickActionItem[] = activeStandaloneTasks
    .map((task): QuickActionItem => {
      const receipts = verificationsByTask[task.id];
      const latestVerification =
        receipts && receipts.length > 0 ? receipts[0] : null;
      return {
        kind: "task",
        id: `task:${task.id}`,
        category: "tasks",
        title: task.title,
        subtitle: [
          task.projectName,
          task.branchName,
          task.latestStepText,
        ]
          .filter(Boolean)
          .join(" · "),
        keywords: [
          task.projectName,
          task.provider ?? "",
          task.branchName ?? "",
          task.workdir,
          "任务",
          "task",
        ],
        task,
        project: projectById.get(task.projectId),
        latestVerification,
      };
    })
    .filter((entry) =>
      matchesQuery(tokens, [entry.title, entry.subtitle, ...entry.keywords])
    );

  // 5. Active Teams
  const teamItems: QuickActionItem[] = activeTeams
    .map(
      (detail): QuickActionItem => ({
        kind: "team",
        id: `team:${detail.team.id}`,
        category: "teams",
        title: detail.team.title,
        subtitle: detail.members
          .map((m) => `@${m.memberName || m.id.slice(0, 6)}`)
          .join(" · "),
        keywords: [
          detail.team.goal,
          ...detail.members.map((m) => m.memberName ?? ""),
          ...detail.members.map((m) => m.projectName),
          "小队",
          "team",
        ],
        detail,
      })
    )
    .filter((entry) =>
      matchesQuery(tokens, [entry.title, entry.subtitle, ...entry.keywords])
    );

  // 6. Connected Projects
  const projectItems: QuickActionItem[] = projects
    .map(
      (project): QuickActionItem => ({
        kind: "project",
        id: `project:${project.id}`,
        category: "projects",
        title: project.name,
        subtitle: project.description || project.path,
        keywords: [project.path, project.description, "项目", "project", "repo"],
        project,
      })
    )
    .filter((entry) =>
      matchesQuery(tokens, [entry.title, entry.subtitle, ...entry.keywords])
    );

  const isFiltered = categoryFilter !== "all" || tokens.length > 0;
  const allGroups: QuickActionGroup[] = [
    {
      category: "attention",
      totalCount: attentionItems.length,
      items: isFiltered ? attentionItems : attentionItems.slice(0, 4),
    },
    {
      category: "templates",
      totalCount: templateItems.length,
      items: isFiltered ? templateItems : templateItems.slice(0, 5),
    },
    {
      category: "workspace",
      totalCount: workspaceItems.length,
      items: isFiltered ? workspaceItems : workspaceItems.slice(0, 6),
    },
    {
      category: "tasks",
      totalCount: taskItems.length,
      items: isFiltered ? taskItems : taskItems.slice(0, 5),
    },
    {
      category: "teams",
      totalCount: teamItems.length,
      items: isFiltered ? teamItems : teamItems.slice(0, 4),
    },
    {
      category: "projects",
      totalCount: projectItems.length,
      items: isFiltered ? projectItems : projectItems.slice(0, 5),
    },
  ];

  return allGroups.filter((group) => {
    if (group.items.length === 0) return false;
    if (categoryFilter !== "all" && group.category !== categoryFilter) {
      return false;
    }
    return true;
  });
}

export function flattenQuickActionGroups(
  groups: ReadonlyArray<QuickActionGroup>
): QuickActionItem[] {
  const flat: QuickActionItem[] = [];
  for (const group of groups) {
    for (const item of group.items) {
      flat.push(item);
    }
  }
  return flat;
}

/**
 * Pure guard deciding whether the Global Quick Actions Panel should intercept
 * an `Enter` keypress to run the active row, or let native browser activation
 * handle it (e.g. IME composition or when a non-search button/link has focus).
 */
export function shouldQuickActionsHandleEnterKey(params: {
  isComposing: boolean;
  keyCode?: number;
  activeElementTagName?: string | null;
  activeElementIsSearchInput: boolean;
}): boolean {
  if (params.isComposing || params.keyCode === 229) return false;
  if (params.activeElementIsSearchInput) return true;
  const tag = (params.activeElementTagName ?? "").toUpperCase();
  if (tag === "BUTTON" || tag === "A") return false;
  return true;
}
