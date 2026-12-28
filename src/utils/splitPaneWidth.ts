export const DEFAULT_SPLIT_WIDTH_VW = 46;
export const MIN_SPLIT_WIDTH_VW = 28;
export const MAX_SPLIT_WIDTH_VW = 72;
export const MIN_LEFT_PANE_PX = 360;
export const MIN_RIGHT_PANE_PX = 380;
export const AUTO_SPLIT_MIN_WIDTH_PX = 1440;
export const SPLIT_WIDTH_STORAGE_KEY = "agent-teams:split-drawer-width-vw";
export const SPLIT_PINNED_STORAGE_KEY = "agent-teams:split-drawer-pinned";
export const SPLIT_WIDTH_CSS_VAR = "--split-drawer-width";

function roundVw(value: number): number {
  return Math.round(value * 100) / 100;
}

function getViewportWidth(): number | undefined {
  if (
    typeof window !== "undefined" &&
    Number.isFinite(window.innerWidth) &&
    window.innerWidth > 0
  ) {
    return window.innerWidth;
  }
  return undefined;
}

/**
 * Clamp a split-pane drawer width (in `vw`) so both the left MasterChat pane
 * and the right pinned drawer remain comfortably usable.
 */
export function clampSplitWidthVw(vw: number, viewportWidth?: number): number {
  const safeVw = Number.isFinite(vw) ? vw : DEFAULT_SPLIT_WIDTH_VW;
  let effectiveMin = MIN_SPLIT_WIDTH_VW;
  let effectiveMax = MAX_SPLIT_WIDTH_VW;

  if (
    viewportWidth !== undefined &&
    Number.isFinite(viewportWidth) &&
    viewportWidth > 0
  ) {
    const minRightVw = (MIN_RIGHT_PANE_PX / viewportWidth) * 100;
    const maxRightVw =
      ((viewportWidth - MIN_LEFT_PANE_PX) / viewportWidth) * 100;
    effectiveMin = Math.max(MIN_SPLIT_WIDTH_VW, minRightVw);
    effectiveMax = Math.min(MAX_SPLIT_WIDTH_VW, maxRightVw);
  }

  if (effectiveMin > effectiveMax) {
    const balanced = (effectiveMin + effectiveMax) / 2;
    return roundVw(
      Math.min(MAX_SPLIT_WIDTH_VW, Math.max(MIN_SPLIT_WIDTH_VW, balanced))
    );
  }

  return roundVw(Math.min(effectiveMax, Math.max(effectiveMin, safeVw)));
}

/**
 * Load the persisted split-pane drawer width from localStorage, falling back
 * to `DEFAULT_SPLIT_WIDTH_VW` if unset, unreadable, or corrupt.
 */
export function loadSplitWidthVw(viewportWidth?: number): number {
  const vp = viewportWidth ?? getViewportWidth();
  try {
    if (typeof window === "undefined" || !window.localStorage) {
      return clampSplitWidthVw(DEFAULT_SPLIT_WIDTH_VW, vp);
    }
    const raw = window.localStorage.getItem(SPLIT_WIDTH_STORAGE_KEY);
    if (raw === null || raw.trim() === "") {
      return clampSplitWidthVw(DEFAULT_SPLIT_WIDTH_VW, vp);
    }
    const parsed = Number(raw);
    if (!Number.isFinite(parsed)) {
      return clampSplitWidthVw(DEFAULT_SPLIT_WIDTH_VW, vp);
    }
    return clampSplitWidthVw(parsed, vp);
  } catch {
    return clampSplitWidthVw(DEFAULT_SPLIT_WIDTH_VW, vp);
  }
}

/**
 * Persist a clamped split-pane drawer width to localStorage.
 */
export function saveSplitWidthVw(vw: number, viewportWidth?: number): void {
  const clamped = clampSplitWidthVw(vw, viewportWidth ?? getViewportWidth());
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(SPLIT_WIDTH_STORAGE_KEY, String(clamped));
    }
  } catch {
    // Ignore storage quota / security errors
  }
}

