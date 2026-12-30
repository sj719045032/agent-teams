import React, { useEffect, useMemo, useState } from "react";
import {
  AtSign,
  ChevronDown,
  Code2,
  FolderGit2,
  FolderPlus,
  Search,
  SlidersHorizontal,
  Sparkles,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import type { Project, Task, TeamDetail } from "../../types";
import { api } from "../../lib/api";
import {
  appStoreActions,
  selectProjectActiveWorkMap,
} from "../../store/appStore";
import { filterProjects } from "../../utils/projectFilter";
import { useI18n } from "../../i18n";
import { ONBOARDING_TARGETS } from "../onboarding";
import { ConfirmPopover } from "../ConfirmPopover";
import { ProjectActiveBadge } from "../ProjectActiveBadge";
import { ProjectQuickDispatchMenu } from "../ProjectQuickDispatchMenu";
import type { ComposerPrefill } from "../composer/mentionHelpers";

interface TopBarProjectsPopoverProps {
  projects: Project[];
  tasks: Task[];
  teams?: TeamDetail[];
  isOpen: boolean;
  onToggle: () => void;
  onClose: () => void;
  onQuoteProjectToMaster: (project: Project) => void;
  onApplyComposerPrefill?: (prefill: ComposerPrefill) => void;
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
  onApplyComposerPrefill,
  onConfigureProject,
  onDeleteProject,
  onPromptMaster,
}) => {
  const { t, locale } = useI18n();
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
        className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11.5px] font-medium border transition-colors cursor-pointer ${
          isOpen
            ? "bg-indigo-500/20 text-indigo-100 border-indigo-400/40"
            : "bg-tint text-slate-300 border-line hover:bg-tint-strong"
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
                const hasCustomPolicy = Boolean(
                  p.verifyCommand?.trim() ||
                    p.autonomyOverride ||
                    (p.deliveryPolicy &&
                      p.deliveryPolicy !== "keep_worktree_for_review")
                );
                return (
                  <div
                    key={p.id}
                    onClick={() => {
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
                        {onApplyComposerPrefill && (
                          <ProjectQuickDispatchMenu
                            project={p}
                            compact
                            onDispatch={onApplyComposerPrefill}
                            onAfterSelect={onClose}
                          />
                        )}
                        <button
                          onClick={() => {
                            onClose();
                            onQuoteProjectToMaster(p);
                          }}
                          title={t("widgets.projects.dispatch")}
                          className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[11px] font-medium text-emerald-300 hover:text-emerald-100 hover:bg-emerald-500/20 cursor-pointer"
                        >
                          <AtSign className="w-3 h-3" />
                          <span>{t("widgets.projects.dispatch")}</span>
                        </button>
                        <button
                          onClick={() =>
                            void api.openInIde(p.path).catch((err) => {
                              appStoreActions.pushToast({
                                type: "error",
                                text: String(err),
                              });
                            })
                          }
                          title={t("topBar.projects.openIde")}
                          className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[11px] text-slate-300 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
                        >
                          <Code2 className="w-3.5 h-3.5" />
                          <span>{t("widgets.projects.openIde")}</span>
                        </button>
                        <button
                          type="button"
                          data-testid={`topbar-project-terminal-${p.id}`}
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
                          className="p-1 rounded text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
                        >
                          <Terminal className="w-3.5 h-3.5" />
                        </button>
                        {onConfigureProject && (
                          <button
                            type="button"
                            data-testid={`topbar-project-settings-${p.id}`}
                            onClick={() => {
                              onClose();
                              onConfigureProject(p.id);
                            }}
                            aria-label={t("topBar.projects.configureProject")}
                            title={t("topBar.projects.configureProject")}
                            className={`p-1 rounded transition-colors cursor-pointer ${
                              hasCustomPolicy
                                ? "text-indigo-300 hover:text-indigo-100 hover:bg-indigo-500/20"
                                : "text-slate-400 hover:text-indigo-200 hover:bg-tint-strong"
                            }`}
                          >
                            <SlidersHorizontal className="w-3.5 h-3.5" />
                          </button>
                        )}
                        <ConfirmPopover
                          title={t("common.confirm.removeProjectTitle", {
                            name: p.name,
                          })}
                          description={t("common.confirm.removeProjectDesc")}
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
