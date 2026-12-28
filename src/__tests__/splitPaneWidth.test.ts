import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  AUTO_SPLIT_MIN_WIDTH_PX,
  DEFAULT_SPLIT_WIDTH_VW,
  MAX_SPLIT_WIDTH_VW,
  MIN_LEFT_PANE_PX,
  MIN_RIGHT_PANE_PX,
  MIN_SPLIT_WIDTH_VW,
  SPLIT_PINNED_STORAGE_KEY,
  SPLIT_WIDTH_CSS_VAR,
  SPLIT_WIDTH_STORAGE_KEY,
  applySplitWidthCssVar,
  clampSplitWidthVw,
  hasExplicitSplitPinnedPreference,
  initSplitWidthCssVar,
  loadSplitPinnedPreference,
  loadSplitWidthVw,
  readSplitWidthCssVar,
  resetSplitWidthVw,
  saveSplitPinnedPreference,
  saveSplitWidthVw,
} from "../utils/splitPaneWidth";

interface MockDom {
  storage: Map<string, string>;
  cssProps: Map<string, string>;
  setInnerWidth: (w: number) => void;
}

function installMockDom(initialWidth = 1440): MockDom {
  const storage = new Map<string, string>();
  const cssProps = new Map<string, string>();
  let innerWidth = initialWidth;

  const mockWindow = {
    get innerWidth() {
      return innerWidth;
    },
    localStorage: {
      getItem: (key: string) => (storage.has(key) ? storage.get(key)! : null),
      setItem: (key: string, value: string) => {
        storage.set(key, String(value));
      },
      removeItem: (key: string) => {
        storage.delete(key);
      },
    },
  };

  const mockDocument = {
    documentElement: {
      style: {
        setProperty: (name: string, value: string) => {
          cssProps.set(name, value);
        },
        getPropertyValue: (name: string) => cssProps.get(name) ?? "",
      },
    },
  };

  vi.stubGlobal("window", mockWindow);
  vi.stubGlobal("document", mockDocument);

  return {
    storage,
    cssProps,
    setInnerWidth: (w: number) => {
      innerWidth = w;
    },
  };
}

