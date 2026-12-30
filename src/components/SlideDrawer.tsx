import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  DEFAULT_SPLIT_WIDTH_VW,
  MAX_SPLIT_WIDTH_VW,
  MIN_SPLIT_WIDTH_VW,
  SPLIT_WIDTH_CSS_VAR,
  applySplitWidthCssVar,
  clampSplitWidthVw,
  initSplitWidthCssVar,
  loadSplitWidthVw,
  readSplitWidthCssVar,
  resetSplitWidthVw,
  saveSplitWidthVw,
} from "../utils/splitPaneWidth";

initSplitWidthCssVar();

const KEYBOARD_RESIZE_STEP_VW = 2;
const STACKED_PINNED_OFFSET_VW = 2;

interface SlideDrawerProps {
  /** CSS width expression, e.g. `min(760px, 60vw)` */
  width: string;
  /** True when docked side-by-side with MasterChat on wide viewports (no backdrop, interactive left pane). */
  pinned?: boolean;
  /** True when this drawer is stacked on top of another drawer (`z-50` modal / `z-[25]` pinned). */
  stacked?: boolean;
  /** Optional explicit Tailwind z-index utility (e.g. `z-[60]` for top-level overlays). */
  zIndexClass?: string;
  /** True when another drawer is currently stacked on top of this one (triggers depth shift). */
  covered?: boolean;
  /** Only the topmost drawer responds to `Escape`. Defaults to `!covered`. */
  isTopLayer?: boolean;
  /** Called after the slide-out exit animation finishes. */
  onClose: () => void;
  /** Optional custom handler invoked when pressing `Escape` (receives animated `requestClose`). */
  onEscape?: (requestClose: () => void) => void;
  children:
    | React.ReactNode
    | ((controls: { requestClose: () => void }) => React.ReactNode);
}

const EXIT_DURATION_MS = 190;

/**
 * Resolves the root z-index class for SlideDrawer:
 * - Explicit `zIndexClass` always wins (e.g. `FilePreviewDrawer` at `z-[60]`).
 * - Pinned split-pane drawers dock below TopBar (`top-11`) and stay below TopBar (`z-30`)
 *   at `z-20` / `z-[25]` so TopBar dropdown popovers are never occluded.
 * - Unpinned modal drawers cover the full viewport (`inset-0`) above TopBar at `z-40` / `z-50`.
 */
export function resolveSlideDrawerZIndexClass({
  pinned = false,
  stacked = false,
  zIndexClass,
}: {
  pinned?: boolean;
  stacked?: boolean;
  zIndexClass?: string;
}): string {
  if (zIndexClass) return zIndexClass;
  if (pinned) return stacked ? "z-[25]" : "z-20";
  return stacked ? "z-50" : "z-40";
}

/**
 * Tracks mounted SlideDrawers in mount order so Escape always closes only the
 * topmost active drawer even when stacked drawers (e.g. FilePreviewDrawer) open
 * over existing drawers without mutating sibling drawer props.
 */
const mountedDrawerStack: symbol[] = [];

/**
 * Shared macOS-style spring slide-over drawer primitive with enter/exit transitions
 * and stacked depth choreography. Used uniformly by TeamBoardDrawer, TaskArtifactDrawer,
 * and DirectDiffDrawer so every drawer shares identical feel and Esc/backdrop behavior.
 */
