import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { DEFAULT_SETTINGS } from "../store/appStore";
import { I18nProvider } from "../i18n";
import { ThemeProvider } from "../theme";
import { PreferencesTab } from "../components/settings/PreferencesTab";
import {
  TERMINAL_PRESETS,
  getProviderPathInputValue,
  isTerminalPresetActive,
  patchProviderPath,
} from "../components/settings/preferencesHelpers";
import type { AppSettings, ProviderBinaryStatus } from "../types";

describe("PreferencesTab helpers & rendering", () => {
  it("matches terminal presets case-insensitively including aliases and default fallback", () => {
    const terminalPreset = TERMINAL_PRESETS.find((p) => p.id === "terminal")!;
    const itermPreset = TERMINAL_PRESETS.find((p) => p.id === "iterm2")!;
    const ghosttyPreset = TERMINAL_PRESETS.find((p) => p.id === "ghostty")!;

    expect(isTerminalPresetActive(undefined, terminalPreset)).toBe(true);
    expect(isTerminalPresetActive("", terminalPreset)).toBe(true);
    expect(isTerminalPresetActive("Terminal.app", terminalPreset)).toBe(true);
    expect(isTerminalPresetActive("iTerm", itermPreset)).toBe(true);
    expect(isTerminalPresetActive("iTerm2", itermPreset)).toBe(true);
    expect(isTerminalPresetActive("ghostty", ghosttyPreset)).toBe(true);
    expect(isTerminalPresetActive("WezTerm", ghosttyPreset)).toBe(false);
  });

  it("reads and patches per-engine CLI paths while keeping legacy agyPath synced", () => {
    const base: AppSettings = {
      ...DEFAULT_SETTINGS,
      agyPath: "/Users/me/.local/bin/agy",
      providerPaths: {},
    };

    // Legacy agyPath is surfaced when providerPaths.agy is not explicitly set
    expect(getProviderPathInputValue(base, "agy")).toBe(
      "/Users/me/.local/bin/agy"
    );
    expect(getProviderPathInputValue(base, "codex")).toBe("");
    expect(getProviderPathInputValue(base, "claude")).toBe("");

    // Default bare "agy" shows empty so auto-detect placeholder displays cleanly
    expect(
      getProviderPathInputValue(
        { agyPath: "agy", providerPaths: {} },
        "agy"
      )
    ).toBe("");

    // Updating codex does not overwrite agyPath
    const withCodex = patchProviderPath(
      base,
      "codex",
      "/opt/homebrew/bin/codex"
    );
    expect(withCodex.providerPaths?.codex).toBe("/opt/homebrew/bin/codex");
    expect(withCodex.agyPath).toBe("/Users/me/.local/bin/agy");

    // Updating agy keeps both providerPaths.agy and agyPath in sync
    const withCustomAgy = patchProviderPath(withCodex, "agy", "/opt/bin/agy");
    expect(withCustomAgy.providerPaths?.agy).toBe("/opt/bin/agy");
    expect(withCustomAgy.agyPath).toBe("/opt/bin/agy");

    // Clearing agy allows empty input cleanly
    const clearedAgy = patchProviderPath(withCustomAgy, "agy", "");
    expect(getProviderPathInputValue(clearedAgy, "agy")).toBe("");
    expect(clearedAgy.agyPath).toBe("");
  });

  it("renders external terminal presets and all multi-engine CLI paths in PreferencesTab", () => {
    const form: AppSettings = {
      ...DEFAULT_SETTINGS,
      masterProvider: "claude",
      defaultWorkerProvider: "codex",
      terminalCommand: "Ghostty",
      providerPaths: {
        claude: "/Users/me/.local/bin/claude",
      },
    };
    const providers: ProviderBinaryStatus[] = [
      {
        providerId: "agy",
        kind: "agy",
        displayName: "Antigravity (agy)",
        installed: true,
        resolvedPath: "/Users/me/.local/bin/agy",
        version: "1.6.4",
        capabilities: {
          supportsAcp: true,
          supportsMcp: true,
          supportsSessionResume: true,
          supportsImages: true,
          supportsModelList: true,
          supportsPermissionModes: true,
        },
        warning: null,
      },
      {
        providerId: "codex",
        kind: "codex",
        displayName: "OpenAI Codex (codex)",
        installed: true,
        resolvedPath: "/opt/homebrew/bin/codex",
        version: "0.180.0",
        capabilities: {
          supportsAcp: false,
          supportsMcp: true,
          supportsSessionResume: true,
          supportsImages: true,
          supportsModelList: true,
          supportsPermissionModes: true,
        },
        warning: null,
      },
      {
        providerId: "claude",
        kind: "claude",
        displayName: "Claude Code (claude)",
        installed: true,
        resolvedPath: "/Users/me/.local/bin/claude",
        version: "2.1.331",
        capabilities: {
          supportsAcp: false,
          supportsMcp: true,
          supportsSessionResume: true,
          supportsImages: true,
          supportsModelList: true,
          supportsPermissionModes: true,
        },
        warning: null,
      },
    ];

    const html = renderToStaticMarkup(
      React.createElement(ThemeProvider, {
        children: React.createElement(I18nProvider, {
          initialLocale: "zh-CN",
          children: React.createElement(PreferencesTab, {
            form,
            providers,
            onPatchForm: () => {},
          }),
        }),
      })
    );

    // External terminal setting + presets
    expect(html).toContain("默认外置终端");
    expect(html).toContain("value=\"Ghostty\"");
    for (const preset of TERMINAL_PRESETS) {
      expect(html).toContain(`>${preset.label}<`);
    }

    // Multi-engine CLI paths (not hardcoded to agy only)
    expect(html).toContain("CLI 引擎可执行路径（可选覆写）");
    expect(html).toContain("Antigravity");
    expect(html).toContain("OpenAI Codex");
    expect(html).toContain("Claude Code");
    expect(html).toContain("自动检测：/opt/homebrew/bin/codex");
    expect(html).toContain("value=\"/Users/me/.local/bin/claude\"");
  });
});
