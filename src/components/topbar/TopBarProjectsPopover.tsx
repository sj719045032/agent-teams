import React, { useEffect, useMemo, useState } from "react";
import {
  ChevronDown,
  Code2,
  FolderGit2,
  FolderPlus,
  Search,
  SlidersHorizontal,
  Sparkles,
  Terminal,
  Trash2,
  Workflow,
  X,
} from "lucide-react";
import type { Project, Task, TeamDetail } from "../../types";
import { api } from "../../lib/api";
import { trackUiAction } from "../../lib/uiActionTracker";
import {
  appStoreActions,
  selectPrimaryActiveWorkflow,
  selectProjectActiveWorkMap,
  selectProjectActiveWorkflowMap,
  useAppStore,
} from "../../store/appStore";
import { filterProjects } from "../../utils/projectFilter";
import {
  isWorkflowRunAwaitingGate,
  isWorkflowRunPaused,
} from "../../utils/status";
import {
  getWorkflowRunStatusKey,
  getWorkflowStepKindKey,
} from "../../utils/workflowDisplay";
import { useI18n } from "../../i18n";
import { ONBOARDING_TARGETS } from "../onboarding";
import { ConfirmPopover } from "../ConfirmPopover";
import { ProjectActiveBadge } from "../ProjectActiveBadge";
import { ProjectWorkflowBadge } from "../ProjectWorkflowBadge";
import {
  RowOverflowMenu,
  type RowOverflowMenuItem,
} from "../RowOverflowMenu";

interface TopBarProjectsPopoverProps {
  projects: Project[];
  tasks: Task[];
  teams?: TeamDetail[];
  isOpen: boolean;
  onToggle: () => void;
  onClose: () => void;
  onQuoteProjectToMaster: (project: Project) => void;
  onConfigureProject?: (projectId: string) => void;
  onDeleteProject: (projectId: string) => void;
  onPromptMaster: (text: string, autoSend?: boolean) => void;
}

