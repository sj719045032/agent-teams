import React, { useEffect, useMemo, useState } from "react";
import {
  AtSign,
  Code2,
  FolderGit2,
  FolderPlus,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { api } from "../../lib/api";
import { useI18n } from "../../i18n";
import { useAppStore } from "../../store/appStore";
import { filterProjects } from "../../utils/projectFilter";
import { ConfirmPopover } from "../ConfirmPopover";
import type { WidgetRenderer } from "./widgetTypes";

export const ProjectsWidget: WidgetRenderer = ({ ctx }) => {
  const { t } = useI18n();
  const tasks = useAppStore((s) => s.tasks);
  const projects = useAppStore((s) => s.projects);
  const [projectSearch, setProjectSearch] = useState("");

  useEffect(() => {
    if (projects.length <= 4 && projectSearch) {
      setProjectSearch("");
    }
  }, [projects.length, projectSearch]);

  const visibleProjects = useMemo(
    () => filterProjects(projects, projectSearch),
    [projects, projectSearch]
  );
  const activeCountMap = useMemo(() => {
    const m = new Map<string, number>();
    for (const t of tasks) {
      if (t.status === "running" || t.status === "waiting_input") {
        m.set(t.projectId, (m.get(t.projectId) ?? 0) + 1);
      }
    }
    return m;
  }, [tasks]);

  return (
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <FolderGit2 className="w-3.5 h-3.5 text-indigo-400" />
          <span className="text-[12px] font-medium text-slate-200">
            {t("widgets.projects.title")}
          </span>
          <span className="text-[10.5px] font-mono px-1.5 py-0.2 rounded bg-white/[0.06] text-slate-400">
            {projects.length}
          </span>
        </div>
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
      </div>

      {projects.length > 4 && (
        <div className="px-3 py-2 border-b border-white/[0.05] bg-[#0c101a]">
          <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-white/[0.04] border border-white/[0.07] focus-within:border-indigo-400/40 transition-colors">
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
                className="p-0.5 rounded text-slate-500 hover:text-slate-200 hover:bg-white/[0.08] cursor-pointer shrink-0"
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
            const active = activeCountMap.get(p.id) ?? 0;
            return (
              <div
                key={p.id}
                className="rounded-lg px-3 py-2 bg-white/[0.025] hover:bg-white/[0.045] border border-white/[0.06] transition-colors flex items-center justify-between gap-2.5 flex-wrap"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <span className="text-[12.5px] font-medium text-slate-100 truncate">
                      {p.name}
                    </span>
                    {active > 0 && (
                      <span className="text-[10px] px-1.5 py-0.2 rounded bg-sky-500/18 text-sky-300 shrink-0">
                        {t("topBar.projects.activeCount", { count: active })}
                      </span>
                    )}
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
                    onClick={() => ctx.onPromptMaster(`@${p.name} `, false)}
                    title={t("widgets.projects.dispatch")}
                    className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11px] font-medium text-emerald-300 hover:text-emerald-100 bg-emerald-500/10 hover:bg-emerald-500/20 border border-emerald-400/20 cursor-pointer"
                  >
                    <AtSign className="w-3 h-3" />
                    {t("widgets.projects.dispatch")}
                  </button>
                  <button
                    type="button"
                    onClick={() => void api.openInIde(p.path)}
                    title={t("topBar.projects.openIde")}
                    className="inline-flex items-center gap-1 px-1.5 py-1 rounded-md text-[11px] text-slate-300 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                  >
                    <Code2 className="w-3 h-3" />
                    <span className="hidden sm:inline">
                      {t("widgets.projects.openIde")}
                    </span>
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
            );
          })
        )}
      </div>
    </div>
  );
};

