import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  CheckCircle2,
  ChevronDown,
  Code2,
  CornerDownLeft,
  FileDiff,
  FolderGit2,
  FolderPlus,
  GitMerge,
  HelpCircle,
  Maximize2,
  Minimize2,
  PauseCircle,
  Play,
  Radar,
  Search,
  Settings,
  ShieldCheck,
  Sparkles,
  Square,
  Terminal,
  Trash2,
  Users,
  XCircle,
} from "lucide-react";
import type { Project, Task, TeamDetail } from "../types";
import { api } from "../lib/api";
import { formatDuration } from "../lib/format";
import { useI18n } from "../i18n";
import { ONBOARDING_TARGETS } from "./onboarding";
import { ConfirmPopover } from "./ConfirmPopover";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import { ProviderBadge } from "./ProviderBadge";
import {
  selectActiveTeams,
  selectDisbandedTeams,
  selectStandaloneTasks,
} from "../store/appStore";

interface TopBarProps {
  tasks: Task[];
  projects: Project[];
  teams?: TeamDetail[];
  runningCount: number;
  attentionCount: number;
  compact: boolean;
  onToggleCompact: () => void;
  onOpenSettings: () => void;
  onOpenOnboarding?: () => void;
  onOpenTeamBoard?: (teamId?: string) => void;
  onDisbandTeam?: (teamId: string) => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onArchiveAllDone: (doneTasks: Task[]) => void;
  onUnarchiveTask: (taskId: string) => void;
  onDeleteTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  onOpenProjectDiff: (
    projectId: string,
    scope?: string,
    commitRef?: string | null
  ) => void;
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
    compact,
    onToggleCompact,
    onOpenSettings,
    onOpenOnboarding,
    onOpenTeamBoard,
    onDisbandTeam,
    onInspectTask,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onQuickMerge,
    onArchiveTask,
    onArchiveAllDone,
    onUnarchiveTask,
    onDeleteTask,
    onQuoteTaskToMaster,
    onOpenProjectDiff,
    onDeleteProject,
    onPromptMaster,
  }) => {
    const { t, locale, formatRelativeTime } = useI18n();
    const [openMenu, setOpenMenu] = useState<
      "tasks" | "teams" | "projects" | null
    >(null);
    const [taskFilter, setTaskFilter] = useState<"active" | "archived">("active");
    const [taskSearch, setTaskSearch] = useState("");
    const [teamFilter, setTeamFilter] = useState<"active" | "disbanded">("active");
    const [teamSearch, setTeamSearch] = useState("");
    const [nowTs, setNowTs] = useState(() => Date.now());
    const menuAreaRef = useRef<HTMLDivElement>(null);

    useEffect(() => {
      if (openMenu !== "tasks" || runningCount === 0) return;
      const t = setInterval(() => setNowTs(Date.now()), 5000);
      return () => clearInterval(t);
    }, [openMenu, runningCount]);

    useEffect(() => {
      if (!openMenu) return;
      const onMouseDown = (e: MouseEvent) => {
        if (
          menuAreaRef.current &&
          !menuAreaRef.current.contains(e.target as Node)
        ) {
          setOpenMenu(null);
        }
      };
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") setOpenMenu(null);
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
    const activeTasks = useMemo(
      () => standaloneTasks.filter((t) => t.status !== "archived"),
      [standaloneTasks]
    );
    const archivedTasks = useMemo(
      () => standaloneTasks.filter((t) => t.status === "archived"),
      [standaloneTasks]
    );
    const doneTasks = useMemo(
      () => activeTasks.filter((t) => t.status === "done"),
      [activeTasks]
    );

    const visibleTasks = useMemo(() => {
      const base = taskFilter === "active" ? activeTasks : archivedTasks;
      const q = taskSearch.trim().toLowerCase();
      const filtered = q
        ? base.filter(
            (t) =>
              t.title.toLowerCase().includes(q) ||
              t.projectName.toLowerCase().includes(q) ||
              t.latestStepText.toLowerCase().includes(q)
          )
        : base;
      const rank = (s: string) =>
        s === "waiting_input"
          ? 0
          : s === "error"
          ? 1
          : s === "running" || s === "queued"
          ? 2
          : s === "stopped"
          ? 3
          : 4;
      return [...filtered].sort((a, b) => {
        const d = rank(a.status) - rank(b.status);
        return d !== 0 ? d : b.lastActivityAt - a.lastActivityAt;
      });
    }, [activeTasks, archivedTasks, taskFilter, taskSearch]);

    // Teams — symmetric Active vs Disbanded selectors from appStore
    const activeTeams = useMemo(() => selectActiveTeams(teams), [teams]);
    const disbandedTeams = useMemo(() => selectDisbandedTeams(teams), [teams]);
    const visibleTeams = useMemo(() => {
      const base = teamFilter === "active" ? activeTeams : disbandedTeams;
      const q = teamSearch.trim().toLowerCase();
      const filtered = q
        ? base.filter(
            (item) =>
              item.team.title.toLowerCase().includes(q) ||
              item.team.goal.toLowerCase().includes(q) ||
              item.members.some((m) =>
                (m.memberName ?? "").toLowerCase().includes(q)
              )
          )
        : base;
      const rank = (item: TeamDetail) => {
        if (item.team.status === "paused") return 0;
        if (
          item.members.some(
            (m) => m.status === "running" || m.status === "queued"
          )
        ) {
          return 1;
        }
        if (item.team.status === "active") return 2;
        if (item.team.status === "completed") return 3;
        return 4;
      };
      return [...filtered].sort((a, b) => {
        const d = rank(a) - rank(b);
        return d !== 0 ? d : b.team.updatedAt - a.team.updatedAt;
      });
    }, [activeTeams, disbandedTeams, teamFilter, teamSearch]);

    const activeCountByProject = useMemo(() => {
      const m = new Map<string, number>();
      for (const t of activeTasks) {
        if (t.status === "running" || t.status === "waiting_input") {
          m.set(t.projectId, (m.get(t.projectId) ?? 0) + 1);
        }
      }
      return m;
    }, [activeTasks]);

    const handlePickFolderToMaster = async () => {
      const dir = await api.pickDirectory();
      if (!dir) return;
      setOpenMenu(null);
      const prompt =
        locale === "en-US"
          ? `Please connect local directory \`${dir}\` to the project list.`
          : `请把本地目录 \`${dir}\` 接入项目列表。`;
      onPromptMaster(prompt, true);
    };

    return (
      <header
        data-tauri-drag-region
        className="h-11 shrink-0 flex items-center justify-between pl-[80px] pr-3.5 border-b border-white/[0.06] bg-[#0b0e15] select-none relative z-30"
      >
        {/* Left: Brand + 2 Transparent AI-Native Capsules */}
        <div
          ref={menuAreaRef}
          data-tauri-drag-region
          className="flex items-center gap-2 min-w-0"
        >
          <div className="flex items-center gap-2 mr-1 shrink-0">
            <div className="w-5 h-5 rounded-md bg-gradient-to-br from-indigo-500 via-violet-500 to-sky-400 flex items-center justify-center shadow-[0_0_12px_rgba(99,102,241,0.4)]">
              <Sparkles className="w-3 h-3 text-white" />
            </div>
            <span className="text-[13px] font-semibold tracking-tight text-white">
              {t("topBar.brand")}
            </span>
          </div>

          {/* Capsule 1: Background Task Radar Popover (always available, compact-friendly) */}
          <div
            className="relative"
            data-onboarding-target={ONBOARDING_TARGETS.TOPBAR_TASKS}
          >
                <button
                  type="button"
                  onClick={() =>
                    setOpenMenu((cur) => (cur === "tasks" ? null : "tasks"))
                  }
                  className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer ${
                    openMenu === "tasks"
                      ? "bg-indigo-500/20 text-indigo-100 border-indigo-400/40"
                      : attentionCount > 0
                      ? "bg-amber-500/12 text-amber-200 border-amber-400/35 hover:bg-amber-500/20"
                      : runningCount > 0
                      ? "bg-sky-500/10 text-sky-200 border-sky-400/30 hover:bg-sky-500/18"
                      : "bg-white/[0.04] text-slate-300 border-white/[0.08] hover:bg-white/[0.08]"
                  }`}
                >
                  {attentionCount > 0 ? (
                    <AlertTriangle className="w-3 h-3 text-amber-400 shrink-0" />
                  ) : runningCount > 0 ? (
                    <span className="w-1.5 h-1.5 rounded-full bg-sky-400 status-pulse shrink-0" />
                  ) : (
                    <Radar className="w-3 h-3 text-slate-400 shrink-0" />
                  )}

                  <span className="tabular-nums">
                    {compact
                      ? attentionCount > 0
                        ? t("topBar.tasks.attention", { count: attentionCount })
                        : runningCount > 0
                        ? t("topBar.tasks.runningCompact", { count: runningCount })
                        : `${activeTasks.length}`
                      : attentionCount > 0 && runningCount > 0
                      ? t("topBar.tasks.runningAndAttention", {
                          running: runningCount,
                          attention: attentionCount,
                        })
                      : attentionCount > 0
                      ? t("topBar.tasks.attention", { count: attentionCount })
                      : runningCount > 0
                      ? t("topBar.tasks.running", { count: runningCount })
                      : activeTasks.length > 0
                      ? t("topBar.tasks.count", { count: activeTasks.length })
                      : t("topBar.tasks.idle")}
                  </span>
                  <ChevronDown
                    className={`w-3 h-3 opacity-70 transition-transform ${
                      openMenu === "tasks" ? "rotate-180" : ""
                    }`}
                  />
                </button>

                {openMenu === "tasks" && (
                  <div className="absolute left-0 top-full mt-2 w-[450px] max-w-[92vw] rounded-2xl bg-[#111522] border border-white/[0.11] shadow-[0_20px_60px_rgba(0,0,0,0.75)] overflow-hidden z-50">
                    {/* Popover Header */}
                    <div className="px-3.5 py-2.5 border-b border-white/[0.07] flex items-center justify-between gap-2 bg-[#141928]">
                      <div className="flex items-center gap-1">
                        <button
                          type="button"
                          onClick={() => setTaskFilter("active")}
                          className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                            taskFilter === "active"
                              ? "bg-indigo-500/25 text-indigo-200"
                              : "text-slate-400 hover:text-slate-200"
                          }`}
                        >
                          {t("topBar.tasks.tabActive", {
                            count: activeTasks.length,
                          })}
                        </button>
                        <button
                          type="button"
                          onClick={() => setTaskFilter("archived")}
                          className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                            taskFilter === "archived"
                              ? "bg-indigo-500/25 text-indigo-200"
                              : "text-slate-400 hover:text-slate-200"
                          }`}
                        >
                          {t("topBar.tasks.tabArchived", {
                            count: archivedTasks.length,
                          })}
                        </button>
                      </div>

                      <div className="flex items-center gap-1.5">
                        {taskFilter === "active" && doneTasks.length > 0 && (
                          <button
                            type="button"
                            onClick={() => onArchiveAllDone(doneTasks)}
                            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.07] cursor-pointer"
                          >
                            <Archive className="w-3 h-3" />
                            {t("topBar.tasks.archiveAllDone")}
                          </button>
                        )}
                      </div>
                    </div>

                    {/* Optional Search */}
                    {(activeTasks.length > 5 || archivedTasks.length > 5) && (
                      <div className="px-3 py-2 border-b border-white/[0.05] bg-[#0e121d]">
                        <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-white/[0.04] border border-white/[0.07]">
                          <Search className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                          <input
                            value={taskSearch}
                            onChange={(e) => setTaskSearch(e.target.value)}
                            placeholder={t("topBar.tasks.searchPlaceholder")}
                            className="w-full bg-transparent text-[12px] text-slate-200 placeholder:text-slate-500 focus:outline-none"
                          />
                        </div>
                      </div>
                    )}

                    {/* Task List */}
                    <div className="max-h-[420px] overflow-y-auto p-2 space-y-1">
                      {visibleTasks.length === 0 ? (
                        <div className="py-10 text-center text-[12px] text-slate-500">
                          {taskFilter === "active"
                            ? t("topBar.tasks.emptyActive")
                            : t("topBar.tasks.emptyArchived")}
                        </div>
                      ) : (
                        visibleTasks.map((task) => {
                          const isRun =
                            task.status === "running" ||
                            task.status === "queued";
                          const isWait = task.status === "waiting_input";
                          const isErr = task.status === "error";
                          const isDone = task.status === "done";
                          const isStop = task.status === "stopped";
                          const isArch = task.status === "archived";
                          const hasDiff =
                            task.diffFilesCount > 0 ||
                            task.diffAdditions > 0 ||
                            task.diffDeletions > 0;

                          return (
                            <div
                              key={task.id}
                              onClick={() => {
                                setOpenMenu(null);
                                onInspectTask(task.id);
                              }}
                              className={`group rounded-xl px-3 py-2 border transition-colors cursor-pointer ${
                                isWait
                                  ? "bg-amber-500/[0.07] border-amber-400/30 hover:border-amber-400/50"
                                  : isErr
                                  ? "bg-rose-500/[0.06] border-rose-500/25 hover:border-rose-400/45"
                                  : isRun
                                  ? "bg-sky-500/[0.05] border-sky-400/25 hover:border-sky-400/45"
                                  : "bg-white/[0.02] border-white/[0.05] hover:bg-white/[0.05] hover:border-white/[0.12]"
                              }`}
                            >
                              <div className="flex items-center justify-between gap-2">
                                <div className="flex items-center gap-1.5 min-w-0 flex-1">
                                  {isRun && (
                                    <span className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0" />
                                  )}
                                  {isWait && (
                                    <AlertTriangle className="w-3.5 h-3.5 text-amber-400 shrink-0" />
                                  )}
                                  {isErr && (
                                    <XCircle className="w-3.5 h-3.5 text-rose-400 shrink-0" />
                                  )}
                                  {isDone && (
                                    <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                                  )}
                                  {isStop && (
                                    <PauseCircle className="w-3.5 h-3.5 text-slate-400 shrink-0" />
                                  )}
                                  {isArch && (
                                    <Archive className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                                  )}
                                  <span className="text-[12.5px] font-medium text-slate-100 truncate">
                                    {task.title}
                                  </span>
                                </div>

                                <span className="text-[10.5px] text-slate-500 tabular-nums shrink-0">
                                  {isRun
                                    ? formatDuration(task.createdAt, nowTs)
                                    : formatRelativeTime(task.lastActivityAt)}
                                </span>
                              </div>

                              <div className="mt-1 flex items-center justify-between gap-2">
                                <div className="flex items-center gap-1.5 min-w-0 text-[11px]">
                                  <span className="text-indigo-300/90 font-medium shrink-0">
                                    {task.projectName}
                                  </span>
                                  <ProviderBadge provider={task.provider} />
                                  {hasDiff && (
                                    <span className="font-mono text-[10.5px] shrink-0">
                                      <span className="text-emerald-400">
                                        +{task.diffAdditions}
                                      </span>{" "}
                                      <span className="text-rose-400">
                                        -{task.diffDeletions}
                                      </span>
                                    </span>
                                  )}
                                  {(isRun || isWait || isErr) && (
                                    <span className="text-slate-400 truncate">
                                      ·{" "}
                                      {isErr
                                        ? task.errorMessage ||
                                          task.latestStepText
                                        : isWait
                                        ? task.waitingReason ||
                                          task.latestStepText
                                        : task.latestStepText}
                                    </span>
                                  )}
                                </div>

                                {/* Compact 1-click actions */}
                                <div
                                  className="flex items-center gap-1 shrink-0"
                                  onClick={(e) => e.stopPropagation()}
                                >
                                  {isWait && (
                                    <button
                                      onClick={() => onQuickApprove(task.id)}
                                      className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded bg-amber-500/25 text-amber-100 hover:bg-amber-500/35 text-[10.5px] font-medium cursor-pointer"
                                    >
                                      <ShieldCheck className="w-3 h-3" />
                                      {t("topBar.tasks.approveShort")}
                                    </button>
                                  )}
                                  {isRun && (
                                    <button
                                      onClick={() => onStopTask(task.id)}
                                      title={t("topBar.tasks.stopTitle")}
                                      className="p-1 rounded text-rose-300 hover:bg-rose-500/20 cursor-pointer"
                                    >
                                      <Square className="w-3 h-3 fill-current" />
                                    </button>
                                  )}
                                  {(isStop || isErr) && (
                                    <button
                                      onClick={() => onResumeTask(task)}
                                      title={
                                        isErr
                                          ? t("common.actions.retry")
                                          : t("common.actions.resume")
                                      }
                                      className="p-1 rounded text-sky-300 hover:bg-sky-500/20 cursor-pointer"
                                    >
                                      <Play className="w-3 h-3 fill-current" />
                                    </button>
                                  )}
                                  {isDone && hasDiff && (
                                    <button
                                      onClick={() => {
                                        setOpenMenu(null);
                                        onInspectTask(task.id, "diff");
                                      }}
                                      title={t("topBar.tasks.viewDiffTitle")}
                                      className="p-1 rounded text-indigo-300 hover:bg-indigo-500/20 cursor-pointer"
                                    >
                                      <FileDiff className="w-3.5 h-3.5" />
                                    </button>
                                  )}
                                  {isDone &&
                                    task.isolationType === "worktree" &&
                                    hasDiff && (
                                      <button
                                        onClick={() => onQuickMerge(task.id)}
                                        title={t("topBar.tasks.mergeTitle")}
                                        className="p-1 rounded text-emerald-300 hover:bg-emerald-500/20 cursor-pointer"
                                      >
                                        <GitMerge className="w-3.5 h-3.5" />
                                      </button>
                                    )}
                                  <button
                                    onClick={() => {
                                      setOpenMenu(null);
                                      onQuoteTaskToMaster(task);
                                    }}
                                    title={t("topBar.tasks.quoteTitle")}
                                    className="p-1 rounded text-slate-400 hover:text-indigo-200 hover:bg-white/[0.08] cursor-pointer"
                                  >
                                    <CornerDownLeft className="w-3.5 h-3.5" />
                                  </button>
                                  {isArch ? (
                                    <button
                                      onClick={() => onUnarchiveTask(task.id)}
                                      title={t("topBar.tasks.unarchiveTitle")}
                                      className="p-1 rounded text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                                    >
                                      <ArchiveRestore className="w-3.5 h-3.5" />
                                    </button>
                                  ) : !isRun ? (
                                    <button
                                      onClick={() => onArchiveTask(task.id)}
                                      title={t("topBar.tasks.archiveTitle")}
                                      className="p-1 rounded text-slate-500 hover:text-slate-200 hover:bg-white/[0.08] cursor-pointer"
                                    >
                                      <Archive className="w-3.5 h-3.5" />
                                    </button>
                                  ) : null}
                                  {isArch && (
                                    <ConfirmPopover
                                      title={t(
                                        "common.confirm.deleteTaskPermanent"
                                      )}
                                      okText={t("common.actions.delete")}
                                      cancelText={t("common.actions.cancel")}
                                      danger
                                      onConfirm={() => onDeleteTask(task.id)}
                                    >
                                      <button
                                        title={t(
                                          "topBar.tasks.deletePermanentTitle"
                                        )}
                                        className="p-1 rounded text-slate-500 hover:text-rose-300 hover:bg-rose-500/15 cursor-pointer"
                                      >
                                        <Trash2 className="w-3.5 h-3.5" />
                                      </button>
                                    </ConfirmPopover>
                                  )}
                                </div>
                              </div>
                            </div>
                          );
                        })
                      )}
                    </div>
                  </div>
                )}
              </div>

              {/* Capsule 1.5: Symmetric Team Collaboration Popover (mirrors Tasks Popover) */}
              {!compact && teams.length > 0 && onOpenTeamBoard && (() => {
                const hasRunning = activeTeams.some((x) =>
                  x.members.some(
                    (m) => m.status === "running" || m.status === "queued"
                  )
                );
                const hasPaused = activeTeams.some(
                  (x) => x.team.status === "paused"
                );
                return (
                  <div className="relative">
                    <button
                      type="button"
                      onClick={() =>
                        setOpenMenu((cur) => (cur === "teams" ? null : "teams"))
                      }
                      className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer ${
                        openMenu === "teams"
                          ? "bg-violet-500/22 text-violet-100 border-violet-400/45"
                          : hasPaused
                          ? "bg-amber-500/12 text-amber-200 border-amber-400/35 hover:bg-amber-500/20"
                          : hasRunning
                          ? "bg-violet-500/15 text-violet-200 border-violet-400/35 hover:bg-violet-500/25"
                          : "bg-white/[0.04] text-slate-300 border-white/[0.08] hover:bg-white/[0.08]"
                      }`}
                    >
                      {hasPaused ? (
                        <AlertTriangle className="w-3 h-3 text-amber-400 shrink-0" />
                      ) : hasRunning ? (
                        <span className="w-1.5 h-1.5 rounded-full bg-violet-400 status-pulse shrink-0" />
                      ) : (
                        <Users className="w-3 h-3 text-violet-400 shrink-0" />
                      )}
                      <span className="tabular-nums">
                        {t("team.topBarCapsule", {
                          count: activeTeams.length,
                        })}
                      </span>
                      <ChevronDown
                        className={`w-3 h-3 opacity-70 transition-transform ${
                          openMenu === "teams" ? "rotate-180" : ""
                        }`}
                      />
                    </button>

                    {openMenu === "teams" && (
                      <div className="absolute left-0 top-full mt-2 w-[450px] max-w-[92vw] rounded-2xl bg-[#111522] border border-white/[0.11] shadow-[0_20px_60px_rgba(0,0,0,0.75)] overflow-hidden z-50">
                        {/* Popover Header: Active vs Disbanded Tabs */}
                        <div className="px-3.5 py-2.5 border-b border-white/[0.07] flex items-center justify-between gap-2 bg-[#141928]">
                          <div className="flex items-center gap-1">
                            <button
                              type="button"
                              onClick={() => setTeamFilter("active")}
                              className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                                teamFilter === "active"
                                  ? "bg-violet-500/25 text-violet-200"
                                  : "text-slate-400 hover:text-slate-200"
                              }`}
                            >
                              {t("team.tabActive", {
                                count: activeTeams.length,
                              })}
                            </button>
                            <button
                              type="button"
                              onClick={() => setTeamFilter("disbanded")}
                              className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                                teamFilter === "disbanded"
                                  ? "bg-violet-500/25 text-violet-200"
                                  : "text-slate-400 hover:text-slate-200"
                              }`}
                            >
                              {t("team.tabDisbanded", {
                                count: disbandedTeams.length,
                              })}
                            </button>
                          </div>
                        </div>

                        {/* Optional Search */}
                        {(activeTeams.length > 5 ||
                          disbandedTeams.length > 5) && (
                          <div className="px-3 py-2 border-b border-white/[0.05] bg-[#0e121d]">
                            <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-white/[0.04] border border-white/[0.07]">
                              <Search className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                              <input
                                value={teamSearch}
                                onChange={(e) => setTeamSearch(e.target.value)}
                                placeholder={t("team.searchPlaceholder")}
                                className="w-full bg-transparent text-[12px] text-slate-200 placeholder:text-slate-500 focus:outline-none"
                              />
                            </div>
                          </div>
                        )}

                        {/* Team Rows */}
                        <div className="max-h-[420px] overflow-y-auto p-2 space-y-1.5">
                          {visibleTeams.length === 0 ? (
                            <div className="py-10 text-center text-[12px] text-slate-500">
                              {teamFilter === "active"
                                ? t("team.emptyActive")
                                : t("team.emptyDisbanded")}
                            </div>
                          ) : (
                            visibleTeams.map((item) => {
                              const isRunning = item.members.some(
                                (m) =>
                                  m.status === "running" ||
                                  m.status === "queued"
                              );
                              const statusMeta =
                                item.team.status === "paused"
                                  ? {
                                      dot: "bg-amber-400",
                                      label: t("team.statusPaused"),
                                      badge:
                                        "bg-amber-500/15 text-amber-200 border-amber-400/30",
                                    }
                                  : item.team.status === "completed"
                                  ? {
                                      dot: "bg-sky-400",
                                      label: t("team.statusCompleted"),
                                      badge:
                                        "bg-sky-500/15 text-sky-200 border-sky-400/30",
                                    }
                                  : item.team.status === "disbanded"
                                  ? {
                                      dot: "bg-slate-600",
                                      label: t("team.statusDisbanded"),
                                      badge:
                                        "bg-slate-500/15 text-slate-400 border-white/[0.08]",
                                    }
                                  : {
                                      dot: isRunning
                                        ? "bg-violet-400 status-pulse"
                                        : "bg-emerald-400",
                                      label: t("team.statusActive"),
                                      badge:
                                        "bg-emerald-500/15 text-emerald-200 border-emerald-400/30",
                                    };

                              return (
                                <div
                                  key={item.team.id}
                                  onClick={() => {
                                    setOpenMenu(null);
                                    onOpenTeamBoard(item.team.id);
                                  }}
                                  className="group rounded-xl border border-white/[0.07] hover:border-violet-400/40 bg-white/[0.025] hover:bg-white/[0.05] px-3 py-2.5 transition-colors cursor-pointer"
                                >
                                  <div className="flex items-center justify-between gap-2">
                                    <div className="flex items-center gap-2 min-w-0">
                                      <span
                                        className={`w-2 h-2 rounded-full shrink-0 ${statusMeta.dot}`}
                                      />
                                      <span className="text-[12.5px] font-medium text-slate-100 truncate">
                                        {item.team.title}
                                      </span>
                                      <span
                                        className={`px-1.5 py-0.2 rounded-full text-[10px] font-medium border shrink-0 ${statusMeta.badge}`}
                                      >
                                        {statusMeta.label}
                                      </span>
                                    </div>
                                    <span className="text-[10.5px] text-slate-500 shrink-0 tabular-nums">
                                      {formatRelativeTime(item.team.updatedAt)}
                                    </span>
                                  </div>

                                  <div className="mt-1.5 flex items-center justify-between gap-2">
                                    <div className="flex items-center gap-1.5 flex-wrap min-w-0">
                                      {item.members.map((m) => (
                                        <span
                                          key={m.id}
                                          className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-white/[0.04] border border-white/[0.06] text-[10.5px] text-slate-300"
                                        >
                                          <span className="font-mono text-indigo-200">
                                            @{m.memberName || m.id.slice(0, 6)}
                                          </span>
                                          <ProviderBadge provider={m.provider} />
                                        </span>
                                      ))}
                                    </div>

                                    {item.team.status !== "disbanded" &&
                                      onDisbandTeam && (
                                        <div
                                          className="shrink-0"
                                          onClick={(e) => e.stopPropagation()}
                                        >
                                          <ConfirmPopover
                                            title={t("team.disbandConfirmTitle")}
                                            description={t(
                                              "team.disbandConfirmDesc"
                                            )}
                                            okText={t("team.disband")}
                                            cancelText={t("common.actions.cancel")}
                                            onConfirm={() =>
                                              onDisbandTeam(item.team.id)
                                            }
                                          >
                                            <button
                                              type="button"
                                              title={t("team.disband")}
                                              className="px-1.5 py-0.5 rounded text-[10.5px] text-slate-400 hover:text-rose-300 hover:bg-rose-500/15 cursor-pointer"
                                            >
                                              {t("team.disband")}
                                            </button>
                                          </ConfirmPopover>
                                        </div>
                                      )}
                                  </div>
                                </div>
                              );
                            })
                          )}
                        </div>
                      </div>
                    )}
                  </div>
                );
              })()}

              {/* Capsule 2: Transparent Projects Popover */}
              {!compact && (
              <div
                className="relative"
                data-onboarding-target={ONBOARDING_TARGETS.TOPBAR_PROJECTS}
              >
                <button
                  type="button"
                  onClick={() =>
                    setOpenMenu((cur) =>
                      cur === "projects" ? null : "projects"
                    )
                  }
                  className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer ${
                    openMenu === "projects"
                      ? "bg-indigo-500/20 text-indigo-100 border-indigo-400/40"
                      : "bg-white/[0.04] text-slate-300 border-white/[0.08] hover:bg-white/[0.08]"
                  }`}
                >
                  <FolderGit2 className="w-3 h-3 text-indigo-400 shrink-0" />
                  <span className="tabular-nums">
                    {projects.length > 0
                      ? t("topBar.projects.count", { count: projects.length })
                      : t("topBar.projects.connect")}
                  </span>
                  <ChevronDown
                    className={`w-3 h-3 opacity-70 transition-transform ${
                      openMenu === "projects" ? "rotate-180" : ""
                    }`}
                  />
                </button>

                {openMenu === "projects" && (
                  <div className="absolute left-0 top-full mt-2 w-[390px] max-w-[90vw] rounded-2xl bg-[#111522] border border-white/[0.11] shadow-[0_20px_60px_rgba(0,0,0,0.75)] overflow-hidden z-50">
                    <div className="px-3.5 py-2.5 border-b border-white/[0.07] bg-[#141928] flex items-center justify-between">
                      <span className="text-[12px] font-medium text-slate-200">
                        {t("topBar.projects.header", { count: projects.length })}
                      </span>
                      <span className="text-[10.5px] text-slate-500">
                        {t("topBar.projects.dropHint")}
                      </span>
                    </div>

                    <div className="max-h-[340px] overflow-y-auto p-2 space-y-1">
                      {projects.length === 0 ? (
                        <div className="py-8 px-4 text-center text-[12px] text-slate-400 space-y-2">
                          <p>{t("topBar.projects.emptyTitle")}</p>
                          <p className="text-[11px] text-slate-500">
                            {t("topBar.projects.emptyDesc")}
                          </p>
                        </div>
                      ) : (
                        projects.map((p) => {
                          const activeCnt = activeCountByProject.get(p.id) ?? 0;
                          return (
                            <div
                              key={p.id}
                              onClick={() => {
                                setOpenMenu(null);
                                onPromptMaster(`@${p.name} `);
                              }}
                              className="group rounded-xl px-3 py-2 bg-white/[0.02] hover:bg-white/[0.05] border border-white/[0.05] hover:border-indigo-400/30 transition-colors cursor-pointer"
                            >
                              <div className="flex items-center justify-between gap-2">
                                <div className="flex items-center gap-1.5 min-w-0">
                                  <span className="text-[12.5px] font-medium text-slate-100 truncate">
                                    {p.name}
                                  </span>
                                  {activeCnt > 0 && (
                                    <span className="text-[10px] px-1.5 py-0.2 rounded bg-sky-500/18 text-sky-300 shrink-0">
                                      {t("topBar.projects.activeCount", {
                                        count: activeCnt,
                                      })}
                                    </span>
                                  )}
                                </div>

                                <div
                                  className="flex items-center gap-0.5 opacity-85 group-hover:opacity-100 shrink-0"
                                  onClick={(e) => e.stopPropagation()}
                                >
                                  <button
                                    onClick={() => {
                                      setOpenMenu(null);
                                      onOpenProjectDiff(p.id, "auto");
                                    }}
                                    title={t("topBar.projects.viewDiff")}
                                    className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[11px] font-medium text-indigo-300 hover:text-indigo-100 hover:bg-indigo-500/20 cursor-pointer"
                                  >
                                    <FileDiff className="w-3.5 h-3.5" />
                                    <span>{t("common.actions.viewDiff")}</span>
                                  </button>
                                  <button
                                    onClick={() => api.openInIde(p.path)}
                                    title={t("topBar.projects.openIde")}
                                    className="p-1 rounded text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                                  >
                                    <Code2 className="w-3.5 h-3.5" />
                                  </button>
                                  <button
                                    onClick={() => api.openInTerminal(p.path)}
                                    title={t("topBar.projects.openTerminal")}
                                    className="p-1 rounded text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                                  >
                                    <Terminal className="w-3.5 h-3.5" />
                                  </button>
                                  <ConfirmPopover
                                    title={t(
                                      "common.confirm.removeProjectTitle",
                                      { name: p.name }
                                    )}
                                    description={t(
                                      "common.confirm.removeProjectDesc"
                                    )}
                                    okText={t("common.actions.remove")}
                                    cancelText={t("common.actions.cancel")}
                                    danger
                                    onConfirm={() => onDeleteProject(p.id)}
                                  >
                                    <button
                                      title={t("topBar.projects.removeProject")}
                                      className="p-1 rounded text-slate-500 hover:text-rose-300 hover:bg-rose-500/15 cursor-pointer"
                                    >
                                      <Trash2 className="w-3.5 h-3.5" />
                                    </button>
                                  </ConfirmPopover>
                                </div>
                              </div>

                              <p
                                className="mt-0.5 text-[11px] font-mono text-slate-500 truncate"
                                title={p.path}
                              >
                                {p.path}
                              </p>
                              {p.description && (
                                <p className="mt-0.5 text-[11px] text-slate-400 truncate">
                                  {p.description}
                                </p>
                              )}
                            </div>
                          );
                        })
                      )}
                    </div>

                    {/* AI-Native Project Actions Footer */}
                    <div className="px-3 py-2 border-t border-white/[0.07] bg-[#0e121d] flex items-center justify-between gap-2">
                      <button
                        type="button"
                        onClick={() => {
                          setOpenMenu(null);
                          onPromptMaster(t("composer.slash.add.template"), false);
                        }}
                        className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/18 hover:bg-indigo-500/28 border border-indigo-400/30 cursor-pointer"
                      >
                        <Sparkles className="w-3 h-3" />
                        {t("topBar.projects.scanRepos")}
                      </button>

                      <button
                        type="button"
                        onClick={() => void handlePickFolderToMaster()}
                        className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] text-slate-300 hover:text-white bg-white/[0.04] hover:bg-white/[0.09] border border-white/[0.08] cursor-pointer"
                      >
                        <FolderPlus className="w-3.5 h-3.5 text-slate-400" />
                        {t("topBar.projects.pickFolder")}
                      </button>
                    </div>
                  </div>
                )}
              </div>
              )}
        </div>

        {/* Right: Minimal Utility Icons Only */}
        <div className="flex items-center gap-1.5 shrink-0">
          {onOpenOnboarding && (
            <button
              type="button"
              onClick={onOpenOnboarding}
              title={
                locale === "en-US"
                  ? "Quickstart Guide & Tour (/guide)"
                  : "新手指引与功能导览 (/guide)"
              }
              className="p-1.5 rounded-lg text-slate-400 hover:text-indigo-200 hover:bg-white/[0.08] border border-transparent hover:border-white/[0.07] transition-colors cursor-pointer"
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
                : "text-slate-400 hover:text-slate-200 bg-white/[0.03] hover:bg-white/[0.08] border-white/[0.06]"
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
            className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] border border-transparent hover:border-white/[0.07] transition-colors cursor-pointer"
          >
            <Settings className="w-4 h-4" />
          </button>
        </div>
      </header>
    );
  }
);
