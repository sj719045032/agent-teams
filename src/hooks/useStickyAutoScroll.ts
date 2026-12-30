import { useCallback, useEffect, useRef, useState } from "react";

export const DEFAULT_REENGAGE_BOTTOM_PX = 48;
const SHOW_BUTTON_MIN_OVERFLOW_PX = 100;
const INSTANT_PROGRAMMATIC_GUARD_MS = 120;
const SMOOTH_PROGRAMMATIC_GUARD_MS = 650;

export interface StickyTransitionInput {
  prevSticky: boolean;
  prevScrollTop: number;
  nextScrollTop: number;
  distToBottom: number;
  programmatic: boolean;
  reengageThreshold?: number;
}

/**
 * Pure sticky-scroll state transition helper.
 *
 * Guarantees:
 * 1. Programmatic scroll-to-bottom frames (instant or smooth) NEVER disengage stickiness.
 * 2. Reaching within `reengageThreshold` of the bottom always re-engages stickiness.
 * 3. Only genuine upward user scrolling (`nextScrollTop < prevScrollTop - 2`) disengages
 *    stickiness — sudden `scrollHeight` expansion (cards, images, Mermaid, streaming blocks)
 *    never falsely turns off auto-scroll.
 */
export function nextStickyState({
  prevSticky,
  prevScrollTop,
  nextScrollTop,
  distToBottom,
  programmatic,
  reengageThreshold = DEFAULT_REENGAGE_BOTTOM_PX,
}: StickyTransitionInput): boolean {
  if (programmatic) {
    return prevSticky;
  }
  if (distToBottom <= reengageThreshold) {
    return true;
  }
  if (nextScrollTop < prevScrollTop - 2) {
    return false;
  }
  return prevSticky;
}

export function computeDistanceToBottom(
  scrollHeight: number,
  scrollTop: number,
  clientHeight: number
): number {
  return Math.max(0, scrollHeight - scrollTop - clientHeight);
}

export interface UseStickyAutoScrollOptions {
  /** Changing this key (e.g. taskId, tab, teamId) resets stickiness to bottom. */
  resetKey?: string | number | null;
  /** Disable observation when container is hidden/inactive. */
  enabled?: boolean;
  /** Distance from bottom (px) that re-engages stickiness. */
  reengageThreshold?: number;
}

export interface UseStickyAutoScrollResult {
  /** Callback ref to attach to the scrollable outer container (`overflow-y-auto`). */
  scrollContainerRef: (node: HTMLDivElement | null) => void;
  /** Callback ref to attach to the inner growing content wrapper observed by `ResizeObserver`. */
  contentContainerRef: (node: HTMLDivElement | null) => void;
  /** Direct element ref for imperative DOM queries (e.g. `querySelector`). */
  scrollElRef: React.RefObject<HTMLDivElement | null>;
  /** `onScroll` handler for the scrollable outer container. */
  handleScroll: () => void;
  /** Whether the floating "jump to latest" pill should be displayed. */
  showScrollToBottom: boolean;
  /** Re-engages stickiness and scrolls to bottom (`smooth` optional). */
  scrollToBottom: (opts?: { smooth?: boolean }) => void;
  /** Marks stickiness active prior to sending a new message. */
  engageSticky: () => void;
  /** Explicitly disengages stickiness (e.g. when jumping up to a cited message). */
  disengageSticky: () => void;
  /** Optional manual nudge to keep pinned to bottom when sticky. */
  scheduleStickToBottom: () => void;
}

/**
 * Shared ResizeObserver-backed sticky auto-scroll hook reused across
 * `MasterChat`, `TaskArtifactDrawer` (`timeline`), and `TeamBoardDrawer`.
 */
