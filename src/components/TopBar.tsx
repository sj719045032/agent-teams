import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  HelpCircle,
  Maximize2,
  Minimize2,
  Settings,
} from "lucide-react";
import type { Project, Task, TeamDetail, WorkflowRun } from "../types";
import { useI18n } from "../i18n";
import { trackUiAction } from "../lib/uiActionTracker";
import { UpdateBadge } from "./UpdateBadge";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { BatonLogo } from "./BatonLogo";
import { selectStandaloneTasks } from "../store/appStore";
import { TopBarTasksPopover } from "./topbar/TopBarTasksPopover";
import { TopBarTeamsPopover } from "./topbar/TopBarTeamsPopover";
import { TopBarWorkflowsPopover } from "./topbar/TopBarWorkflowsPopover";
import { TopBarProjectsPopover } from "./topbar/TopBarProjectsPopover";

export type TopBarMenu = "tasks" | "teams" | "workflows" | "projects";

interface TopBarProps {
  tasks: Task[];
  projects: Project[];
  teams?: TeamDetail[];
  workflowRuns?: WorkflowRun[];
  runningCount: number;
  attentionCount: number;
  compact: boolean;
  onToggleCompact: () => void;
  onOpenSettings: () => void;
  showOnboardingTrigger?: boolean;
  onOpenOnboarding?: () => void;
  onOpenTeamBoard?: (teamId?: string) => void;
  onResumeTeam?: (teamId: string) => void;
  onRestoreTeam?: (teamId: string) => void;
  onDisbandTeam?: (teamId: string, force?: boolean) => void;
  onDisbandCompletedTeams?: (completedTeams: TeamDetail[]) => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => Promise<void> | void;
  onRunTaskVerification?: (taskId: string) => Promise<void> | void;
  onArchiveTask: (taskId: string, force?: boolean) => void;
  onArchiveAllDone: (doneTasks: Task[]) => void;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onQuoteTeamToMaster?: (detail: TeamDetail) => void;
  onQuoteProjectToMaster: (project: Project) => void;
  onConfigureProject?: (projectId: string) => void;
  onDeleteProject: (projectId: string) => void;
  onPromptMaster: (text: string, autoSend?: boolean) => void;
}

