import React, { useEffect, useMemo, useState } from "react";
import {
  AtSign,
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
import { useI18n } from "../../i18n";
import {
  appStoreActions,
  selectProjectActiveWorkMap,
  useAppStore,
} from "../../store/appStore";
import { filterProjects } from "../../utils/projectFilter";
import { ConfirmPopover } from "../ConfirmPopover";
import { ProjectActiveBadge } from "../ProjectActiveBadge";
import { ProjectQuickDispatchMenu } from "../ProjectQuickDispatchMenu";
import { ProjectAutonomySection } from "../settings/ProjectAutonomySection";
import { CollapsibleWidgetShell } from "./CollapsibleWidgetShell";
import type { WidgetRenderer } from "./widgetTypes";

export const ProjectsWidget: WidgetRenderer = ({ ctx }) => {
  const { t } = useI18n();
  const tasks = useAppStore((s) => s.tasks);
  const teams = useAppStore((s) => s.teams);
  const projects = useAppStore((s) => s.projects);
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
            const isAutonomyOpen = expandedProjectId === p.id;
            return (
              <div
                key={p.id}
                className="rounded-lg px-3 py-2 bg-tint-subtle hover:bg-tint border border-line-subtle transition-colors space-y-2"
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
                  </div>

                  <div className="flex items-center gap-1 shrink-0">
                    <button
                      type="button"
                      onClick={() =>
                        setExpandedProjectId((cur) =>
                          cur === p.id ? null : p.id
                        )
                      }
                      aria-expanded={isAutonomyOpen}
                      title={t("autonomy.project.configureBtn")}
                      className={`inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] font-medium border transition-colors cursor-pointer ${
                        isAutonomyOpen
                          ? "text-indigo-100 bg-indigo-500/20 border-indigo-400/35"
                          : "text-slate-300 hover:text-indigo-200 bg-canvas hover:bg-tint-strong border-line-subtle"
                      }`}
                    >
                      <SlidersHorizontal className="w-3 h-3" />
                      <span className="hidden sm:inline">
                        {t("autonomy.project.configureBtn")}
                      </span>
                    </button>
                    {ctx.onApplyComposerPrefill && (
                      <ProjectQuickDispatchMenu
                        project={p}
                        onDispatch={ctx.onApplyComposerPrefill}
                      />
                    )}
                    <button
                      type="button"
                      onClick={() => ctx.onQuoteProjectToMaster(p)}
                      title={t("widgets.projects.dispatch")}
                      className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11px] font-medium text-emerald-300 hover:text-emerald-100 bg-emerald-500/10 hover:bg-emerald-500/20 border border-emerald-400/20 cursor-pointer"
                    >
                      <AtSign className="w-3 h-3" />
                      {t("widgets.projects.dispatch")}
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        void api.openInIde(p.path).catch((err) => {
                          appStoreActions.pushToast({
                            type: "error",
                            text: String(err),
                          });
                        })
                      }
                      title={t("topBar.projects.openIde")}
                      className="inline-flex items-center gap-1 px-1.5 py-1 rounded-md text-[11px] text-slate-300 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
                    >
                      <Code2 className="w-3 h-3" />
                      <span className="hidden sm:inline">
                        {t("widgets.projects.openIde")}
                      </span>
                    </button>
                    <button
                      type="button"
                      data-testid={`project-terminal-btn-${p.id}`}
                      onClick={() =>
                        void api.openInTerminal(p.path).catch((err) => {
                          appStoreActions.pushToast({
                            type: "error",
                            text: String(err),
                          });
                        })
                      }
                      title={t("topBar.projects.openTerminal")}
                      aria-label={t("topBar.projects.openTerminal")}
                      className="p-1 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
                    >
                      <Terminal className="w-3.5 h-3.5" />
                    </button>
                    <ConfirmPopover
                      title={t("common.confirm.removeProjectTitle", {
                        name: p.name,
                      })}
                      description={t("common.confirm.removeProjectDesc")}
                      okText={t("common.actions.remove")}
                      cancelText={t("common.actions.cancel")}
                      danger
                      onConfirm={() => ctx.onDeleteProject(p.id)}
                    >
                      <button
                        type="button"
                        title={t("topBar.projects.removeProject")}
                        className="p-1 rounded-md text-slate-500 hover:text-rose-300 hover:bg-rose-500/15 cursor-pointer"
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                      </button>
                    </ConfirmPopover>
                  </div>
                </div>

                {isAutonomyOpen && (
                  <ProjectAutonomySection
                    project={p}
                    globalAutonomyLevel={defaultAutonomyLevel}
                    density="compact"
                  />
                )}
              </div>
            );
          })
        )}
      </div>
    </CollapsibleWidgetShell>
  );
};

