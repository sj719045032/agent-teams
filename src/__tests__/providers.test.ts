import { describe, expect, it } from "vitest";
import {
  KNOWN_PROVIDERS,
  buildModelSelectOptions,
  formatProviderShortName,
  getProviderCapabilityBadges,
  getProviderDescriptor,
  normalizeProviderId,
  resolveProviderStatuses,
} from "../providers";

describe("Frontend Provider Registry Abstraction", () => {
  it("normalizes aliases and preserves unknown custom provider ids", () => {
    expect(normalizeProviderId("agy")).toBe("agy");
    expect(normalizeProviderId("Antigravity")).toBe("agy");
    expect(normalizeProviderId("openai-codex")).toBe("codex");
    expect(normalizeProviderId("cc")).toBe("claude");
    expect(normalizeProviderId("claude-code")).toBe("claude");
    expect(normalizeProviderId("")).toBe("agy");
    expect(normalizeProviderId("gemini-cli")).toBe("gemini-cli");
  });

  it("formats provider versions compactly per provider", () => {
    expect(getProviderDescriptor("agy").formatVersion("1.6.4")).toBe("v1.6.4");
    expect(
      getProviderDescriptor("codex").formatVersion("codex-cli 0.180.0")
    ).toBe("v0.180.0");
    expect(
      getProviderDescriptor("claude").formatVersion("2.1.331 (Claude Code)")
    ).toBe("v2.1.331");
  });

  it("resolves fallback provider statuses and capability badges", () => {
    const fallbacks = resolveProviderStatuses([]);
    expect(fallbacks.map((p) => p.providerId)).toEqual(KNOWN_PROVIDERS);
    expect(
      getProviderCapabilityBadges(fallbacks[0].capabilities).map((b) => b.label)
    ).toEqual(["ACP", "MCP", "Resume", "Images"]);
    expect(
      getProviderCapabilityBadges(fallbacks[2].capabilities).map((b) => b.label)
    ).toEqual(["MCP", "Resume", "Images"]);
    expect(formatProviderShortName("Claude Code (claude)", "claude")).toBe(
      "Claude Code"
    );
  });

  it("builds model select options and preserves custom model IDs", () => {
    const opts = buildModelSelectOptions(
      [{ id: "gpt-6.2-astra", label: "gpt-6.2-astra (Codex 配置默认)" }],
      "my-custom-model-v2",
      "跟随引擎默认配置"
    );
    expect(opts.map((o) => o.value)).toEqual([
      "",
      "gpt-6.2-astra",
      "my-custom-model-v2",
    ]);
  });
});
