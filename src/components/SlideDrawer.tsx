import React, { useCallback, useEffect, useRef, useState } from "react";

interface SlideDrawerProps {
  /** CSS width expression, e.g. `min(760px, 60vw)` */
  width: string;
  /** True when docked side-by-side with MasterChat on wide viewports (no backdrop, interactive left pane). */
  pinned?: boolean;
  /** True when this drawer is stacked on top of another drawer (`z-50`). */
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
  const closingRef = useRef(false);
  const timerRef = useRef<number | null>(null);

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

  const isVisible = entered && !closing;

  const panelTransform = !isVisible
    ? "translate3d(100%, 0, 0)"
    : covered
    ? "translate3d(-14px, 0, 0)"
    : "translate3d(0, 0, 0)";

  return (
    <div
      onClick={pinned ? undefined : requestClose}
      style={{
        transition: `background-color ${closing ? 180 : 240}ms ease-out`,
      }}
      className={`fixed flex justify-end ${
        zIndexClass ?? (stacked ? "z-50" : "z-40")
      } ${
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
          width,
          transform: panelTransform,
          filter: covered && isVisible ? "brightness(0.84)" : "brightness(1)",
          transition: closing
            ? "transform 190ms cubic-bezier(0.4, 0, 1, 1), width 220ms cubic-bezier(0.22, 1, 0.36, 1), filter 220ms ease-out"
            : "transform 250ms cubic-bezier(0.22, 1, 0.36, 1), width 220ms cubic-bezier(0.22, 1, 0.36, 1), filter 220ms ease-out",
        }}
        className={`h-full max-w-full bg-[#0d111b] border-l flex flex-col will-change-transform pointer-events-auto ${
          stacked
            ? "border-indigo-400/25 shadow-[-28px_0_72px_rgba(0,0,0,0.85)]"
            : pinned
            ? "border-white/[0.09] shadow-[-12px_0_32px_rgba(0,0,0,0.4)]"
            : "border-white/[0.09] shadow-[-20px_0_60px_rgba(0,0,0,0.7)]"
        }`}
      >
        {typeof children === "function"
          ? children({ requestClose })
          : children}
      </aside>
    </div>
  );
};