describe("splitPaneWidth", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  describe("clampSplitWidthVw", () => {
    it("clamps within 28vw–72vw when viewportWidth is omitted", () => {
      expect(clampSplitWidthVw(10)).toBe(MIN_SPLIT_WIDTH_VW);
      expect(clampSplitWidthVw(28)).toBe(28);
      expect(clampSplitWidthVw(46)).toBe(46);
      expect(clampSplitWidthVw(72)).toBe(72);
      expect(clampSplitWidthVw(95)).toBe(MAX_SPLIT_WIDTH_VW);
    });

    it("falls back to default for non-finite values", () => {
      expect(clampSplitWidthVw(Number.NaN)).toBe(DEFAULT_SPLIT_WIDTH_VW);
      expect(clampSplitWidthVw(Number.POSITIVE_INFINITY)).toBe(
        DEFAULT_SPLIT_WIDTH_VW
      );
      expect(clampSplitWidthVw(Number.NEGATIVE_INFINITY)).toBe(
        DEFAULT_SPLIT_WIDTH_VW
      );
    });

    it("enforces min pixel widths on tighter wide viewports (e.g. 1180px)", () => {
      const vp = 1180;
      const minAllowed = clampSplitWidthVw(10, vp);
      const maxAllowed = clampSplitWidthVw(90, vp);

      // Right pane >= 380px
      expect((minAllowed / 100) * vp).toBeGreaterThanOrEqual(
        MIN_RIGHT_PANE_PX - 0.1
      );
      expect(minAllowed).toBeGreaterThan(MIN_SPLIT_WIDTH_VW);

      // Left pane >= 360px
      expect(((100 - maxAllowed) / 100) * vp).toBeGreaterThanOrEqual(
        MIN_LEFT_PANE_PX - 0.1
      );
      expect(maxAllowed).toBeLessThan(MAX_SPLIT_WIDTH_VW);
    });

    it("uses 28vw–72vw bounds on spacious viewports (e.g. 1600px)", () => {
      expect(clampSplitWidthVw(15, 1600)).toBe(MIN_SPLIT_WIDTH_VW);
      expect(clampSplitWidthVw(85, 1600)).toBe(MAX_SPLIT_WIDTH_VW);
      expect(clampSplitWidthVw(52.345, 1600)).toBe(52.35);
    });

    it("stays safe and bounded even on degenerate narrow viewports (<740px)", () => {
      const result = clampSplitWidthVw(46, 600);
      expect(Number.isFinite(result)).toBe(true);
      expect(result).toBeGreaterThanOrEqual(MIN_SPLIT_WIDTH_VW);
      expect(result).toBeLessThanOrEqual(MAX_SPLIT_WIDTH_VW);
    });
  });

  describe("persistence & CSS custom property synchronization", () => {
    let dom: MockDom;

    beforeEach(() => {
      dom = installMockDom(1440);
    });

    it("loads default width when storage is empty or corrupt", () => {
      expect(loadSplitWidthVw()).toBe(DEFAULT_SPLIT_WIDTH_VW);

      dom.storage.set(SPLIT_WIDTH_STORAGE_KEY, "not-a-number");
      expect(loadSplitWidthVw()).toBe(DEFAULT_SPLIT_WIDTH_VW);

      dom.storage.set(SPLIT_WIDTH_STORAGE_KEY, "   ");
      expect(loadSplitWidthVw()).toBe(DEFAULT_SPLIT_WIDTH_VW);
    });

    it("saves, clamps, and reloads persisted width", () => {
      saveSplitWidthVw(58.5);
      expect(dom.storage.get(SPLIT_WIDTH_STORAGE_KEY)).toBe("58.5");
      expect(loadSplitWidthVw()).toBe(58.5);

      saveSplitWidthVw(99);
      expect(dom.storage.get(SPLIT_WIDTH_STORAGE_KEY)).toBe(
        String(MAX_SPLIT_WIDTH_VW)
      );
      expect(loadSplitWidthVw()).toBe(MAX_SPLIT_WIDTH_VW);
    });

    it("re-clamps persisted width to tighter viewport without clobbering saved preference", () => {
      saveSplitWidthVw(72);
      expect(dom.storage.get(SPLIT_WIDTH_STORAGE_KEY)).toBe("72");

      dom.setInnerWidth(1180);
      const clampedForTight = loadSplitWidthVw();
      expect(clampedForTight).toBeLessThan(72);
      // Original saved value remains untouched for when the window widens again
      expect(dom.storage.get(SPLIT_WIDTH_STORAGE_KEY)).toBe("72");

      dom.setInnerWidth(1600);
      expect(loadSplitWidthVw()).toBe(72);
    });

    it("applies and reads the root CSS custom property", () => {
      applySplitWidthCssVar(54);
      expect(dom.cssProps.get(SPLIT_WIDTH_CSS_VAR)).toBe("54vw");
      expect(readSplitWidthCssVar()).toBe(54);

      applySplitWidthCssVar(12);
      expect(dom.cssProps.get(SPLIT_WIDTH_CSS_VAR)).toBe(
        `${MIN_SPLIT_WIDTH_VW}vw`
      );
      expect(readSplitWidthCssVar()).toBe(MIN_SPLIT_WIDTH_VW);
    });

    it("resets storage and CSS variable back to 46vw", () => {
      saveSplitWidthVw(64);
      applySplitWidthCssVar(64);
      expect(dom.cssProps.get(SPLIT_WIDTH_CSS_VAR)).toBe("64vw");

      const reset = resetSplitWidthVw();
      expect(reset).toBe(DEFAULT_SPLIT_WIDTH_VW);
      expect(dom.storage.has(SPLIT_WIDTH_STORAGE_KEY)).toBe(false);
      expect(dom.cssProps.get(SPLIT_WIDTH_CSS_VAR)).toBe(
        `${DEFAULT_SPLIT_WIDTH_VW}vw`
      );
      expect(loadSplitWidthVw()).toBe(DEFAULT_SPLIT_WIDTH_VW);
    });

    it("initSplitWidthCssVar restores persisted width immediately", () => {
      dom.storage.set(SPLIT_WIDTH_STORAGE_KEY, "61.25");
      const initialized = initSplitWidthCssVar();
      expect(initialized).toBe(61.25);
      expect(dom.cssProps.get(SPLIT_WIDTH_CSS_VAR)).toBe("61.25vw");
    });

    it("degrades gracefully when localStorage throws", () => {
      vi.stubGlobal("window", {
        innerWidth: 1440,
        localStorage: {
          getItem: () => {
            throw new Error("SecurityError");
          },
          setItem: () => {
            throw new Error("QuotaExceededError");
          },
          removeItem: () => {
            throw new Error("SecurityError");
          },
        },
      });

      expect(loadSplitWidthVw()).toBe(DEFAULT_SPLIT_WIDTH_VW);
      expect(() => saveSplitWidthVw(55)).not.toThrow();
      expect(resetSplitWidthVw()).toBe(DEFAULT_SPLIT_WIDTH_VW);
    });

    it("degrades gracefully in non-DOM environments (SSR / Node)", () => {
      vi.unstubAllGlobals();
      expect(loadSplitWidthVw()).toBe(DEFAULT_SPLIT_WIDTH_VW);
      expect(() => saveSplitWidthVw(50)).not.toThrow();
      expect(() => applySplitWidthCssVar(50)).not.toThrow();
      expect(initSplitWidthCssVar()).toBe(DEFAULT_SPLIT_WIDTH_VW);
      expect(resetSplitWidthVw()).toBe(DEFAULT_SPLIT_WIDTH_VW);
    });

    it("auto-enables split pin on wide viewports (>= 1440px) when unset and persists manual overrides", () => {
      expect(hasExplicitSplitPinnedPreference()).toBe(false);

      dom.setInnerWidth(AUTO_SPLIT_MIN_WIDTH_PX);
      expect(loadSplitPinnedPreference()).toBe(true);

      dom.setInnerWidth(AUTO_SPLIT_MIN_WIDTH_PX - 1);
      expect(loadSplitPinnedPreference()).toBe(false);

      saveSplitPinnedPreference(false);
      expect(hasExplicitSplitPinnedPreference()).toBe(true);
      expect(dom.storage.get(SPLIT_PINNED_STORAGE_KEY)).toBe("false");
      // Explicit false overrides wide viewport auto-split
      dom.setInnerWidth(1920);
      expect(loadSplitPinnedPreference()).toBe(false);

      saveSplitPinnedPreference(true);
      dom.setInnerWidth(1200);
      expect(loadSplitPinnedPreference()).toBe(true);
    });
  });
});
