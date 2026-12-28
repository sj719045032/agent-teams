import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Loader2, Minimize2, Zap } from "lucide-react";
import { useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";
import {
  buildCompactionTooltipContent,
  evaluateCompactionAdvisability,
} from "./compactSessionHelpers";

export interface CompactSessionToolbarButtonProps {
  isWorking: boolean;
  compacting: boolean;
  onCompact: () => Promise<void>;
}

const TOOLTIP_MAX_WIDTH = 280;
const VIEWPORT_MARGIN = 12;

/**
 * Secondary composer toolbar button placed next to "New Session".
 *
 * - Enabled once >= 8 uncompacted messages have accumulated and Master is idle.
 * - Subscribes directly to `s.masterMessages` from `appStore` so `MasterComposer`
 *   never re-renders on message churn, and recomputes multi-signal advisability
 *   (message count, estimated context size, recent response latency) only when
 *   `masterMessages` changes.
 * - When compaction is recommended, displays a subtle amber highlight + indicator
 *   dot right on the button and surfaces the exact trigger reasons in a dark
 *   portal hover tooltip (never clipped by the composer's `overflow-hidden`).
 */
export const CompactSessionToolbarButton: React.FC<CompactSessionToolbarButtonProps> =
  React.memo(({ isWorking, compacting, onCompact }) => {
    const { t } = useI18n();
    const masterMessages = useAppStore((s) => s.masterMessages);
    const evaluation = useMemo(
      () => evaluateCompactionAdvisability(masterMessages),
      [masterMessages]
    );
    const tooltip = useMemo(
      () => buildCompactionTooltipContent(evaluation, t),
      [evaluation, t]
    );

    const wrapperRef = useRef<HTMLSpanElement>(null);
    const [tooltipPos, setTooltipPos] = useState<{
      bottom: number;
      left: number;
    } | null>(null);

    const disabled = !evaluation.canCompact || isWorking || compacting;
    const showRecommended = evaluation.recommended && !compacting;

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
          data-recommended={showRecommended ? "true" : "false"}
          aria-label={tooltip.plainText}
          title={tooltipPos ? undefined : tooltip.plainText}
          className={`relative inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11.5px] border transition-colors cursor-pointer disabled:opacity-35 disabled:cursor-not-allowed ${
            showRecommended
              ? "text-amber-200 bg-amber-500/[0.12] border-amber-400/35 hover:bg-amber-500/[0.2] hover:text-amber-100"
              : "text-slate-500 border-transparent hover:text-indigo-200 hover:bg-white/[0.07]"
          }`}
        >
          {compacting ? (
            <Loader2 className="w-3 h-3 animate-spin" />
          ) : (
            <Minimize2
              className={`w-3 h-3 ${showRecommended ? "text-amber-300" : ""}`}
            />
          )}
          <span className="hidden sm:inline">
            {compacting
              ? t("composer.compactingSession")
              : t("composer.compactSession")}
          </span>
          {showRecommended && (
            <span
              data-testid="compact-session-badge"
              aria-hidden="true"
              className="absolute -top-0.5 -right-0.5 flex h-2 w-2"
            >
              <span className="animate-ping absolute inline-flex h-full w-full rounded-full bg-amber-400 opacity-65" />
              <span className="relative inline-flex rounded-full h-2 w-2 bg-amber-400 shadow-[0_0_6px_rgba(251,191,36,0.85)]" />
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
              className={`pointer-events-none z-[9999] rounded-xl px-3 py-2 shadow-[0_12px_32px_rgba(0,0,0,0.72)] border backdrop-blur-sm ${
                showRecommended
                  ? "bg-[#191722] border-amber-400/30 text-amber-50"
                  : "bg-[#161b2a] border-white/[0.12] text-slate-200"
              }`}
            >
              <div className="flex items-start gap-1.5 text-[11.5px] font-medium leading-snug">
                {showRecommended && (
                  <Zap className="w-3.5 h-3.5 text-amber-400 shrink-0 mt-0.5" />
                )}
                <span>{tooltip.headline}</span>
              </div>
              {tooltip.reasonLines.length > 0 && (
                <ul className="mt-1.5 space-y-0.5 text-[11px] text-amber-100/85 leading-relaxed">
                  {tooltip.reasonLines.map((line, idx) => (
                    <li key={idx} className="flex items-start gap-1.5">
                      <span className="text-amber-400/90 select-none">•</span>
                      <span>{line}</span>
                    </li>
                  ))}
                </ul>
              )}
              {tooltip.actionHint && (
                <p className="mt-1.5 pt-1.5 border-t border-white/[0.08] text-[10.5px] text-slate-400 leading-snug">
                  {tooltip.actionHint}
                </p>
              )}
            </div>,
            document.body
          )}
      </span>
    );
  });