export const TopBarProjectsPopover: React.FC<TopBarProjectsPopoverProps> = ({
  projects,
  tasks,
  teams = [],
  isOpen,
  onToggle,
  onClose,
  onQuoteProjectToMaster,
  onConfigureProject,
  onDeleteProject,
  onPromptMaster,
}) => {
  const { t, locale } = useI18n();
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const [projectSearch, setProjectSearch] = useState("");

  useEffect(() => {
    if (!isOpen && projectSearch) {
      setProjectSearch("");
    }
  }, [isOpen, projectSearch]);

  const visibleProjects = useMemo(
    () => filterProjects(projects, projectSearch),
    [projects, projectSearch]
  );

  const activeWorkByProject = useMemo(
    () => selectProjectActiveWorkMap(tasks, teams),
    [tasks, teams]
  );

  const activeWorkflowByProject = useMemo(
    () => selectProjectActiveWorkflowMap(workflowRuns),
    [workflowRuns]
  );

  const primaryActiveWorkflow = useMemo(() => {
    const projectIds = new Set(projects.map((p) => p.id));
    return selectPrimaryActiveWorkflow(workflowRuns, projectIds);
  }, [workflowRuns, projects]);

  const primaryWorkflowMeta = useMemo(() => {
    if (!primaryActiveWorkflow) return null;
    const { run, currentStepNumber, totalSteps, currentStep, activeWorkflowCount } =
      primaryActiveWorkflow;
    const projectName =
      projects.find((p) => p.id === run.projectId)?.name ?? run.projectId;
    const progressText =
      totalSteps > 0 ? `${currentStepNumber}/${totalSteps}` : "";
    const stepLabel = currentStep
      ? currentStep.name.trim() || t(getWorkflowStepKindKey(currentStep.kind))
      : run.goal;
    const statusLabel = t(getWorkflowRunStatusKey(run.status));
    const tooltip =
      activeWorkflowCount > 1
        ? t("topBar.projects.activeWorkflowCapsuleTooltipMulti", {
            project: projectName,
            status: statusLabel,
            progress: progressText || "0/0",
            step: stepLabel,
            total: activeWorkflowCount,
          })
        : t("topBar.projects.activeWorkflowCapsuleTooltip", {
            project: projectName,
            status: statusLabel,
            progress: progressText || "0/0",
            step: stepLabel,
          });
    return {
      progressText,
      stepLabel,
      tooltip,
      awaitingGate: isWorkflowRunAwaitingGate(run),
      paused: isWorkflowRunPaused(run),
      extraCount: Math.max(0, activeWorkflowCount - 1),
    };
  }, [primaryActiveWorkflow, projects, t]);

  const handlePickFolderToMaster = async () => {
    const dir = await api.pickDirectory();
    if (!dir) return;
    onClose();
    const prompt =
      locale === "en-US"
        ? `Please connect local directory \`${dir}\` to the project list.`
        : `请把本地目录 \`${dir}\` 接入项目列表。`;
    onPromptMaster(prompt, true);
  };

  return (
    <div
      className="relative"
      data-onboarding-target={ONBOARDING_TARGETS.TOPBAR_PROJECTS}
    >
      <button
        type="button"
        onClick={onToggle}
        title={primaryWorkflowMeta?.tooltip}
        className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer ${
          isOpen
            ? "bg-indigo-500/20 text-indigo-100 border-indigo-400/40"
            : primaryWorkflowMeta?.awaitingGate
            ? "bg-amber-500/12 text-amber-200 border-amber-400/35 hover:bg-amber-500/20"
            : primaryWorkflowMeta
            ? "bg-indigo-500/12 text-indigo-100 border-indigo-400/30 hover:bg-indigo-500/20"
            : "bg-tint text-slate-300 border-line hover:bg-tint-strong"
        }`}
      >
        <FolderGit2 className="w-3 h-3 text-indigo-400 shrink-0" />
        <span className="tabular-nums shrink-0">
          {projects.length > 0
            ? t("topBar.projects.count", { count: projects.length })
            : t("topBar.projects.connect")}
        </span>
        {primaryWorkflowMeta && (
          <span
            data-testid="topbar-projects-workflow-pill"
            data-workflow-progress={primaryWorkflowMeta.progressText}
            className={`inline-flex items-center gap-1 pl-1.5 ml-0.5 border-l text-[10.5px] max-w-[160px] ${
              primaryWorkflowMeta.awaitingGate
                ? "border-amber-400/35 text-amber-200"
                : primaryWorkflowMeta.paused
                ? "border-amber-400/25 text-amber-200/90"
                : "border-indigo-400/30 text-indigo-200"
            }`}
          >
            <Workflow className="w-2.5 h-2.5 shrink-0" />
            {primaryWorkflowMeta.progressText && (
              <span className="font-mono tabular-nums shrink-0">
                {primaryWorkflowMeta.progressText}
              </span>
            )}
            {primaryWorkflowMeta.stepLabel && (
              <span className="truncate max-w-[84px] opacity-90">
                {primaryWorkflowMeta.stepLabel}
              </span>
            )}
            {primaryWorkflowMeta.extraCount > 0 && (
              <span className="font-mono text-[9.5px] opacity-75 shrink-0">
                +{primaryWorkflowMeta.extraCount}
              </span>
            )}
          </span>
        )}
        <ChevronDown
          className={`w-3 h-3 opacity-70 transition-transform shrink-0 ${
            isOpen ? "rotate-180" : ""
          }`}
        />
      </button>

      {isOpen && (
        <div className="absolute left-0 top-full mt-2 w-[420px] max-w-[92vw] rounded-2xl bg-card border border-line-strong shadow-[0_20px_60px_rgba(0,0,0,0.75)] overflow-hidden z-50">
          <div className="px-3.5 py-2.5 border-b border-line-subtle bg-card-header flex items-center justify-between">
            <span className="text-[12px] font-medium text-slate-200">
              {t("topBar.projects.header", { count: projects.length })}
            </span>
            <span className="text-[10.5px] text-slate-500">
              {t("topBar.projects.dropHint")}
            </span>
          </div>

          {projects.length > 0 && (
            <div className="px-3 py-2 border-b border-line-subtle bg-panel">
              <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-tint border border-line-subtle focus-within:border-indigo-400/40 transition-colors">
                <Search className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                <input
                  value={projectSearch}
                  onChange={(e) => setProjectSearch(e.target.value)}
                  placeholder={t("topBar.projects.searchPlaceholder")}
                  className="w-full bg-transparent text-[12px] text-slate-200 placeholder:text-slate-500 focus:outline-none"
                />
                {projectSearch && (
                  <button
                    type="button"
                    onClick={() => setProjectSearch("")}
                    aria-label={t("topBar.projects.clearSearch")}
                    title={t("topBar.projects.clearSearch")}
                    className="p-0.5 rounded text-slate-500 hover:text-slate-200 hover:bg-tint-strong cursor-pointer shrink-0"
                  >
                    <X className="w-3 h-3" />
                  </button>
                )}
              </div>
            </div>
          )}

          <div className="max-h-[340px] overflow-y-auto p-2 space-y-1">
            {projects.length === 0 ? (
              <div className="py-8 px-4 text-center text-[12px] text-slate-400 space-y-2">
                <p>{t("topBar.projects.emptyTitle")}</p>
                <p className="text-[11px] text-slate-500">
                  {t("topBar.projects.emptyDesc")}
                </p>
              </div>
            ) : visibleProjects.length === 0 ? (
              <div className="py-8 px-4 text-center text-[12px] text-slate-500">
                {t("topBar.projects.emptySearch")}
              </div>
            ) : (
              visibleProjects.map((p) => {
                const activeWork = activeWorkByProject.get(p.id);
                const activeWorkflow = activeWorkflowByProject.get(p.id);
                const hasCustomPolicy = Boolean(
                  p.verifyCommand?.trim() ||
                    p.autonomyOverride ||
                    (p.deliveryPolicy &&
                      p.deliveryPolicy !== "keep_worktree_for_review")
                );
                const overflowItems: RowOverflowMenuItem[] = [
                  {
                    id: "project.open_terminal",
                    label: t("topBar.projects.openTerminal"),
                    icon: <Terminal className="w-3.5 h-3.5 text-slate-400" />,
                    testId: `topbar-project-terminal-${p.id}`,
                    onSelect: () => {
                      void api.openInTerminal(p.path).catch((err) => {
                        appStoreActions.pushToast({
                          type: "error",
                          text: String(err),
                        });
                      });
                    },
                  },
                ];
                if (onConfigureProject) {
                  overflowItems.push({
                    id: "project.configure",
                    label: t("topBar.projects.configureProject"),
                    icon: (
                      <SlidersHorizontal
                        className={`w-3.5 h-3.5 ${
                          hasCustomPolicy
                            ? "text-indigo-300"
                            : "text-slate-400"
                        }`}
                      />
                    ),
                    testId: `topbar-project-settings-${p.id}`,
                    onSelect: () => {
                      onClose();
                      onConfigureProject(p.id);
                    },
                  });
                }
                overflowItems.push({
                  id: "project.remove",
                  dividerBefore: true,
                  render: ({ closeMenu, dangerItemClassName, trackClick }) => (
                    <ConfirmPopover
                      title={t("common.confirm.removeProjectTitle", {
                        name: p.name,
                      })}
                      description={t("common.confirm.removeProjectDesc")}
                      okText={t("common.actions.remove")}
                      cancelText={t("common.actions.cancel")}
                      danger
                      onConfirm={() => {
                        trackClick("project.remove");
                        closeMenu();
                        onDeleteProject(p.id);
                      }}
                    >
                      <button
                        type="button"
                        role="menuitem"
                        title={t("topBar.projects.removeProject")}
                        className={dangerItemClassName}
                      >
                        <Trash2 className="w-3.5 h-3.5 shrink-0" />
                        <span className="truncate">
                          {t("topBar.projects.removeProject")}
                        </span>
                      </button>
                    </ConfirmPopover>
                  ),
                });

                return (
                  <div
                    key={p.id}
                    onClick={() => {
                      trackUiAction(
                        "project.quote_to_master",
                        "topbar_projects_popover"
                      );
                      onClose();
                      onQuoteProjectToMaster(p);
                    }}
                    className="group rounded-xl px-3 py-2 bg-tint-subtle hover:bg-tint border border-line-subtle hover:border-indigo-400/30 transition-colors cursor-pointer"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-1.5 min-w-0">
                        <span className="text-[12.5px] font-medium text-slate-100 truncate">
                          {p.name}
                        </span>
                        <ProjectActiveBadge summary={activeWork} />
                      </div>

                      <div
                        className="flex items-center gap-0.5 opacity-85 group-hover:opacity-100 shrink-0"
                        onClick={(e) => e.stopPropagation()}
                      >
                        <button
                          type="button"
                          onClick={() => {
                            trackUiAction(
                              "project.open_ide",
                              "topbar_projects_popover"
                            );
                            void api.openInIde(p.path).catch((err) => {
                              appStoreActions.pushToast({
                                type: "error",
                                text: String(err),
                              });
                            });
                          }}
                          title={t("topBar.projects.openIde")}
                          className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[11px] text-slate-300 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
                        >
                          <Code2 className="w-3.5 h-3.5" />
                          <span>{t("widgets.projects.openIde")}</span>
                        </button>
                        <RowOverflowMenu
                          items={overflowItems}
                          testId={`topbar-project-overflow-${p.id}`}
                          title={t("artifactDrawer.git.moreActions")}
                          telemetrySurface="topbar_projects_popover"
                        />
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
                    <ProjectWorkflowBadge summary={activeWorkflow} />
                  </div>
                );
              })
            )}
          </div>

          {/* AI-Native Project Actions Footer */}
          <div className="px-3 py-2 border-t border-line-subtle bg-panel flex items-center justify-between gap-2">
            <button
              type="button"
              onClick={() => {
                onClose();
                onPromptMaster(t("composer.scanReposTemplate"), false);
              }}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/18 hover:bg-indigo-500/28 border border-indigo-400/30 cursor-pointer"
            >
              <Sparkles className="w-3 h-3" />
              {t("topBar.projects.scanRepos")}
            </button>

            <button
              type="button"
              onClick={() => void handlePickFolderToMaster()}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] text-slate-300 hover:text-slate-100 bg-tint hover:bg-tint-strong border border-line cursor-pointer"
            >
              <FolderPlus className="w-3.5 h-3.5 text-slate-400" />
              {t("topBar.projects.pickFolder")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
};
