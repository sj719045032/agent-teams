import React, { useEffect, useState } from "react";
import { Loader2, Minimize2, X, Zap } from "lucide-react";
import { useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";
import {
  COMPACT_BUTTON_MIN_MESSAGES,
  canCompactSession,
  countActiveUncompactedMessages,
  reconcileLongSessionDismiss,
  shouldShowLongSessionHint,
} from "./longSessionHintHelpers";

export interface LongSessionHintProps {
  isWorking: boolean;
  compacting: boolean;
  onCompact: () => Promise<void>;
}

/**
 * Unobtrusive 1-line speedup hint shown right above the Master composer once
 * active (post-compaction) messages reach >= 60 (~30+ turns).
 *
 * Subscribes directly to `countActiveUncompactedMessages(s.masterMessages)`
 * from `appStore` (single source of truth) so `MasterComposer` never re-renders
 * on message churn, and renders nothing (< 60) for zero visual clutter.
 */
export const LongSessionHint: React.FC<LongSessionHintProps> = React.memo(
  ({ isWorking, compacting, onCompact }) => {
    const { t } = useI18n();
    const activeMessageCount = useAppStore((s) =>
      countActiveUncompactedMessages(s.masterMessages)
    );
    const [dismissedAtCount, setDismissedAtCount] = useState<number | null>(
      null
    );

    useEffect(() => {
      setDismissedAtCount((prev) =>
        reconcileLongSessionDismiss(prev, activeMessageCount)
      );
    }, [activeMessageCount]);

    if (!shouldShowLongSessionHint(activeMessageCount, dismissedAtCount)) {
      return null;
    }

    const hintText = t("composer.longSessionHint", {
      count: activeMessageCount,
    });

    return (
      <div
        role="status"
        aria-live="polite"
        data-testid="long-session-hint"
        className="flex items-center justify-between gap-2.5 px-3 py-1.5 rounded-xl bg-amber-500/[0.07] border border-amber-400/20 text-[11.5px] text-amber-100/90"
      >
        <div className="flex items-center gap-2 min-w-0">
          <Zap className="w-3.5 h-3.5 text-amber-400 shrink-0" />
          <span title={hintText} className="truncate">
            {hintText}
          </span>
        </div>
        <div className="flex items-center gap-1.5 shrink-0">
          <button
            type="button"
            disabled={isWorking || compacting}
            onClick={() => void onCompact()}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium bg-amber-500/20 hover:bg-amber-500/30 text-amber-100 border border-amber-400/30 transition-colors cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
          >
            {compacting ? (
              <Loader2 className="w-3 h-3 animate-spin" />
            ) : (
              <Minimize2 className="w-3 h-3" />
            )}
            <span>
              {compacting
                ? t("composer.compactingSession")
                : t("composer.compactSession")}
            </span>
          </button>
          <button
            type="button"
            onClick={() => setDismissedAtCount(activeMessageCount)}
            title={t("composer.longSessionDismissTitle")}
            aria-label={t("composer.longSessionDismissTitle")}
            className="p-0.5 rounded-md text-amber-200/65 hover:text-amber-100 hover:bg-white/[0.08] transition-colors cursor-pointer"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      </div>
    );
  }
);

export interface CompactSessionToolbarButtonProps {
  isWorking: boolean;
  compacting: boolean;
  onCompact: () => Promise<void>;
}

/**
 * Sleek secondary composer toolbar button placed next to "New Session".
 * Enabled once >= 8 uncompacted messages have accumulated and Master is idle.
 */
export const CompactSessionToolbarButton: React.FC<CompactSessionToolbarButtonProps> =
  React.memo(({ isWorking, compacting, onCompact }) => {
    const { t } = useI18n();
    const activeMessageCount = useAppStore((s) =>
      countActiveUncompactedMessages(s.masterMessages)
    );
    const eligible = canCompactSession(activeMessageCount);
    const disabled = !eligible || isWorking || compacting;

    return (
      <button
        type="button"
        disabled={disabled}
        onClick={() => void onCompact()}
        data-testid="compact-session-btn"
        title={
          eligible
            ? t("composer.compactSessionTitle")
            : t("composer.compactSessionMinHint", {
                min: COMPACT_BUTTON_MIN_MESSAGES,
              })
        }
        className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11.5px] text-slate-500 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35 disabled:cursor-not-allowed"
      >
        {compacting ? (
          <Loader2 className="w-3 h-3 animate-spin" />
        ) : (
          <Minimize2 className="w-3 h-3" />
        )}
        <span className="hidden sm:inline">
          {compacting
            ? t("composer.compactingSession")
            : t("composer.compactSession")}
        </span>
      </button>
    );
  });