/**
 * Apply the clamped split-pane width directly to the root CSS custom property
 * (`--split-drawer-width`) so left & right panes stay locked at 60fps with zero
 * React re-renders.
 */
export function applySplitWidthCssVar(
  vw: number,
  viewportWidth?: number
): void {
  if (typeof document === "undefined" || !document.documentElement) return;
  const clamped = clampSplitWidthVw(vw, viewportWidth ?? getViewportWidth());
  document.documentElement.style.setProperty(
    SPLIT_WIDTH_CSS_VAR,
    `${clamped}vw`
  );
}

/**
 * Read the currently applied CSS custom property value (in `vw`), falling back
 * to `loadSplitWidthVw` when unset.
 */
export function readSplitWidthCssVar(viewportWidth?: number): number {
  const vp = viewportWidth ?? getViewportWidth();
  if (typeof document !== "undefined" && document.documentElement) {
    const raw = document.documentElement.style
      .getPropertyValue(SPLIT_WIDTH_CSS_VAR)
      .trim();
    if (raw.endsWith("vw")) {
      const parsed = Number(raw.slice(0, -2));
      if (Number.isFinite(parsed)) {
        return clampSplitWidthVw(parsed, vp);
      }
    }
  }
  return loadSplitWidthVw(vp);
}

/**
 * Reset the split-pane drawer width back to the default (46vw), clearing any
 * saved override and updating the root CSS variable immediately.
 */
export function resetSplitWidthVw(viewportWidth?: number): number {
  const vp = viewportWidth ?? getViewportWidth();
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.removeItem(SPLIT_WIDTH_STORAGE_KEY);
    }
  } catch {
    // Ignore storage errors
  }
  const next = clampSplitWidthVw(DEFAULT_SPLIT_WIDTH_VW, vp);
  applySplitWidthCssVar(next, vp);
  return next;
}

/**
 * Initialize `--split-drawer-width` on the root element from persisted state.
 * Safe to invoke early on module load to prevent any width flash.
 */
export function initSplitWidthCssVar(viewportWidth?: number): number {
  const vp = viewportWidth ?? getViewportWidth();
  const width = loadSplitWidthVw(vp);
  applySplitWidthCssVar(width, vp);
  return width;
}

/**
 * Returns true if the user has explicitly toggled and persisted a split-screen
 * pin preference (`true` or `false`) in localStorage.
 */
export function hasExplicitSplitPinnedPreference(): boolean {
  try {
    if (typeof window === "undefined" || !window.localStorage) {
      return false;
    }
    const raw = window.localStorage.getItem(SPLIT_PINNED_STORAGE_KEY);
    return raw === "true" || raw === "false";
  } catch {
    return false;
  }
}

/**
 * Load the persisted split-screen pin preference. When the user has never
 * explicitly toggled it, defaults to `true` on wide viewports (>= 1440px)
 * so MasterChat and the active task drawer sit side-by-side automatically.
 */
export function loadSplitPinnedPreference(viewportWidth?: number): boolean {
  const vp = viewportWidth ?? getViewportWidth();
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      const raw = window.localStorage.getItem(SPLIT_PINNED_STORAGE_KEY);
      if (raw === "true") return true;
      if (raw === "false") return false;
    }
  } catch {
    // Ignore storage errors and fall back to viewport heuristic
  }
  return vp !== undefined && vp >= AUTO_SPLIT_MIN_WIDTH_PX;
}

/**
 * Persist the user's explicit split-screen pin preference to localStorage.
 */
export function saveSplitPinnedPreference(pinned: boolean): void {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(
        SPLIT_PINNED_STORAGE_KEY,
        pinned ? "true" : "false"
      );
    }
  } catch {
    // Ignore storage quota / security errors
  }
}
