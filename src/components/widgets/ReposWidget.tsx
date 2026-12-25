import React, { useMemo, useState } from "react";
import {
  Check,
  FileDiff,
  FolderGit2,
  FolderPlus,
  GitBranch,
  Loader2,
  Search,
  X,
} from "lucide-react";
import type { Project } from "../../types";
import { useI18n } from "../../i18n";
import { useAppStore } from "../../store/appStore";
import type { WidgetRenderer } from "./widgetTypes";

interface ScannedRepoItem {
  name: string;
  path: string;
  branch?: string;
  already_registered?: boolean;
  alreadyRegistered?: boolean;
}

export const ReposWidget: WidgetRenderer = ({ card, ctx }) => {
  const { t } = useI18n();
  const projects = useAppStore((s) => s.projects);
  const [addingPath, setAddingPath] = useState<string | null>(null);
  const [filterQuery, setFilterQuery] = useState("");
  const root = typeof card.root === "string" ? card.root : "~";
  const repos = useMemo(
    () =>
      Array.isArray(card.repos)
        ? (card.repos as ScannedRepoItem[]).filter(
            (r) => r && typeof r.path === "string"
          )
        : [],
    [card.repos]
  );

  const trimmedQuery = filterQuery.trim().toLowerCase();
  const filteredRepos = useMemo(() => {
    if (!trimmedQuery) return repos;
    return repos.filter(
      (r) =>
        (r.name || "").toLowerCase().includes(trimmedQuery) ||
        r.path.toLowerCase().includes(trimmedQuery) ||
        (r.branch || "").toLowerCase().includes(trimmedQuery)
    );
  }, [repos, trimmedQuery]);

  const registeredByPath = useMemo(() => {
    const map = new Map<string, Project>();
    for (const p of projects) {
      map.set(p.path.replace(/\/+$/, ""), p);
    }
    return map;
  }, [projects]);

  const handleRegister = async (repo: ScannedRepoItem) => {
    setAddingPath(repo.path);
    try {
      await ctx.onRegisterRepo({
        name: repo.name || repo.path.split("/").pop() || "project",
        path: repo.path,
      });
    } finally {
      setAddingPath(null);
    }
  };

  return (
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0">
          <FolderPlus className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
          <span className="text-[12px] font-medium text-slate-200 shrink-0">
            {t("widgets.repos.title")}
          </span>
          <span
            className="text-[10.5px] font-mono text-slate-500 truncate"
            title={root}
          >
            {root}
          </span>
        </div>
        <span className="text-[10.5px] font-mono px-1.5 py-0.2 rounded bg-white/[0.06] text-slate-400 shrink-0">
          {trimmedQuery
            ? `${filteredRepos.length} / ${repos.length}`
            : t("widgets.common.itemsCount", { count: repos.length })}
        </span>
      </div>

      {repos.length > 6 && (
        <div className="px-2.5 py-1.5 border-b border-white/[0.05] bg-[#0c101b]">
          <div className="relative flex items-center">
            <Search className="w-3.5 h-3.5 text-slate-500 absolute left-2.5 pointer-events-none" />
            <input
              type="text"
              value={filterQuery}
              onChange={(e) => setFilterQuery(e.target.value)}
              placeholder={t("widgets.repos.filterPlaceholder")}
              className="w-full pl-7 pr-7 py-1 text-[11.5px] rounded-md bg-white/[0.04] border border-white/[0.07] text-slate-200 placeholder:text-slate-500 focus:outline-none focus:border-indigo-400/50 transition-colors"
            />
            {filterQuery && (
              <button
                type="button"
                onClick={() => setFilterQuery("")}
                className="absolute right-2 p-0.5 rounded text-slate-500 hover:text-slate-300 cursor-pointer"
                aria-label="Clear filter"
              >
                <X className="w-3 h-3" />
              </button>
            )}
          </div>
        </div>
      )}

      <div className="p-2 space-y-1 max-h-[300px] overflow-y-auto">
        {repos.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("widgets.repos.empty")}
          </div>
        ) : filteredRepos.length === 0 ? (
          <div className="py-5 text-center text-[12px] text-slate-500">
            {t("widgets.repos.filterEmpty")}
          </div>
        ) : (
          filteredRepos.map((r) => {
            const normPath = r.path.replace(/\/+$/, "");
            const existingProj = registeredByPath.get(normPath);
            const isRegistered = Boolean(existingProj);
            const isAdding = addingPath === r.path;
            return (
              <div
                key={r.path}
                className="flex items-center justify-between gap-2.5 px-2.5 py-1.5 rounded-lg bg-white/[0.02] hover:bg-white/[0.045] border border-white/[0.05] transition-colors"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <span className="text-[12.5px] font-medium text-slate-100 truncate">
                      {r.name}
                    </span>
                    {r.branch && (
                      <span className="inline-flex items-center gap-0.5 text-[10px] font-mono text-violet-300/90 px-1.5 py-0.2 rounded bg-violet-500/12 shrink-0">
                        <GitBranch className="w-2.5 h-2.5" />
                        {r.branch}
                      </span>
                    )}
                  </div>
                  <p
                    className="text-[10.5px] font-mono text-slate-500 truncate mt-0.5"
                    title={r.path}
                  >
                    {r.path}
                  </p>
                </div>

                <div className="flex items-center gap-1.5 shrink-0">
                  {isRegistered ? (
                    <>
                      <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-emerald-300 bg-emerald-500/12 border border-emerald-400/25">
                        <Check className="w-3 h-3" />
                        {t("widgets.repos.connected")}
                      </span>
                      {existingProj && (
                        <button
                          type="button"
                          onClick={() =>
                            ctx.onOpenProjectDiff(existingProj.id, "auto")
                          }
                          className="p-1 rounded-md text-slate-400 hover:text-indigo-200 hover:bg-white/[0.08] cursor-pointer"
                          title={t("topBar.projects.viewDiff")}
                        >
                          <FileDiff className="w-3.5 h-3.5" />
                        </button>
                      )}
                    </>
                  ) : (
                    <button
                      type="button"
                      disabled={isAdding}
                      onClick={() => void handleRegister(r)}
                      className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-[11px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-50 cursor-pointer transition-colors"
                    >
                      {isAdding ? (
                        <Loader2 className="w-3 h-3 animate-spin" />
                      ) : (
                        <FolderPlus className="w-3 h-3" />
                      )}
                      {t("widgets.repos.connectBtn")}
                    </button>
                  )}
                </div>
              </div>
            );
          })
        )}
      </div>
    </div>
  );
};

