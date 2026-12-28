import type { AppSettings } from "../../types";

export interface TerminalPreset {
  id: string;
  label: string;
  value: string;
  aliases: readonly string[];
}

export const TERMINAL_PRESETS: readonly TerminalPreset[] = [
  {
    id: "terminal",
    label: "Terminal",
    value: "Terminal",
    aliases: ["terminal", "terminal.app"],
  },
  {
    id: "iterm2",
    label: "iTerm2",
    value: "iTerm2",
    aliases: ["iterm", "iterm2", "iterm.app", "iterm2.app"],
  },
  {
    id: "warp",
    label: "Warp",
    value: "Warp",
    aliases: ["warp", "warp.app"],
  },
  {
    id: "ghostty",
    label: "Ghostty",
    value: "Ghostty",
    aliases: ["ghostty", "ghostty.app"],
  },
  {
    id: "alacritty",
    label: "Alacritty",
    value: "Alacritty",
    aliases: ["alacritty", "alacritty.app"],
  },
  {
    id: "kitty",
    label: "Kitty",
    value: "Kitty",
    aliases: ["kitty", "kitty.app"],
  },
];

export function isTerminalPresetActive(
  currentValue: string | undefined,
  preset: TerminalPreset
): boolean {
  const normalized = (currentValue || "Terminal")
    .trim()
    .replace(/^['"]|['"]$/g, "")
    .toLowerCase();
  return preset.aliases.includes(normalized);
}

export function getProviderPathInputValue(
  settings: Pick<AppSettings, "agyPath" | "providerPaths">,
  providerId: string
): string {
  const paths = settings.providerPaths;
  if (paths && Object.prototype.hasOwnProperty.call(paths, providerId)) {
    return paths[providerId] ?? "";
  }
  if (providerId === "agy") {
    const legacy = (settings.agyPath || "").trim();
    if (legacy && legacy !== "agy") {
      return settings.agyPath;
    }
  }
  return "";
}

export function patchProviderPath(
  prev: AppSettings,
  providerId: string,
  nextValue: string
): AppSettings {
  const nextPaths: Record<string, string> = {
    ...(prev.providerPaths ?? {}),
    [providerId]: nextValue,
  };
  return {
    ...prev,
    providerPaths: nextPaths,
    ...(providerId === "agy" ? { agyPath: nextValue } : {}),
  };
}
