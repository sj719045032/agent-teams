import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronDown,
  PauseCircle,
  Search,
  ShieldAlert,
  Workflow,
  X,
} from "lucide-react";
import type { Project, Task, TeamDetail, WorkflowRun } from "../../types";
import {
  createWorkflowProjectLookup,
  resolveWorkflowRunProjects,
  selectActiveWorkflowRuns,
  selectTerminalWorkflowRuns,
  selectWorkflowRunCounts,
} from "../../store/appStore";
import { getWorkflowStepKindKey } from "../../utils/workflowDisplay";
import { useWorkflowRunControl } from "../../hooks/useWorkflowRunControl";
import { useI18n } from "../../i18n";
import { WorkflowRunCard } from "../WorkflowRunCard";
import type { ArtifactTab } from "../TaskArtifactDrawer";

export type WorkflowPopoverTab = "active" | "history";

/**
 * Picks the initial/on-open tab for `TopBarWorkflowsPopover`:
 * defaults to `"history"` only when there are zero active runs and at least one terminal run.
 */
export function resolveDefaultWorkflowPopoverTab(
  activeCount: number,
  terminalCount: number
): WorkflowPopoverTab {
  return activeCount > 0 || terminalCount === 0 ? "active" : "history";
}

/**
 * Computes popover state transitions on open/close edges only.
 * Returning `nextTab: undefined` while already open (`wasOpen && isOpen`) guarantees
 * user-initiated clicks on an empty tab (e.g. "History (0)" or "Active (0)") are never
 * overridden back to the other tab.
 */
export function resolveWorkflowPopoverOpenTransition(params: {
  wasOpen: boolean;
  isOpen: boolean;
  activeCount: number;
  terminalCount: number;
}): { nextTab?: WorkflowPopoverTab; clearSearch: boolean } {
  if (params.isOpen && !params.wasOpen) {
    return {
      nextTab: resolveDefaultWorkflowPopoverTab(
        params.activeCount,
        params.terminalCount
      ),
      clearSearch: false,
    };
  }
  if (!params.isOpen && params.wasOpen) {
    return { clearSearch: true };
  }
  return { clearSearch: false };
}

/**
 * Creates the close-popover-first navigation handlers passed from `TopBarWorkflowsPopover`
 * into `WorkflowRunCard`, ensuring clicking any linked step closes the popover before
 * opening the target Task or Team drawer.
 */
export function createWorkflowPopoverNavigationHandlers(params: {
  onClose: () => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId?: string) => void;
}): {
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId: string) => void;
} {
  return {
    onInspectTask: (taskId: string, tab?: ArtifactTab) => {
      params.onClose();
      params.onInspectTask(taskId, tab);
    },
    onOpenTeamBoard: params.onOpenTeamBoard
      ? (teamId: string) => {
          params.onClose();
          params.onOpenTeamBoard?.(teamId);
        }
      : undefined,
  };
}

interface TopBarWorkflowsPopoverProps {
  workflowRuns: WorkflowRun[];
  projects: Project[];
  tasks: Task[];
  teams?: TeamDetail[];
  isOpen: boolean;
  onToggle: () => void;
  onClose: () => void;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onOpenTeamBoard?: (teamId?: string) => void;
}

