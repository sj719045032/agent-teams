import { describe, expect, it } from "vitest";
import { BoundedDataUrlLruCache } from "../components/AttachmentStrip";

describe("BoundedDataUrlLruCache", () => {
  it("evicts least-recently-used entries when exceeding entry cap", () => {
    const cache = new BoundedDataUrlLruCache(2, 1024);
    cache.set("a", "111");
    cache.set("b", "222");
    // Touch "a" so "b" becomes least recently used
    expect(cache.get("a")).toBe("111");

    cache.set("c", "333");
    expect(cache.size).toBe(2);
    expect(cache.has("a")).toBe(true);
    expect(cache.has("b")).toBe(false);
    expect(cache.has("c")).toBe(true);
  });

  it("enforces UTF-16 byte budget and skips caching oversized items", () => {
    // 20 bytes budget = 10 UTF-16 chars max
    const cache = new BoundedDataUrlLruCache(10, 20);
    cache.set("a", "123456"); // 12 bytes
    cache.set("b", "1234"); // 8 bytes -> total 20 bytes
    expect(cache.size).toBe(2);
    expect(cache.byteSize).toBe(20);

    // Adding 10 bytes evicts "a" (12 bytes), keeping "b" (8) + "c" (10) = 18 bytes
    cache.set("c", "12345");
    expect(cache.has("a")).toBe(false);
    expect(cache.has("b")).toBe(true);
    expect(cache.has("c")).toBe(true);
    expect(cache.byteSize).toBe(18);

    // Single item larger than maxBytes (22 > 20) is ignored without evicting existing entries
    cache.set("huge", "12345678901");
    expect(cache.has("huge")).toBe(false);
    expect(cache.size).toBe(2);
  });
});
