import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  HelpCircle,
  Inbox,
  Maximize2,
  Minimize2,
  Monitor,
  Moon,
  Settings,
  Sun,
  Zap,
} from "lucide-react";
import type { AttentionCounts, Project, Task, TeamDetail } from "../types";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";
import { UpdateBadge } from "./UpdateBadge";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import type { ComposerPrefill } from "./composer/mentionHelpers";
import { BatonLogo } from "./BatonLogo";
import {
  EMPTY_ATTENTION_COUNTS,
  selectHasUrgentAttention,
  selectStandaloneTasks,
} from "../store/appStore";
import { TopBarTasksPopover } from "./topbar/TopBarTasksPopover";
import { TopBarTeamsPopover } from "./topbar/TopBarTeamsPopover";
import { TopBarProjectsPopover } from "./topbar/TopBarProjectsPopover";

interface TopBarProps {
  tasks: Task[];
  projects: Project[];
  teams?: TeamDetail[];
  runningCount: number;
  attentionCount: number;
  attentionCounts?: AttentionCounts;
  attentionDrawerOpen?: boolean;
  onToggleAttentionInbox?: () => void;
  onOpenQuickActions?: () => void;
  compact: boolean;
  onToggleCompact: () => void;
  onOpenSettings: () => void;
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
  onApplyComposerPrefill?: (prefill: ComposerPrefill) => void;
  onConfigureProject?: (projectId: string) => void;
  onDeleteProject: (projectId: string) => void;
  onPromptMaster: (text: string, autoSend?: boolean) => void;
}

export const TopBar: React.FC<TopBarProps> = React.memo(
  ({
    tasks,
    projects,
    teams = [],
    runningCount,
    attentionCount,
    attentionCounts = EMPTY_ATTENTION_COUNTS,
    attentionDrawerOpen = false,
    onToggleAttentionInbox,
    onOpenQuickActions,
    compact,
    onToggleCompact,
    onOpenSettings,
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
    onApplyComposerPrefill,
    onConfigureProject,
    onDeleteProject,
    onPromptMaster,
  }) => {
    const { t, locale } = useI18n();
    const { theme, cycleTheme } = useTheme();
    const themeModeLabel =
      theme === "light"
        ? t("topBar.theme.light")
        : theme === "system"
        ? t("topBar.theme.system")
        : t("topBar.theme.dark");
    const [openMenu, setOpenMenu] = useState<
      "tasks" | "teams" | "projects" | null
    >(null);
    const menuAreaRef = useRef<HTMLDivElement>(null);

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

    const hasUrgentAttention = selectHasUrgentAttention(attentionCounts);
    const attentionTooltip =
      attentionCounts.total > 0
        ? t("topBar.attention.tooltipBreakdown", {
            approvals: attentionCounts.pendingApprovals,
            verify: attentionCounts.verificationExhausted,
            delivery: attentionCounts.readyForDelivery,
          })
        : t("topBar.attention.tooltipEmpty");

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
            onToggle={() =>
              setOpenMenu((cur) => (cur === "tasks" ? null : "tasks"))
            }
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
              onToggle={() =>
                setOpenMenu((cur) => (cur === "teams" ? null : "teams"))
              }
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

          {onToggleAttentionInbox && (
            <button
              type="button"
              data-testid="topbar-attention-trigger"
              onClick={() => {
                setOpenMenu(null);
                onToggleAttentionInbox();
              }}
              title={attentionTooltip}
              aria-label={attentionTooltip}
              aria-pressed={attentionDrawerOpen}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer shrink-0 ${
                attentionDrawerOpen
                  ? "bg-indigo-500/22 text-indigo-100 border-indigo-400/45"
                  : attentionCounts.pendingApprovals > 0
                  ? "bg-rose-500/15 text-rose-200 border-rose-400/40 hover:bg-rose-500/24"
                  : attentionCounts.verificationExhausted > 0
                  ? "bg-amber-500/15 text-amber-200 border-amber-400/40 hover:bg-amber-500/24"
                  : attentionCounts.readyForDelivery > 0
                  ? "bg-emerald-500/12 text-emerald-200 border-emerald-400/35 hover:bg-emerald-500/20"
                  : "bg-tint text-slate-400 border-line hover:bg-tint-strong hover:text-slate-200"
              }`}
            >
              <Inbox
                className={`w-3.5 h-3.5 shrink-0 ${
                  attentionDrawerOpen
                    ? "text-indigo-300"
                    : attentionCounts.pendingApprovals > 0
                    ? "text-rose-300"
                    : attentionCounts.verificationExhausted > 0
                    ? "text-amber-300"
                    : attentionCounts.readyForDelivery > 0
                    ? "text-emerald-300"
                    : "text-slate-400"
                }`}
              />
              {!compact && <span>{t("topBar.attention.label")}</span>}
              {attentionCounts.total > 0 && (
                <span
                  data-testid="topbar-attention-badge"
                  className={`inline-flex items-center justify-center min-w-[18px] h-[18px] px-1 rounded-full text-[10.5px] font-semibold tabular-nums leading-none ${
                    hasUrgentAttention
                      ? "bg-rose-500 text-white"
                      : "bg-emerald-500/25 text-emerald-100 border border-emerald-400/35"
                  }`}
                >
                  {t("topBar.attention.compactCount", {
                    count: attentionCounts.total,
                  })}
                </span>
              )}
            </button>
          )}

          {!compact && (
            <TopBarProjectsPopover
              projects={projects}
              tasks={tasks}
              teams={teams}
              isOpen={openMenu === "projects"}
              onToggle={() =>
                setOpenMenu((cur) => (cur === "projects" ? null : "projects"))
              }
              onClose={() => setOpenMenu(null)}
              onQuoteProjectToMaster={onQuoteProjectToMaster}
              onApplyComposerPrefill={onApplyComposerPrefill}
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
          {onOpenQuickActions && (
            <button
              type="button"
              data-testid="topbar-quick-actions-trigger"
              onClick={() => {
                setOpenMenu(null);
                onOpenQuickActions();
              }}
              title={t("topBar.quickActions.title")}
              aria-label={t("topBar.quickActions.title")}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium text-indigo-200 bg-indigo-500/14 hover:bg-indigo-500/24 border border-indigo-400/30 transition-colors cursor-pointer shrink-0"
            >
              <Zap className="w-3 h-3 text-indigo-300 shrink-0" />
              {!compact && <span>{t("topBar.quickActions.label")}</span>}
              {!compact && (
                <kbd className="hidden md:inline-flex items-center px-1 py-0.2 rounded bg-canvas/70 border border-indigo-400/25 font-mono text-[9.5px] leading-none text-indigo-200/80">
                  ⌘K
                </kbd>
              )}
            </button>
          )}

          <UpdateBadge />

          <button
            type="button"
            onClick={cycleTheme}
            data-testid="topbar-theme-toggle"
            title={t("topBar.theme.toggleTitle", { mode: themeModeLabel })}
            aria-label={t("topBar.theme.toggleTitle", { mode: themeModeLabel })}
            className="p-1.5 rounded-lg text-slate-400 hover:text-indigo-200 hover:bg-tint-strong border border-transparent hover:border-line-subtle transition-colors cursor-pointer"
          >
            {theme === "light" ? (
              <Sun className="w-4 h-4 text-amber-400" />
            ) : theme === "system" ? (
              <Monitor className="w-4 h-4" />
            ) : (
              <Moon className="w-4 h-4" />
            )}
          </button>

          {onOpenOnboarding && (
            <button
              type="button"
              onClick={onOpenOnboarding}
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
            onClick={onToggleCompact}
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
            onClick={onOpenSettings}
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
