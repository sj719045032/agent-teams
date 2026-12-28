import { describe, expect, it } from "vitest";
import {
  computeDistanceToBottom,
  nextStickyState,
} from "../hooks/useStickyAutoScroll";

describe("useStickyAutoScroll state machine", () => {
  it("never disengages stickiness when content height jumps (cards/images/streaming)", () => {
    // Scroll container was sticky at scrollTop=800; a tall card mounted so distToBottom jumped to 420px
    // without the user scrolling up (nextScrollTop === prevScrollTop).
    const next = nextStickyState({
      prevSticky: true,
      prevScrollTop: 800,
      nextScrollTop: 800,
      distToBottom: 420,
      programmatic: false,
    });
    expect(next).toBe(true);
  });

  it("disengages stickiness immediately when user actively scrolls upward", () => {
    const next = nextStickyState({
      prevSticky: true,
      prevScrollTop: 800,
      nextScrollTop: 720,
      distToBottom: 160,
      programmatic: false,
    });
    expect(next).toBe(false);
  });

  it("re-engages stickiness once user scrolls back near the bottom", () => {
    const next = nextStickyState({
      prevSticky: false,
      prevScrollTop: 600,
      nextScrollTop: 860,
      distToBottom: 30,
      programmatic: false,
    });
    expect(next).toBe(true);
  });

  it("ignores intermediate scroll events during programmatic smooth scroll", () => {
    // Mid-flight smooth scroll reports distToBottom > threshold and even slight bounce
    const next = nextStickyState({
      prevSticky: true,
      prevScrollTop: 500,
      nextScrollTop: 480,
      distToBottom: 300,
      programmatic: true,
    });
    expect(next).toBe(true);
  });

  it("computes non-negative distance to bottom safely", () => {
    expect(computeDistanceToBottom(1000, 600, 400)).toBe(0);
    expect(computeDistanceToBottom(1200, 600, 400)).toBe(200);
    expect(computeDistanceToBottom(300, 100, 400)).toBe(0);
  });
});
