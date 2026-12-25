import React, { useCallback, useEffect, useState } from "react";
import { RotateCcw, X, Zap } from "lucide-react";
import { useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";
import {
  reconcileLongSessionDismiss,
  shouldShowLongSessionHint,
} from "./longSessionHintHelpers";

export interface LongSessionHintProps {
  isWorking: boolean;
  onReset: () => Promise<void>;
}

/**
 * Unobtrusive 1-line speedup hint shown right above the Master composer once
 * the conversation accumulates >= 60 messages (~30+ turns).
 *
 * Reads `masterMessages.length` directly from `appStore` so `MasterComposer`
 * never re-renders on unrelated message updates, and renders nothing (< 60)
 * for zero visual clutter.
 */
export const LongSessionHint: React.FC<LongSessionHintProps> = React.memo(
  ({ isWorking, onReset }) => {
    const { t } = useI18n();
    const messageCount = useAppStore((s) => s.masterMessages.length);
    const [dismissedAtCount, setDismissedAtCount] = useState<number | null>(
      null
    );
    const [resetting, setResetting] = useState(false);

    useEffect(() => {
      setDismissedAtCount((prev) =>
        reconcileLongSessionDismiss(prev, messageCount)
      );
    }, [messageCount]);

    const handleNewSession = useCallback(async () => {
      if (isWorking || resetting) return;
      setResetting(true);
      try {
        await onReset();
      } finally {
        setResetting(false);
      }
    }, [isWorking, resetting, onReset]);

    if (!shouldShowLongSessionHint(messageCount, dismissedAtCount)) {
      return null;
    }

    const hintText = t("composer.longSessionHint", { count: messageCount });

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
            disabled={isWorking || resetting}
            onClick={() => void handleNewSession()}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium bg-amber-500/20 hover:bg-amber-500/30 text-amber-100 border border-amber-400/30 transition-colors cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <RotateCcw className="w-3 h-3" />
            <span>{t("composer.longSessionNewBtn")}</span>
          </button>
          <button
            type="button"
            onClick={() => setDismissedAtCount(messageCount)}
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
