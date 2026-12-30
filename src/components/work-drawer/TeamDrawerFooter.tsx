import React from "react";
import { CornerDownLeft, GitMerge, Loader2, RotateCcw } from "lucide-react";
import type { TeamDetail, WorkspaceDeliverable } from "../../types";
import { trackUiAction } from "../../lib/uiActionTracker";
import { isTeamDisbanded } from "../../utils/status";
import { useI18n } from "../../i18n";
import { ConfirmPopover } from "../ConfirmPopover";
import { CopyButton } from "../CopyButton";

interface TeamDrawerFooterProps {
  current: TeamDetail;
  deliverablesCount: number;
  singleDeliverable: WorkspaceDeliverable | null;
  canMergeSingle: boolean;
  deliveringSingle: boolean;
  onAtomicMergeAndCleanupSingle: () => Promise<void>;
  onRestoreTeam?: (teamId: string) => Promise<void> | void;
  onQuoteTeamToMaster?: (detail: TeamDetail) => void;
  onClose: () => void;
}

export const TeamDrawerFooter: React.FC<TeamDrawerFooterProps> = ({
  current,
  deliverablesCount,
  singleDeliverable,
  canMergeSingle,
  deliveringSingle,
  onAtomicMergeAndCleanupSingle,
  onRestoreTeam,
  onQuoteTeamToMaster,
  onClose,
}) => {
  const { t } = useI18n();
  const disbanded = isTeamDisbanded(current);

  return (
    <>
      {disbanded && onRestoreTeam && (
        <div className="px-4 py-2.5 border-t border-line-subtle bg-card shrink-0 flex items-center justify-between gap-3">
          <p className="text-[12px] text-slate-400 leading-snug">
            {t("team.disbandedFooterHint")}
          </p>
          <button
            type="button"
            data-testid="team-drawer-footer-restore-btn"
            onClick={() => {
              trackUiAction("team_drawer.restore", "team_drawer");
              void onRestoreTeam(current.team.id);
            }}
            title={t("team.restoreTitle")}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-sky-100 bg-sky-500/22 hover:bg-sky-500/35 border border-sky-400/35 transition-colors cursor-pointer shrink-0"
          >
            <RotateCcw className="w-3.5 h-3.5" />
            <span>{t("team.restore")}</span>
          </button>
        </div>
      )}

      <div className="px-4 h-11 border-t border-line-subtle bg-field flex items-center justify-between gap-3 shrink-0">
        <div className="flex items-center gap-2 min-w-0">
          {singleDeliverable ? (
            <>
              <span
                className="text-[11px] font-mono text-slate-500 truncate max-w-[260px]"
                title={singleDeliverable.workdir}
              >
                {singleDeliverable.workdir}
              </span>
              <CopyButton
                text={singleDeliverable.workdir}
                title={t("artifactDrawer.copyWorkdir")}
              />
            </>
          ) : (
            <span className="text-[11px] text-slate-400">
              {t("team.workspaceCountSummary", { count: deliverablesCount })}
            </span>
          )}
        </div>

        <div className="flex items-center gap-1.5 shrink-0">
          {singleDeliverable && canMergeSingle && !disbanded && (
            <ConfirmPopover
              title={t("delivery.mergeAndCleanupTitle")}
              description={t("delivery.mergeAndCleanupDesc")}
              okText={t("delivery.mergeAndCleanupBtn")}
              cancelText={t("common.actions.cancel")}
              disabled={deliveringSingle}
              onConfirm={() => {
                trackUiAction("team_drawer.merge_and_cleanup", "team_drawer");
                return onAtomicMergeAndCleanupSingle();
              }}
            >
              <button
                type="button"
                data-testid="team-atomic-merge-cleanup-btn"
                disabled={deliveringSingle}
                className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-white bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 shadow-[0_2px_10px_rgba(16,185,129,0.25)] transition-colors cursor-pointer"
              >
                {deliveringSingle ? (
                  <Loader2 className="w-3.5 h-3.5 animate-spin" />
                ) : (
                  <GitMerge className="w-3.5 h-3.5" />
                )}
                <span>
                  {deliveringSingle
                    ? t("delivery.deliveringBtn")
                    : t("delivery.mergeAndCleanupBtn")}
                </span>
              </button>
            </ConfirmPopover>
          )}

          {onQuoteTeamToMaster && (
            <button
              type="button"
              onClick={() => {
                trackUiAction("team_drawer.quote_to_master", "team_drawer");
                onQuoteTeamToMaster(current);
                onClose();
              }}
              className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/14 hover:bg-indigo-500/24 border border-indigo-400/25 transition-colors cursor-pointer"
            >
              <CornerDownLeft className="w-3.5 h-3.5" />
              {t("team.quoteTeamToMaster")}
            </button>
          )}
        </div>
      </div>
    </>
  );
};