export const TopBar: React.FC<TopBarProps> = React.memo(
  ({
    tasks,
    projects,
    teams = [],
    workflowRuns = [],
    runningCount,
    attentionCount,
    compact,
    onToggleCompact,
    onOpenSettings,
    showOnboardingTrigger = false,
    onOpenOnboarding,
    onOpenTeamBoard,
    onResumeTeam,
    onRestoreTeam,
    onDisbandTeam,
    onDisbandCompletedTeams,
    onInspectTask,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onQuickMerge,
    onRunTaskVerification,
    onArchiveTask,
    onArchiveAllDone,
    onUnarchiveTask,
    onDeleteTask,
    onQuoteTaskToMaster,
    onQuoteTeamToMaster,
    onQuoteProjectToMaster,
    onConfigureProject,
    onDeleteProject,
    onPromptMaster,
  }) => {
    const { t, locale } = useI18n();
    const [openMenu, setOpenMenu] = useState<TopBarMenu | null>(null);
    const menuAreaRef = useRef<HTMLDivElement>(null);

    const handleToggleMenu = useCallback(
      (menu: TopBarMenu, actionName: string) => {
        trackUiAction(actionName, "top_bar");
        setOpenMenu((cur) => (cur === menu ? null : menu));
      },
      []
    );
    const handleCloseMenu = useCallback(() => setOpenMenu(null), []);

    useEffect(() => {
      if (!openMenu) return;
      const onMouseDown = (e: MouseEvent) => {
        const target = e.target as Element | null;
        if (target?.closest?.("[data-confirm-popover='true']")) {
          return;
        }
        if (
          menuAreaRef.current &&
          !menuAreaRef.current.contains(target as Node)
        ) {
          setOpenMenu(null);
        }
      };
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") {
          e.preventDefault();
          setOpenMenu(null);
        }
      };
      document.addEventListener("mousedown", onMouseDown);
      document.addEventListener("keydown", onKey);
      return () => {
        document.removeEventListener("mousedown", onMouseDown);
        document.removeEventListener("keydown", onKey);
      };
    }, [openMenu]);

    // Standalone tasks only — canonical selector from appStore
    const standaloneTasks = useMemo(
      () => selectStandaloneTasks(tasks),
      [tasks]
    );

    return (
      <header
        data-tauri-drag-region
        className="h-11 shrink-0 flex items-center justify-between pl-[80px] pr-3.5 border-b border-line-subtle bg-chrome select-none relative z-30"
      >
        {/* Left: Brand + Transparent AI-Native Capsules */}
        <div
          ref={menuAreaRef}
          data-tauri-drag-region
          className="flex items-center gap-2 min-w-0"
        >
          <div className="flex items-center gap-2 mr-1 shrink-0">
            <BatonLogo className="w-5 h-5 shrink-0 drop-shadow-[0_1px_4px_rgba(99,102,241,0.35)]" />
            <span className="text-[13px] font-semibold tracking-tight text-slate-100">
              {t("topBar.brand")}
            </span>
          </div>

          <TopBarTasksPopover
            standaloneTasks={standaloneTasks}
            runningCount={runningCount}
            attentionCount={attentionCount}
            compact={compact}
            isOpen={openMenu === "tasks"}
            onToggle={() => handleToggleMenu("tasks", "topbar.tasks_popover")}
            onClose={() => setOpenMenu(null)}
            onInspectTask={onInspectTask}
            onStopTask={onStopTask}
            onResumeTask={onResumeTask}
            onQuickApprove={onQuickApprove}
            onQuickMerge={onQuickMerge}
            onRunTaskVerification={onRunTaskVerification}
            onArchiveTask={onArchiveTask}
            onArchiveAllDone={onArchiveAllDone}
            onUnarchiveTask={onUnarchiveTask}
            onDeleteTask={onDeleteTask}
            onQuoteTaskToMaster={onQuoteTaskToMaster}
          />

          {!compact && teams.length > 0 && onOpenTeamBoard && (
            <TopBarTeamsPopover
              teams={teams}
              isOpen={openMenu === "teams"}
              onToggle={() => handleToggleMenu("teams", "topbar.teams_popover")}
              onClose={() => setOpenMenu(null)}
              onOpenTeamBoard={onOpenTeamBoard}
              onInspectTask={onInspectTask}
              onQuoteTeamToMaster={onQuoteTeamToMaster}
              onResumeTeam={onResumeTeam}
              onRestoreTeam={onRestoreTeam}
              onDisbandTeam={onDisbandTeam}
              onDisbandCompletedTeams={onDisbandCompletedTeams}
            />
          )}

          {!compact && workflowRuns.length > 0 && (
            <TopBarWorkflowsPopover
              workflowRuns={workflowRuns}
              projects={projects}
              tasks={tasks}
              teams={teams}
              isOpen={openMenu === "workflows"}
              onToggle={() =>
                handleToggleMenu("workflows", "topbar.workflows_popover")
              }
              onClose={handleCloseMenu}
              onInspectTask={onInspectTask}
              onOpenTeamBoard={onOpenTeamBoard}
            />
          )}

          {!compact && (
            <TopBarProjectsPopover
              projects={projects}
              tasks={tasks}
              teams={teams}
              isOpen={openMenu === "projects"}
              onToggle={() =>
                handleToggleMenu("projects", "topbar.projects_popover")
              }
              onClose={() => setOpenMenu(null)}
              onQuoteProjectToMaster={onQuoteProjectToMaster}
              onConfigureProject={onConfigureProject}
              onDeleteProject={onDeleteProject}
              onPromptMaster={onPromptMaster}
            />
          )}
        </div>

        {/* Right: Minimal Utility Icons Only */}
        <div
          data-tauri-drag-region="false"
          className="flex items-center gap-1.5 shrink-0"
        >
          <UpdateBadge />

          {showOnboardingTrigger && onOpenOnboarding && (
            <button
              type="button"
              data-testid="topbar-onboarding-trigger"
              onClick={() => {
                trackUiAction("topbar.onboarding", "top_bar");
                onOpenOnboarding();
              }}
              title={
                locale === "en-US"
                  ? "Quickstart Guide & Tour"
                  : "新手指引与功能导览"
              }
              className="p-1.5 rounded-lg text-slate-400 hover:text-indigo-200 hover:bg-tint-strong border border-transparent hover:border-line-subtle transition-colors cursor-pointer"
            >
              <HelpCircle className="w-4 h-4" />
            </button>
          )}

          <button
            type="button"
            onClick={() => {
              trackUiAction("topbar.toggle_compact", "top_bar");
              onToggleCompact();
            }}
            title={
              compact
                ? t("topBar.compact.expandTitle")
                : t("topBar.compact.collapseTitle")
            }
            className={`inline-flex items-center gap-1.5 px-2 py-1 rounded-lg text-[12px] font-medium border transition-colors cursor-pointer ${
              compact
                ? "bg-indigo-500/20 text-indigo-200 border-indigo-400/35 hover:bg-indigo-500/30"
                : "text-slate-400 hover:text-slate-200 bg-tint-subtle hover:bg-tint-strong border-line-subtle"
            }`}
          >
            {compact ? (
              <>
                <Maximize2 className="w-3.5 h-3.5" />
                {t("topBar.compact.expand")}
              </>
            ) : (
              <Minimize2 className="w-3.5 h-3.5" />
            )}
          </button>

          <button
            type="button"
            onClick={() => {
              trackUiAction("topbar.open_settings", "top_bar");
              onOpenSettings();
            }}
            title={t("topBar.settings.title")}
            className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong border border-transparent hover:border-line-subtle transition-colors cursor-pointer"
          >
            <Settings className="w-4 h-4" />
          </button>
        </div>
      </header>
    );
  }
);
