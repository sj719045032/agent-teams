export const MAX_DATA_URL_CACHE_ENTRIES = 64;
export const MAX_DATA_URL_CACHE_BYTES = 32 * 1024 * 1024; // 32 MB

/** Bounded LRU cache enforcing both entry count and UTF-16 byte budget limits. */
export class BoundedDataUrlLruCache {
  private map = new Map<string, { value: string; bytes: number }>();
  private totalBytes = 0;
  private readonly maxEntries: number;
  private readonly maxBytes: number;

  constructor(
    maxEntries = MAX_DATA_URL_CACHE_ENTRIES,
    maxBytes = MAX_DATA_URL_CACHE_BYTES
  ) {
    this.maxEntries = Math.max(1, maxEntries);
    this.maxBytes = Math.max(1, maxBytes);
  }

  get(key: string): string | undefined {
    const entry = this.map.get(key);
    if (!entry) return undefined;
    // Refresh recency
    this.map.delete(key);
    this.map.set(key, entry);
    return entry.value;
  }

  has(key: string): boolean {
    return this.map.has(key);
  }

  set(key: string, value: string): void {
    const bytes = value.length * 2;
    const existing = this.map.get(key);
    if (existing) {
      this.totalBytes -= existing.bytes;
      this.map.delete(key);
    }
    if (bytes > this.maxBytes) {
      return;
    }
    this.map.set(key, { value, bytes });
    this.totalBytes += bytes;
    while (
      this.map.size > this.maxEntries ||
      this.totalBytes > this.maxBytes
    ) {
      const oldestKey = this.map.keys().next().value;
      if (oldestKey === undefined) break;
      const oldest = this.map.get(oldestKey);
      this.map.delete(oldestKey);
      if (oldest) {
        this.totalBytes -= oldest.bytes;
      }
    }
  }

  get size(): number {
    return this.map.size;
  }

  get byteSize(): number {
    return this.totalBytes;
  }

  clear(): void {
    this.map.clear();
    this.totalBytes = 0;
  }
}