export const TopBarWorkflowsPopover: React.FC<TopBarWorkflowsPopoverProps> = ({
  workflowRuns,
  projects,
  tasks,
  teams = [],
  isOpen,
  onToggle,
  onClose,
  onInspectTask,
  onOpenTeamBoard,
}) => {
  const { t } = useI18n();
  const { isRunBusy, handleControl } = useWorkflowRunControl(
    "topbar_workflows_popover"
  );

  const counts = useMemo(
    () => selectWorkflowRunCounts(workflowRuns),
    [workflowRuns]
  );
  const activeRuns = useMemo(
    () => selectActiveWorkflowRuns(workflowRuns),
    [workflowRuns]
  );
  const terminalRuns = useMemo(
    () => selectTerminalWorkflowRuns(workflowRuns),
    [workflowRuns]
  );

  const [workflowFilter, setWorkflowFilter] = useState<WorkflowPopoverTab>(() =>
    resolveDefaultWorkflowPopoverTab(activeRuns.length, terminalRuns.length)
  );
  const [workflowSearch, setWorkflowSearch] = useState("");
  const wasOpenRef = useRef(isOpen);

  useEffect(() => {
    const transition = resolveWorkflowPopoverOpenTransition({
      wasOpen: wasOpenRef.current,
      isOpen,
      activeCount: activeRuns.length,
      terminalCount: terminalRuns.length,
    });
    wasOpenRef.current = isOpen;

    if (transition.nextTab) {
      setWorkflowFilter(transition.nextTab);
    }
    if (transition.clearSearch) {
      setWorkflowSearch((prev) => (prev ? "" : prev));
    }
  }, [isOpen, activeRuns.length, terminalRuns.length]);

  const projectLookup = useMemo(
    () => createWorkflowProjectLookup(projects, tasks, teams),
    [projects, tasks, teams]
  );

  const generalWorkspaceLabel = t("common.generalWorkspace");

  const projectSummaryByRunId = useMemo(() => {
    const map = new Map<
      string,
      ReturnType<typeof resolveWorkflowRunProjects>
    >();
    for (const run of workflowRuns) {
      map.set(
        run.id,
        resolveWorkflowRunProjects(run, projectLookup, generalWorkspaceLabel)
      );
    }
    return map;
  }, [workflowRuns, projectLookup, generalWorkspaceLabel]);

  const visibleRuns = useMemo(() => {
    const base = workflowFilter === "active" ? activeRuns : terminalRuns;
    const q = workflowSearch.trim().toLowerCase();
    if (!q) return base;
    return base.filter((run) => {
      if (run.goal.toLowerCase().includes(q)) return true;
      const summary = projectSummaryByRunId.get(run.id);
      if (summary?.labels.some((label) => label.toLowerCase().includes(q))) {
        return true;
      }
      return run.steps.some((step) => {
        const label =
          step.name.trim() || t(getWorkflowStepKindKey(step.kind));
        return label.toLowerCase().includes(q);
      });
    });
  }, [
    workflowFilter,
    activeRuns,
    terminalRuns,
    workflowSearch,
    projectSummaryByRunId,
    t,
  ]);

  const popoverNavHandlers = useMemo(
    () =>
      createWorkflowPopoverNavigationHandlers({
        onClose,
        onInspectTask,
        onOpenTeamBoard,
      }),
    [onClose, onInspectTask, onOpenTeamBoard]
  );

  const showSearch =
    workflowRuns.length > 3 || workflowSearch.trim().length > 0;

  const hasAwaitingGate = counts.awaitingGateCount > 0;
  const hasRunning = counts.runningCount > 0;
  const hasPausedOnly =
    !hasAwaitingGate && !hasRunning && counts.pausedCount > 0;

  const capsuleTone = isOpen
    ? "bg-indigo-500/22 text-indigo-100 border-indigo-400/45"
    : hasAwaitingGate
    ? "bg-amber-500/12 text-amber-200 border-amber-400/35 hover:bg-amber-500/20"
    : hasRunning
    ? "bg-indigo-500/12 text-indigo-100 border-indigo-400/35 hover:bg-indigo-500/20"
    : hasPausedOnly
    ? "bg-amber-500/10 text-amber-200/95 border-amber-400/28 hover:bg-amber-500/18"
    : "bg-tint text-slate-300 border-line hover:bg-tint-strong";

  const capsuleLabel = hasAwaitingGate
    ? t("topBar.workflows.awaitingGate", { count: counts.awaitingGateCount })
    : hasRunning
    ? t("topBar.workflows.active", { count: counts.activeCount })
    : hasPausedOnly
    ? t("topBar.workflows.paused", { count: counts.pausedCount })
    : t("topBar.workflows.idle");

  return (
    <div className="relative">
      <button
        type="button"
        data-testid="topbar-workflows-trigger"
        data-workflow-active-count={counts.activeCount}
        data-workflow-awaiting-gate={counts.awaitingGateCount}
        onClick={onToggle}
        className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer shrink-0 ${capsuleTone}`}
      >
        {hasAwaitingGate ? (
          <ShieldAlert className="w-3 h-3 text-amber-400 shrink-0" />
        ) : hasRunning ? (
          <span className="w-1.5 h-1.5 rounded-full bg-indigo-400 status-pulse shrink-0" />
        ) : hasPausedOnly ? (
          <PauseCircle className="w-3 h-3 text-amber-400 shrink-0" />
        ) : (
          <Workflow className="w-3 h-3 text-slate-400 shrink-0" />
        )}
        <span className="tabular-nums">{capsuleLabel}</span>
        <ChevronDown
          className={`w-3 h-3 opacity-70 transition-transform shrink-0 ${
            isOpen ? "rotate-180" : ""
          }`}
        />
      </button>

      {isOpen && (
        <div
          data-testid="topbar-workflows-popover"
          className="absolute left-0 top-full mt-2 w-[460px] max-w-[92vw] rounded-2xl bg-card border border-line-strong shadow-[0_20px_60px_rgba(0,0,0,0.75)] overflow-hidden z-50"
        >
          {/* Popover Header: Active vs History Tabs */}
          <div className="px-3.5 py-2.5 border-b border-line-subtle flex items-center justify-between gap-2 bg-card-header">
            <div className="flex items-center gap-1">
              <button
                type="button"
                data-testid="topbar-workflows-tab-active"
                onClick={() => setWorkflowFilter("active")}
                className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                  workflowFilter === "active"
                    ? "bg-indigo-500/25 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200"
                }`}
              >
                {t("topBar.workflows.tabActive", { count: activeRuns.length })}
              </button>
              <button
                type="button"
                data-testid="topbar-workflows-tab-history"
                onClick={() => setWorkflowFilter("history")}
                className={`px-2 py-0.5 rounded-md text-[11.5px] font-medium cursor-pointer ${
                  workflowFilter === "history"
                    ? "bg-indigo-500/25 text-indigo-200"
                    : "text-slate-400 hover:text-slate-200"
                }`}
              >
                {t("topBar.workflows.tabHistory", {
                  count: terminalRuns.length,
                })}
              </button>
            </div>
          </div>

          {/* Search */}
          {showSearch && (
            <div className="px-3 py-2 border-b border-line-subtle bg-panel">
              <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-tint border border-line-subtle focus-within:border-indigo-400/40 transition-colors">
                <Search className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                <input
                  value={workflowSearch}
                  onChange={(e) => setWorkflowSearch(e.target.value)}
                  placeholder={t("topBar.workflows.searchPlaceholder")}
                  className="w-full bg-transparent text-[12px] text-slate-200 placeholder:text-slate-500 focus:outline-none"
                />
                {workflowSearch && (
                  <button
                    type="button"
                    onClick={() => setWorkflowSearch("")}
                    aria-label={t("topBar.workflows.clearSearch")}
                    title={t("topBar.workflows.clearSearch")}
                    className="p-0.5 rounded text-slate-500 hover:text-slate-200 hover:bg-tint-strong cursor-pointer shrink-0"
                  >
                    <X className="w-3 h-3" />
                  </button>
                )}
              </div>
            </div>
          )}

          {/* Workflow Runs List */}
          <div className="max-h-[440px] overflow-y-auto p-2 space-y-1.5">
            {visibleRuns.length === 0 ? (
              <div className="py-10 text-center text-[12px] text-slate-500">
                {workflowSearch.trim()
                  ? t("topBar.workflows.emptySearch")
                  : workflowFilter === "active"
                  ? t("topBar.workflows.emptyActive")
                  : t("topBar.workflows.emptyHistory")}
              </div>
            ) : (
              visibleRuns.map((run) => (
                <WorkflowRunCard
                  key={run.id}
                  run={run}
                  projectSummary={
                    projectSummaryByRunId.get(run.id) ??
                    resolveWorkflowRunProjects(
                      run,
                      projectLookup,
                      generalWorkspaceLabel
                    )
                  }
                  stepTargetLookup={projectLookup}
                  density="popover"
                  busy={isRunBusy(run.id)}
                  onControl={handleControl}
                  onInspectTask={popoverNavHandlers.onInspectTask}
                  onOpenTeamBoard={popoverNavHandlers.onOpenTeamBoard}
                />
              ))
            )}
          </div>
        </div>
      )}
    </div>
  );
};
