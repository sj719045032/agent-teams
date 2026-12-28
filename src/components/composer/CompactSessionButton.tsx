import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Loader2, Minimize2 } from "lucide-react";
import { useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { buildContextIndicatorView } from "./compactSessionHelpers";

export interface CompactSessionToolbarButtonProps {
  isWorking: boolean;
  compacting: boolean;
  onCompact: () => Promise<void>;
}

const TOOLTIP_MAX_WIDTH = 290;
const VIEWPORT_MARGIN = 12;

/**
 * Minimalist real-context indicator & optional manual compaction trigger placed
 * next to "New Chat".
 *
 * - Compaction runs automatically in the backend when real CLI context occupancy
 *   reaches the ratio or absolute token cap (zero latency heuristics, zero nagging badges).
 * - Displays the live CLI context occupancy (`18%` / `36K`) once reported, and lets
 *   the user trigger compaction early on demand whenever >= 4 uncompacted messages exist.
 */
export const CompactSessionToolbarButton: React.FC<CompactSessionToolbarButtonProps> =
  React.memo(({ isWorking, compacting, onCompact }) => {
    const { t } = useI18n();
    const masterMessages = useAppStore((s) => s.masterMessages);
    const contextUsage = useAppStore((s) => s.masterContextUsage);

    const view = useMemo(
      () => buildContextIndicatorView(contextUsage, masterMessages, t),
      [contextUsage, masterMessages, t]
    );

    const wrapperRef = useRef<HTMLSpanElement>(null);
    const [tooltipPos, setTooltipPos] = useState<{
      bottom: number;
      left: number;
    } | null>(null);

    const disabled = !view.canCompact || isWorking || compacting;
    const isWarm = view.isWarm && !compacting;

    const showTooltip = useCallback(() => {
      const el = wrapperRef.current;
      if (!el || typeof window === "undefined") return;
      const rect = el.getBoundingClientRect();
      const centerX = rect.left + rect.width / 2;
      const clampedLeft = Math.max(
        VIEWPORT_MARGIN,
        Math.min(
          centerX - TOOLTIP_MAX_WIDTH / 2,
          window.innerWidth - TOOLTIP_MAX_WIDTH - VIEWPORT_MARGIN
        )
      );
      setTooltipPos({
        bottom: Math.max(VIEWPORT_MARGIN, window.innerHeight - rect.top + 8),
        left: clampedLeft,
      });
    }, []);

    const hideTooltip = useCallback(() => {
      setTooltipPos(null);
    }, []);

    useEffect(() => {
      if (!tooltipPos) return;
      const onKeyDown = (e: KeyboardEvent) => {
        if (e.key === "Escape") setTooltipPos(null);
      };
      window.addEventListener("keydown", onKeyDown);
      return () => window.removeEventListener("keydown", onKeyDown);
    }, [tooltipPos]);

    const handleClick = useCallback(() => {
      setTooltipPos(null);
      void onCompact();
    }, [onCompact]);

    return (
      <span
        ref={wrapperRef}
        onMouseEnter={showTooltip}
        onMouseLeave={hideTooltip}
        onFocus={showTooltip}
        onBlur={hideTooltip}
        className="inline-flex"
      >
        <button
          type="button"
          disabled={disabled}
          onClick={handleClick}
          data-testid="compact-session-btn"
          data-usage-exact={contextUsage.isExact ? "true" : "false"}
          data-warm={isWarm ? "true" : "false"}
          aria-label={view.tooltip.plainText}
          title={tooltipPos ? undefined : view.tooltip.plainText}
          className={`inline-flex items-center gap-1.5 px-2 py-1 rounded-md text-[11.5px] border transition-colors cursor-pointer disabled:opacity-35 disabled:cursor-not-allowed ${
            isWarm
              ? "text-amber-200/90 bg-amber-500/[0.08] border-amber-400/25 hover:bg-amber-500/[0.15] hover:text-amber-100"
              : "text-slate-500 border-transparent hover:text-indigo-200 hover:bg-white/[0.07]"
          }`}
        >
          {compacting ? (
            <Loader2 className="w-3 h-3 animate-spin" />
          ) : (
            <Minimize2
              className={`w-3 h-3 ${isWarm ? "text-amber-300/90" : ""}`}
            />
          )}
          {compacting ? (
            <span className="hidden sm:inline">
              {t("composer.compactingSession")}
            </span>
          ) : view.usageBadge ? (
            <span
              data-testid="context-usage-badge"
              className="font-mono text-[11px] tabular-nums"
            >
              {view.usageBadge}
            </span>
          ) : (
            <span className="hidden sm:inline">
              {t("composer.compactSession")}
            </span>
          )}
        </button>

        {tooltipPos &&
          typeof document !== "undefined" &&
          createPortal(
            <div
              role="tooltip"
              data-testid="compact-session-tooltip"
              style={{
                position: "fixed",
                bottom: tooltipPos.bottom,
                left: tooltipPos.left,
                maxWidth: TOOLTIP_MAX_WIDTH,
              }}
              className="pointer-events-none z-[9999] rounded-xl px-3 py-2 shadow-[0_12px_32px_rgba(0,0,0,0.72)] border backdrop-blur-sm bg-[#161b2a] border-white/[0.12] text-slate-200"
            >
              <div className="text-[11.5px] font-medium leading-snug text-slate-100">
                {view.tooltip.headline}
              </div>
              <p className="mt-1 text-[10.5px] text-slate-400 leading-relaxed">
                {view.tooltip.policyLine}
              </p>
              {view.tooltip.actionHint && (
                <p className="mt-1.5 pt-1.5 border-t border-white/[0.08] text-[10.5px] text-indigo-300/85 leading-snug">
                  {view.tooltip.actionHint}
                </p>
              )}
            </div>,
            document.body
          )}
      </span>
    );
  });
