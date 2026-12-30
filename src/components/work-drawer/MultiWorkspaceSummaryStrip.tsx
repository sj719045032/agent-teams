import React from "react";
import { CheckCircle2, FolderGit2, GitBranch } from "lucide-react";
import type { WorkspaceDeliverable } from "../../types";
import { useI18n } from "../../i18n";

interface MultiWorkspaceSummaryStripProps {
  deliverables: WorkspaceDeliverable[];
  isDiffTab: boolean;
  focusedWorkspaceKey: string | null;
  onFocusWorkspace: (workspaceKey: string) => void;
}

export const MultiWorkspaceSummaryStrip: React.FC<
  MultiWorkspaceSummaryStripProps
> = ({ deliverables, isDiffTab, focusedWorkspaceKey, onFocusWorkspace }) => {
  const { t } = useI18n();

  return (
    <div
      data-testid="multi-workspace-summary-strip"
      className="px-4 py-2 border-b border-line-subtle bg-panel flex items-center gap-2 overflow-x-auto shrink-0"
    >
      <span className="text-[11px] font-medium text-slate-400 shrink-0">
        {t("team.workspace.multiBarLabel")} ({deliverables.length})
      </span>
      {deliverables.map((d) => {
        const isVerified = Boolean(d.latestVerification?.passed);
        const isPrMerged = d.gitContext?.prState === "merged";
        const isMerged = Boolean(d.gitContext?.branchMerged);
        return (
          <button
            key={d.workspaceKey}
            type="button"
            data-testid={`multi-ws-pill-${d.ownerTaskId}`}
            onClick={() => onFocusWorkspace(d.workspaceKey)}
            className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11px] border transition-colors cursor-pointer shrink-0 ${
              isDiffTab && focusedWorkspaceKey === d.workspaceKey
                ? "bg-indigo-500/22 border-indigo-400/45 text-indigo-100"
                : "bg-card hover:bg-tint border-line-subtle text-slate-200"
            }`}
          >
            <FolderGit2 className="w-3 h-3 text-indigo-300 shrink-0" />
            <span className="font-medium">{d.projectName}</span>
            {d.branchName && (
              <span className="inline-flex items-center gap-0.5 font-mono text-[10px] text-violet-300 max-w-[110px] truncate">
                <GitBranch className="w-2.5 h-2.5 shrink-0" />
                <span className="truncate">{d.branchName}</span>
              </span>
            )}
            <span className="font-mono text-[10px] tabular-nums">
              <span className="text-emerald-400">+{d.diffAdditions}</span>{" "}
              <span className="text-rose-400">-{d.diffDeletions}</span>
            </span>
            {isPrMerged ? (
              <span className="text-[10px] text-emerald-300">
                {t("team.workspace.prMergedShort")}
              </span>
            ) : d.prUrl ? (
              <span className="text-[10px] text-indigo-300">
                {t("team.workspace.prOpenShort")}
              </span>
            ) : isMerged ? (
              <span className="text-[10px] text-emerald-300">
                {t("team.workspace.mergedShort")}
              </span>
            ) : isVerified ? (
              <span className="inline-flex items-center gap-0.5 text-[10px] text-emerald-300">
                <CheckCircle2 className="w-2.5 h-2.5" />
                {t("team.workspace.verifiedShort")}
              </span>
            ) : null}
          </button>
        );
      })}
    </div>
  );
};
