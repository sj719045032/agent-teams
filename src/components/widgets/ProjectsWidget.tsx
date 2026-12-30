import React, { useEffect, useMemo, useState } from "react";
import {
  Code2,
  FolderGit2,
  FolderPlus,
  Search,
  SlidersHorizontal,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { api } from "../../lib/api";
import { trackUiAction } from "../../lib/uiActionTracker";
import { useI18n } from "../../i18n";
import {
  appStoreActions,
  selectProjectActiveWorkMap,
  selectProjectActiveWorkflowMap,
  useAppStore,
} from "../../store/appStore";
import { filterProjects } from "../../utils/projectFilter";
import { ConfirmPopover } from "../ConfirmPopover";
import { ProjectActiveBadge } from "../ProjectActiveBadge";
import { ProjectWorkflowBadge } from "../ProjectWorkflowBadge";
import {
  RowOverflowMenu,
  type RowOverflowMenuItem,
} from "../RowOverflowMenu";
import { ProjectAutonomySection } from "../settings/ProjectAutonomySection";
import { CollapsibleWidgetShell } from "./CollapsibleWidgetShell";
import type { WidgetRenderer } from "./widgetTypes";

export const ProjectsWidget: WidgetRenderer = ({ ctx }) => {
  const { t } = useI18n();
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const projects = useAppStore((s) => s.projects);
  const workflowRuns = useAppStore((s) => s.workflowRuns);
  const defaultAutonomyLevel = useAppStore(
    (s) => s.settings.defaultAutonomyLevel ?? "milestone"
  );
  const [projectSearch, setProjectSearch] = useState("");
  const [expandedProjectId, setExpandedProjectId] = useState<string | null>(
    null
  );

  useEffect(() => {
    if (projects.length <= 4 && projectSearch) {
      setProjectSearch("");
    }
  }, [projects.length, projectSearch]);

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

  return (
    <CollapsibleWidgetShell
      icon={<FolderGit2 className="w-3.5 h-3.5 text-indigo-400" />}
      title={t("widgets.projects.title")}
      badge={projects.length}
      actions={
        <button
          type="button"
          onClick={() =>
            ctx.onPromptMaster(t("composer.scanReposTemplate"), false)
          }
          className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-300 hover:text-indigo-100 bg-indigo-500/12 hover:bg-indigo-500/22 border border-indigo-400/25 cursor-pointer"
        >
          <FolderPlus className="w-3 h-3" />
          {t("topBar.projects.scanRepos")}
        </button>
      }
    >

      {projects.length > 4 && (
        <div className="px-3 py-2 border-b border-line-subtle bg-field">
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

      <div className="p-2 space-y-1.5">
        {projects.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("widgets.projects.empty")}
          </div>
        ) : visibleProjects.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("topBar.projects.emptySearch")}
          </div>
        ) : (
          visibleProjects.map((p) => {
            const activeWork = activeWorkByProject.get(p.id);
            const activeWorkflow = activeWorkflowByProject.get(p.id);
            const isAutonomyOpen = expandedProjectId === p.id;
            const overflowItems: RowOverflowMenuItem[] = [
              {
                id: "project.open_terminal",
                label: t("topBar.projects.openTerminal"),
                icon: <Terminal className="w-3.5 h-3.5 text-slate-400" />,
                testId: `project-terminal-btn-${p.id}`,
                onSelect: () => {
                  void api.openInTerminal(p.path).catch((err) => {
                    appStoreActions.pushToast({
                      type: "error",
                      text: String(err),
                    });
                  });
                },
              },
              {
                id: "project.configure",
                label: t("autonomy.project.configureBtn"),
                icon: (
                  <SlidersHorizontal
                    className={`w-3.5 h-3.5 ${
                      isAutonomyOpen ? "text-indigo-300" : "text-slate-400"
                    }`}
                  />
                ),
                testId: `project-settings-btn-${p.id}`,
                onSelect: () => {
                  setExpandedProjectId((cur) => (cur === p.id ? null : p.id));
                },
              },
              {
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
                      ctx.onDeleteProject(p.id);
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
              },
            ];

            return (
              <div
                key={p.id}
                onClick={() => {
                  trackUiAction("project.quote_to_master", "projects_widget");
                  ctx.onQuoteProjectToMaster(p);
                }}
                title={t("widgets.projects.dispatch")}
                className="rounded-lg px-3 py-2 bg-tint-subtle hover:bg-tint border border-line-subtle hover:border-indigo-400/30 transition-colors space-y-2 cursor-pointer"
              >
                <div className="flex items-center justify-between gap-2.5 flex-wrap">
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="text-[12.5px] font-medium text-slate-100 truncate">
                        {p.name}
                      </span>
                      <ProjectActiveBadge summary={activeWork} />
                      {p.description && (
                        <span className="text-[11px] text-slate-400 truncate hidden sm:inline">
                          {p.description}
                        </span>
                      )}
                    </div>
                    <p
                      className="text-[11px] font-mono text-slate-500 truncate mt-0.5"
                      title={p.path}
                    >
                      {p.path}
                    </p>
                    <ProjectWorkflowBadge summary={activeWorkflow} />
                  </div>

                  <div
                    className="flex items-center gap-1 shrink-0"
                    onClick={(e) => e.stopPropagation()}
                  >
                    <button
                      type="button"
                      onClick={() => {
                        trackUiAction("project.open_ide", "projects_widget");
                        void api.openInIde(p.path).catch((err) => {
                          appStoreActions.pushToast({
                            type: "error",
                            text: String(err),
                          });
                        });
                      }}
                      title={t("topBar.projects.openIde")}
                      className="inline-flex items-center gap-1 px-1.5 py-1 rounded-md text-[11px] text-slate-300 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
                    >
                      <Code2 className="w-3 h-3" />
                      <span className="hidden sm:inline">
                        {t("widgets.projects.openIde")}
                      </span>
                    </button>
                    <RowOverflowMenu
                      items={overflowItems}
                      testId={`project-overflow-${p.id}`}
                      title={t("artifactDrawer.git.moreActions")}
                      telemetrySurface="projects_widget"
                    />
                  </div>
                </div>

                {isAutonomyOpen && (
                  <div onClick={(e) => e.stopPropagation()}>
                    <ProjectAutonomySection
                      project={p}
                      globalAutonomyLevel={defaultAutonomyLevel}
                      density="compact"
                    />
                  </div>
                )}
              </div>
            );
          })
        )}
      </div>
    </CollapsibleWidgetShell>
  );
};

