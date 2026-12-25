import { describe, expect, it } from "vitest";
import {
  buildMasterMessageFingerprint,
  createMasterSendGuard,
} from "../utils/masterSendGuard";

describe("masterSendGuard", () => {
  it("normalizes fingerprint deterministically across whitespace and attachment ordering", () => {
    const a = buildMasterMessageFingerprint("  hello world  ", ["att-2", "att-1", "att-2"], "Audit");
    const b = buildMasterMessageFingerprint("hello world", ["att-1", "att-2"], " audit ");
    expect(a).toBe(b);
  });

  it("blocks synchronous concurrent double-submits and short-window duplicate resends", () => {
    let clock = 10_000;
    let seq = 0;
    const guard = createMasterSendGuard({
      dedupWindowMs: 3_000,
      now: () => clock,
      generateId: () => `cmid-${++seq}`,
    });

    const first = guard.begin("检查状态", [], "status");
    expect(first).not.toBeNull();
    expect(first!.clientMessageId).toBe("cmid-1");
    expect(guard.isInFlight()).toBe(true);

    // Concurrent duplicate (or even different message) while first is still in flight -> blocked
    expect(guard.begin("检查状态", [], "status")).toBeNull();
    expect(guard.begin("另一条消息", [], null)).toBeNull();

    // Finish first successfully
    first!.finish(true);
    expect(guard.isInFlight()).toBe(false);

    // Identical resend within 3s dedup window -> blocked
    clock += 1_500;
    expect(guard.begin("  检查状态  ", [], "status")).toBeNull();

    // Different content immediately after first finished -> allowed
    const different = guard.begin("另一条消息", [], null);
    expect(different).not.toBeNull();
    expect(different!.clientMessageId).toBe("cmid-2");
    different!.finish(true);

    // Identical resend of "另一条消息" after dedup window -> allowed
    clock += 3_000;
    const later = guard.begin("另一条消息", [], null);
    expect(later).not.toBeNull();
    expect(later!.clientMessageId).toBe("cmid-3");
    later!.finish(true);
  });

  it("allows immediate retry after a failed send and clears window on reset()", () => {
    let clock = 50_000;
    let seq = 0;
    const guard = createMasterSendGuard({
      dedupWindowMs: 5_000,
      now: () => clock,
      generateId: () => `cmid-${++seq}`,
    });

    const failed = guard.begin("重试测试", ["a1"], null);
    expect(failed).not.toBeNull();
    failed!.finish(false);

    // Failed send must NOT lock out immediate retry
    const retry = guard.begin("重试测试", ["a1"], null);
    expect(retry).not.toBeNull();
    expect(retry!.clientMessageId).toBe("cmid-2");
    retry!.finish(true);

    // Blocked within window, then allowed after reset()
    clock += 500;
    expect(guard.begin("重试测试", ["a1"], null)).toBeNull();
    guard.reset();
    const afterReset = guard.begin("重试测试", ["a1"], null);
    expect(afterReset).not.toBeNull();
    afterReset!.finish(true);
  });
});