export function useStickyAutoScroll(
  options: UseStickyAutoScrollOptions = {}
): UseStickyAutoScrollResult {
  const {
    resetKey = null,
    enabled = true,
    reengageThreshold = DEFAULT_REENGAGE_BOTTOM_PX,
  } = options;

  const scrollElRef = useRef<HTMLDivElement | null>(null);
  const contentElRef = useRef<HTMLDivElement | null>(null);
  const [scrollNode, setScrollNode] = useState<HTMLDivElement | null>(null);
  const [contentNode, setContentNode] = useState<HTMLDivElement | null>(null);

  const enabledRef = useRef(enabled);
  enabledRef.current = enabled;

  const stickyRef = useRef(true);
  const lastScrollTopRef = useRef(0);
  const programmaticUntilRef = useRef(0);
  const rafRef = useRef<number | null>(null);
  const [showScrollToBottom, setShowScrollToBottom] = useState(false);

  const cancelPendingScroll = useCallback(() => {
    if (rafRef.current !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
  }, []);

  const scrollContainerRef = useCallback((node: HTMLDivElement | null) => {
    scrollElRef.current = node;
    setScrollNode(node);
    if (node) {
      lastScrollTopRef.current = node.scrollTop;
    }
  }, []);

  const contentContainerRef = useCallback((node: HTMLDivElement | null) => {
    contentElRef.current = node;
    setContentNode(node);
  }, []);

  const applyScrollBottomNow = useCallback((smooth = false) => {
    const el = scrollElRef.current;
    if (!el) return;
    const now = typeof performance !== "undefined" ? performance.now() : Date.now();
    programmaticUntilRef.current =
      now + (smooth ? SMOOTH_PROGRAMMATIC_GUARD_MS : INSTANT_PROGRAMMATIC_GUARD_MS);
    if (smooth && typeof el.scrollTo === "function") {
      el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
    } else {
      el.scrollTop = el.scrollHeight;
    }
    lastScrollTopRef.current = el.scrollTop;
  }, []);

  const scheduleStickToBottom = useCallback(() => {
    if (
      !enabled ||
      !enabledRef.current ||
      !stickyRef.current ||
      !scrollElRef.current
    ) {
      return;
    }
    if (typeof requestAnimationFrame !== "function") {
      applyScrollBottomNow(false);
      return;
    }
    cancelPendingScroll();
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = null;
      if (enabledRef.current && stickyRef.current && scrollElRef.current) {
        applyScrollBottomNow(false);
      }
    });
  }, [enabled, applyScrollBottomNow, cancelPendingScroll]);

  const handleScroll = useCallback(() => {
    if (!enabledRef.current) return;
    const el = scrollElRef.current;
    if (!el) return;
    const now = typeof performance !== "undefined" ? performance.now() : Date.now();
    const programmatic = now < programmaticUntilRef.current;
    const dist = computeDistanceToBottom(
      el.scrollHeight,
      el.scrollTop,
      el.clientHeight
    );
    const nextSticky = nextStickyState({
      prevSticky: stickyRef.current,
      prevScrollTop: lastScrollTopRef.current,
      nextScrollTop: el.scrollTop,
      distToBottom: dist,
      programmatic,
      reengageThreshold,
    });
    stickyRef.current = nextSticky;
    lastScrollTopRef.current = el.scrollTop;

    const hasOverflow = el.scrollHeight > el.clientHeight + SHOW_BUTTON_MIN_OVERFLOW_PX;
    const shouldShow = !nextSticky && dist > reengageThreshold && hasOverflow;
    setShowScrollToBottom((prev) => (prev === shouldShow ? prev : shouldShow));
  }, [reengageThreshold]);

  const scrollToBottom = useCallback(
    (opts?: { smooth?: boolean }) => {
      if (!enabledRef.current) return;
      stickyRef.current = true;
      setShowScrollToBottom(false);
      applyScrollBottomNow(Boolean(opts?.smooth));
    },
    [applyScrollBottomNow]
  );

  const engageSticky = useCallback(() => {
    if (!enabledRef.current) return;
    stickyRef.current = true;
    setShowScrollToBottom(false);
    scheduleStickToBottom();
  }, [scheduleStickToBottom]);

  const disengageSticky = useCallback(() => {
    stickyRef.current = false;
  }, []);

  // Re-engage & scroll to bottom cleanly whenever resetKey or mounted scroll node changes
  useEffect(() => {
    if (!enabled) {
      cancelPendingScroll();
      setShowScrollToBottom(false);
      return;
    }
    if (!scrollNode) return;
    stickyRef.current = true;
    setShowScrollToBottom(false);
    scheduleStickToBottom();
  }, [enabled, resetKey, scrollNode, scheduleStickToBottom, cancelPendingScroll]);

  // Observe inner content height & viewport resize via ResizeObserver so streaming tokens,
  // async images, cards, and Mermaid diagrams always stay glued to bottom when sticky.
  useEffect(() => {
    if (!enabled || !scrollNode || typeof ResizeObserver === "undefined") {
      return;
    }
    const ro = new ResizeObserver(() => {
      if (!enabledRef.current) return;
      if (stickyRef.current) {
        scheduleStickToBottom();
      } else {
        const el = scrollElRef.current;
        if (!el) return;
        const dist = computeDistanceToBottom(
          el.scrollHeight,
          el.scrollTop,
          el.clientHeight
        );
        const hasOverflow =
          el.scrollHeight > el.clientHeight + SHOW_BUTTON_MIN_OVERFLOW_PX;
        const shouldShow = dist > reengageThreshold && hasOverflow;
        setShowScrollToBottom((prev) => (prev === shouldShow ? prev : shouldShow));
      }
    });
    ro.observe(scrollNode);
    if (contentNode) {
      ro.observe(contentNode);
    }
    return () => {
      ro.disconnect();
    };
  }, [enabled, scrollNode, contentNode, reengageThreshold, scheduleStickToBottom]);

  useEffect(() => cancelPendingScroll, [cancelPendingScroll]);

  return {
    scrollContainerRef,
    contentContainerRef,
    scrollElRef,
    handleScroll,
    showScrollToBottom,
    scrollToBottom,
    engageSticky,
    disengageSticky,
    scheduleStickToBottom,
  };
}