export const SlideDrawer: React.FC<SlideDrawerProps> = ({
  width,
  pinned = false,
  stacked = false,
  zIndexClass,
  covered = false,
  isTopLayer,
  onClose,
  onEscape,
  children,
}) => {
  const effectiveTopLayer = isTopLayer ?? !covered;
  const drawerIdRef = useRef<symbol | null>(null);
  if (drawerIdRef.current === null) {
    drawerIdRef.current = Symbol("slide-drawer");
  }
  const [entered, setEntered] = useState(false);
  const [closing, setClosing] = useState(false);
  const [resizing, setResizing] = useState(false);
  const closingRef = useRef(false);
  const timerRef = useRef<number | null>(null);
  const draggingRef = useRef(false);
  const activePointerIdRef = useRef<number | null>(null);
  const latestVwRef = useRef<number | null>(null);
  const handleRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const id = drawerIdRef.current!;
    mountedDrawerStack.push(id);
    return () => {
      const idx = mountedDrawerStack.lastIndexOf(id);
      if (idx !== -1) mountedDrawerStack.splice(idx, 1);
    };
  }, []);

  useEffect(() => {
    let raf2 = 0;
    const raf1 = requestAnimationFrame(() => {
      raf2 = requestAnimationFrame(() => {
        setEntered(true);
      });
    });
    return () => {
      cancelAnimationFrame(raf1);
      if (raf2) cancelAnimationFrame(raf2);
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    };
  }, []);

  const requestClose = useCallback(() => {
    if (closingRef.current) return;
    closingRef.current = true;
    setClosing(true);

    const prefersReduced =
      typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

    if (prefersReduced) {
      onClose();
      return;
    }

    timerRef.current = window.setTimeout(() => {
      onClose();
    }, EXIT_DURATION_MS);
  }, [onClose]);

  useEffect(() => {
    if (!effectiveTopLayer) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (
        mountedDrawerStack.length > 0 &&
        mountedDrawerStack[mountedDrawerStack.length - 1] !== drawerIdRef.current
      ) {
        return;
      }
      // When docked side-by-side, don't hijack Escape while the user is typing in MasterChat
      if (pinned) {
        const tag = document.activeElement?.tagName;
        if (tag === "TEXTAREA" || tag === "INPUT") return;
      }
      e.preventDefault();
      if (onEscape) {
        onEscape(requestClose);
      } else {
        requestClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [effectiveTopLayer, onEscape, requestClose, pinned]);

  const finishResize = useCallback((persist: boolean) => {
    if (!draggingRef.current) return;
    draggingRef.current = false;
    const pid = activePointerIdRef.current;
    activePointerIdRef.current = null;
    if (pid !== null && handleRef.current?.hasPointerCapture?.(pid)) {
      try {
        handleRef.current.releasePointerCapture(pid);
      } catch {
        // Ignore if element is already detached
      }
    }
    if (typeof document !== "undefined" && document.documentElement) {
      delete document.documentElement.dataset.splitResizing;
    }
    setResizing(false);
    if (persist && latestVwRef.current !== null) {
      const finalVw = latestVwRef.current;
      saveSplitWidthVw(finalVw);
      handleRef.current?.setAttribute(
        "aria-valuenow",
        String(Math.round(finalVw))
      );
    }
    latestVwRef.current = null;
  }, []);

  // Ensure resize state and root data attribute are always cleaned up on unmount
  useEffect(() => {
    return () => {
      if (draggingRef.current) {
        draggingRef.current = false;
        if (typeof document !== "undefined" && document.documentElement) {
          delete document.documentElement.dataset.splitResizing;
        }
        if (latestVwRef.current !== null) {
          saveSplitWidthVw(latestVwRef.current);
          latestVwRef.current = null;
        }
      }
    };
  }, []);

  // Cancel active drag if the drawer unpins or becomes covered mid-drag
  useEffect(() => {
    if ((!pinned || covered) && draggingRef.current) {
      finishResize(true);
    }
  }, [pinned, covered, finishResize]);

  // Keep CSS custom property clamped when viewport resizes while pinned
  useEffect(() => {
    if (!pinned || covered || typeof window === "undefined") return;
    const syncToViewport = () => {
      if (draggingRef.current) return;
      const clamped = loadSplitWidthVw(window.innerWidth);
      applySplitWidthCssVar(clamped, window.innerWidth);
      handleRef.current?.setAttribute(
        "aria-valuenow",
        String(Math.round(clamped))
      );
    };
    syncToViewport();
    window.addEventListener("resize", syncToViewport, { passive: true });
    return () => window.removeEventListener("resize", syncToViewport);
  }, [pinned, covered]);

  const handleResizePointerDown = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (e.button !== 0) return;
      e.preventDefault();
      e.stopPropagation();
      draggingRef.current = true;
      activePointerIdRef.current = e.pointerId;
      latestVwRef.current = null;
      try {
        e.currentTarget.setPointerCapture?.(e.pointerId);
      } catch {
        // Ignore if pointer capture is unavailable
      }
      if (typeof document !== "undefined" && document.documentElement) {
        document.documentElement.dataset.splitResizing = "true";
      }
      setResizing(true);
    },
    []
  );

  const handleResizePointerMove = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (
        !draggingRef.current ||
        activePointerIdRef.current !== e.pointerId
      ) {
        return;
      }
      const viewportWidth = window.innerWidth;
      if (!viewportWidth) return;
      const rawVw =
        ((viewportWidth - e.clientX) / viewportWidth) * 100 +
        (stacked ? STACKED_PINNED_OFFSET_VW : 0);
      const clamped = clampSplitWidthVw(rawVw, viewportWidth);
      latestVwRef.current = clamped;
      applySplitWidthCssVar(clamped, viewportWidth);
    },
    [stacked]
  );

  const handleResizePointerEnd = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (
        activePointerIdRef.current !== null &&
        e.pointerId !== activePointerIdRef.current
      ) {
        return;
      }
      finishResize(true);
    },
    [finishResize]
  );

  const handleResizeDoubleClick = useCallback(
    (e: React.MouseEvent<HTMLDivElement>) => {
      e.preventDefault();
      e.stopPropagation();
      if (draggingRef.current) {
        finishResize(false);
      }
      const next = resetSplitWidthVw();
      handleRef.current?.setAttribute("aria-valuenow", String(Math.round(next)));
    },
    [finishResize]
  );

  const handleResizeKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLDivElement>) => {
      if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
        e.preventDefault();
        e.stopPropagation();
        const delta =
          e.key === "ArrowLeft"
            ? KEYBOARD_RESIZE_STEP_VW
            : -KEYBOARD_RESIZE_STEP_VW;
        const viewportWidth =
          typeof window !== "undefined" ? window.innerWidth : undefined;
        const current = readSplitWidthCssVar(viewportWidth);
        const next = clampSplitWidthVw(current + delta, viewportWidth);
        applySplitWidthCssVar(next, viewportWidth);
        saveSplitWidthVw(next, viewportWidth);
        handleRef.current?.setAttribute(
          "aria-valuenow",
          String(Math.round(next))
        );
      } else if (e.key === "Home" || e.key === "Enter") {
        e.preventDefault();
        e.stopPropagation();
        const next = resetSplitWidthVw();
        handleRef.current?.setAttribute(
          "aria-valuenow",
          String(Math.round(next))
        );
      }
    },
    []
  );

  const isVisible = entered && !closing;
  const showResizeHandle = pinned && !covered;

  const effectiveWidth = pinned
    ? stacked
      ? `calc(var(${SPLIT_WIDTH_CSS_VAR}, ${DEFAULT_SPLIT_WIDTH_VW}vw) - ${STACKED_PINNED_OFFSET_VW}vw)`
      : `var(${SPLIT_WIDTH_CSS_VAR}, ${DEFAULT_SPLIT_WIDTH_VW}vw)`
    : width;

  const panelTransform = !isVisible
    ? "translate3d(100%, 0, 0)"
    : covered
    ? "translate3d(-14px, 0, 0)"
    : "translate3d(0, 0, 0)";

  const resolvedZIndexClass = resolveSlideDrawerZIndexClass({
    pinned,
    stacked,
    zIndexClass,
  });

  return (
    <div
      onClick={pinned ? undefined : requestClose}
      style={{
        transition: `background-color ${closing ? 180 : 240}ms ease-out`,
      }}
      className={`fixed flex justify-end ${resolvedZIndexClass} ${
        pinned
          ? "top-11 bottom-0 right-0 pointer-events-none"
          : `inset-0 ${
              isVisible
                ? stacked
                  ? "bg-black/30"
                  : "bg-black/48"
                : "bg-black/0"
            }`
      }`}
    >
      <aside
        onClick={(e) => e.stopPropagation()}
        style={{
          width: effectiveWidth,
          transform: panelTransform,
          filter: covered && isVisible ? "brightness(0.84)" : "brightness(1)",
          transition: resizing
            ? "none"
            : closing
            ? "transform 190ms cubic-bezier(0.4, 0, 1, 1), width 220ms cubic-bezier(0.22, 1, 0.36, 1), filter 220ms ease-out"
            : "transform 250ms cubic-bezier(0.22, 1, 0.36, 1), width 220ms cubic-bezier(0.22, 1, 0.36, 1), filter 220ms ease-out",
        }}
        className={`split-drawer-panel relative h-full max-w-full bg-panel border-l flex flex-col will-change-transform pointer-events-auto ${
          stacked
            ? "border-indigo-400/25 shadow-[-28px_0_72px_rgba(0,0,0,0.85)]"
            : pinned
            ? "border-line shadow-[-12px_0_32px_rgba(0,0,0,0.4)]"
            : "border-line shadow-[-20px_0_60px_rgba(0,0,0,0.7)]"
        }`}
      >
        {showResizeHandle && (
          <div
            ref={handleRef}
            role="separator"
            aria-orientation="vertical"
            aria-label="Resize split drawer (double-click to reset)"
            aria-valuemin={MIN_SPLIT_WIDTH_VW}
            aria-valuemax={MAX_SPLIT_WIDTH_VW}
            tabIndex={0}
            title="Drag to resize · Double-click to reset"
            onPointerDown={handleResizePointerDown}
            onPointerMove={handleResizePointerMove}
            onPointerUp={handleResizePointerEnd}
            onPointerCancel={handleResizePointerEnd}
            onLostPointerCapture={handleResizePointerEnd}
            onDoubleClick={handleResizeDoubleClick}
            onKeyDown={handleResizeKeyDown}
            className="group absolute top-0 bottom-0 left-0 -translate-x-1/2 w-2.5 z-20 cursor-col-resize touch-none select-none flex items-center justify-center focus:outline-none"
          >
            <span
              aria-hidden="true"
              className={`h-full w-[2px] transition-colors duration-150 ${
                resizing
                  ? "bg-indigo-400/70"
                  : "bg-transparent group-hover:bg-indigo-400/70 group-focus-visible:bg-indigo-400/70"
              }`}
            />
          </div>
        )}
        {typeof children === "function"
          ? children({ requestClose })
          : children}
      </aside>
    </div>
  );
};
