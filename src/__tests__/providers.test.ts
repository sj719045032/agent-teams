import { describe, expect, it } from "vitest";
import {
  KNOWN_PROVIDERS,
  buildEffortOptions,
  buildModelSelectOptions,
  composeModelEffort,
  formatProviderShortName,
  getDefaultModelLabelKey,
  getProviderCapabilityBadges,
  getProviderDescriptor,
  groupModelsByBase,
  normalizeProviderId,
  parseSelectedModelEffort,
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

  it("groups agy models into compact base families + reasoning effort tiers", () => {
    const agyModels = [
      { id: "gemini-4-hydrogen-low", label: "Gemini Hydrogen (Low)" },
      { id: "gemini-4-hydrogen-medium", label: "Gemini Hydrogen (Medium)" },
      { id: "gemini-4-hydrogen-high", label: "Gemini Hydrogen (High)" },
      { id: "gemini-4-hydrogen-xhigh", label: "Gemini Hydrogen (XHigh)" },
      { id: "gemini-pro-orchestrator", label: "Orchestrator (Carbon)" },
    ];
    const families = groupModelsByBase("agy", agyModels);
    expect(families).toHaveLength(2);
    expect(families[0].baseId).toBe("gemini-4-hydrogen");
    expect(families[0].baseLabel).toBe("Gemini Hydrogen");
    expect(families[0].efforts).toEqual(["low", "medium", "high", "xhigh"]);
    expect(families[1].efforts).toEqual([]);

    expect(
      parseSelectedModelEffort("agy", "gemini-4-hydrogen-high", families)
    ).toEqual({ baseId: "gemini-4-hydrogen", effort: "high" });
    expect(
      parseSelectedModelEffort("agy", "@high", families)
    ).toEqual({ baseId: "", effort: "high" });
    expect(
      composeModelEffort("agy", "", "high", families)
    ).toBe("@high");
    expect(
      composeModelEffort("agy", "gemini-4-hydrogen", "xhigh", families)
    ).toBe("gemini-4-hydrogen-xhigh");
    expect(
      composeModelEffort("agy", "gemini-4-hydrogen", "max", families)
    ).toBe("gemini-4-hydrogen-xhigh");
    expect(
      composeModelEffort("agy", "gemini-pro-orchestrator", "high", families)
    ).toBe("gemini-pro-orchestrator@high");
    expect(
      buildEffortOptions("agy", "", families, "默认").map((o) => o.value)
    ).toEqual(["", "low", "medium", "high", "xhigh", "max"]);
    expect(
      buildEffortOptions("agy", "gemini-4-hydrogen", families, "默认").map(
        (o) => o.value
      )
    ).toEqual(["low", "medium", "high", "xhigh"]);
    expect(
      buildEffortOptions("agy", "gemini-pro-orchestrator", families, "默认").map(
        (o) => o.value
      )
    ).toEqual(["", "low", "medium", "high", "xhigh", "max"]);
  });

  it("encodes and decodes model@effort for codex and claude", () => {
    const codexModels = [{ id: "gpt-6-luna", label: "GPT-6 Luna" }];
    const families = groupModelsByBase("codex", codexModels);
    expect(
      parseSelectedModelEffort("codex", "gpt-6-luna@high", families)
    ).toEqual({ baseId: "gpt-6-luna", effort: "high" });
    expect(
      composeModelEffort("codex", "gpt-6-luna", "xhigh", families)
    ).toBe("gpt-6-luna@xhigh");
    expect(composeModelEffort("claude", "", "high", [])).toBe("@high");
    expect(composeModelEffort("claude", "sonnet", "", [])).toBe("sonnet");
  });

  it("resolves distinct default model label keys for agy Master vs Worker and other CLIs", () => {
    expect(getDefaultModelLabelKey("master", "agy")).toBe(
      "settings.models.masterDefaultAgy"
    );
    expect(getDefaultModelLabelKey("master", "Antigravity")).toBe(
      "settings.models.masterDefaultAgy"
    );
    expect(getDefaultModelLabelKey("master", "claude")).toBe(
      "settings.models.masterDefault"
    );
    expect(getDefaultModelLabelKey("master", "codex")).toBe(
      "settings.models.masterDefault"
    );
    expect(getDefaultModelLabelKey("worker", "agy")).toBe(
      "settings.models.workerDefaultAgy"
    );
    expect(getDefaultModelLabelKey("worker", "claude")).toBe(
      "settings.models.workerDefault"
    );
    expect(getDefaultModelLabelKey("worker", "codex")).toBe(
      "settings.models.workerDefault"
    );
  });
});
