import type { AgentProviderCapabilities, ProviderBinaryStatus } from "../types";
import type { ProviderCapabilityBadge, ProviderDescriptor } from "./types";

function formatSemverBadge(cleaned: string, fallback: string): string {
  const trimmed = cleaned.trim();
  if (!trimmed) return fallback.trim();
  return /^\d/.test(trimmed) ? `v${trimmed}` : trimmed;
}

function makeDefaultFallback(
  id: string,
  displayName: string,
  capabilities: AgentProviderCapabilities
): ProviderBinaryStatus {
  return {
    providerId: id,
    kind: id,
    displayName,
    installed: false,
    resolvedPath: null,
    version: null,
    capabilities,
    warning: null,
  };
}

const AGY_CAPABILITIES: AgentProviderCapabilities = {
  supportsAcp: true,
  supportsMcp: true,
  supportsSessionResume: true,
  supportsImages: true,
  supportsModelList: true,
  supportsPermissionModes: true,
};

const WORKER_CLI_CAPABILITIES: AgentProviderCapabilities = {
  supportsAcp: false,
  supportsMcp: true,
  supportsSessionResume: true,
  supportsImages: true,
  supportsModelList: true,
  supportsPermissionModes: true,
};

export const BUILTIN_PROVIDERS: readonly ProviderDescriptor[] = [
  {
    id: "agy",
    aliases: ["agy", "antigravity"],
    shortName: "Antigravity",
    defaultCapabilities: AGY_CAPABILITIES,
    badgeClassName: "bg-violet-500/15 text-violet-300 border-violet-400/25",
    activeButtonClassName:
      "bg-violet-500/22 text-violet-100 border-violet-400/40",
    selectedCardClassName:
      "bg-violet-500/[0.09] border-violet-400/45 shadow-[0_0_0_1px_rgba(167,139,250,0.2)]",
    selectedBadgeClassName: "bg-violet-500/22 text-violet-200",
    dotClassName: "bg-violet-400",
    formatVersion: (raw) =>
      raw ? formatSemverBadge(raw.replace(/^agy\s+/i, ""), raw) : "",
    getFallbackStatus: () =>
      makeDefaultFallback("agy", "Antigravity (agy)", AGY_CAPABILITIES),
  },
  {
    id: "codex",
    aliases: ["codex", "openai", "openai-codex"],
    shortName: "OpenAI Codex",
    defaultCapabilities: WORKER_CLI_CAPABILITIES,
    badgeClassName: "bg-emerald-500/15 text-emerald-300 border-emerald-400/25",
    activeButtonClassName:
      "bg-emerald-500/22 text-emerald-100 border-emerald-400/40",
    selectedCardClassName:
      "bg-emerald-500/[0.08] border-emerald-400/45 shadow-[0_0_0_1px_rgba(52,211,153,0.18)]",
    selectedBadgeClassName: "bg-emerald-500/20 text-emerald-200",
    dotClassName: "bg-emerald-400",
    formatVersion: (raw) =>
      raw ? formatSemverBadge(raw.replace(/^codex-cli\s+/i, ""), raw) : "",
    getFallbackStatus: () =>
      makeDefaultFallback(
        "codex",
        "OpenAI Codex (codex)",
        WORKER_CLI_CAPABILITIES
      ),
  },
  {
    id: "claude",
    aliases: ["claude", "cc", "claude-code"],
    shortName: "Claude Code",
    defaultCapabilities: WORKER_CLI_CAPABILITIES,
    badgeClassName: "bg-amber-500/15 text-amber-300 border-amber-400/25",
    activeButtonClassName: "bg-amber-500/22 text-amber-100 border-amber-400/40",
    selectedCardClassName:
      "bg-amber-500/[0.08] border-amber-400/45 shadow-[0_0_0_1px_rgba(251,191,36,0.18)]",
    selectedBadgeClassName: "bg-amber-500/20 text-amber-200",
    dotClassName: "bg-amber-400",
    formatVersion: (raw) =>
      raw
        ? formatSemverBadge(
            raw
              .replace(/\s*\([^)]*\)\s*/g, " ")
              .replace(/^claude\s+/i, ""),
            raw
          )
        : "",
    getFallbackStatus: () =>
      makeDefaultFallback(
        "claude",
        "Claude Code (claude)",
        WORKER_CLI_CAPABILITIES
      ),
  },
];

export const KNOWN_PROVIDERS = BUILTIN_PROVIDERS.map((p) => p.id);

const DESCRIPTOR_BY_ID = new Map<string, ProviderDescriptor>(
  BUILTIN_PROVIDERS.map((p) => [p.id, p])
);

const ALIAS_TO_ID = new Map<string, string>(
  BUILTIN_PROVIDERS.flatMap((p) =>
    p.aliases.map((alias) => [alias.toLowerCase(), p.id] as const)
  )
);

function createDynamicFallbackDescriptor(id: string): ProviderDescriptor {
  const normalized = id.trim().toLowerCase() || "agy";
  return {
    id: normalized,
    aliases: [normalized],
    shortName: normalized,
    defaultCapabilities: WORKER_CLI_CAPABILITIES,
    badgeClassName: "bg-slate-500/15 text-slate-300 border-slate-400/25",
    activeButtonClassName:
      "bg-indigo-500/22 text-indigo-100 border-indigo-400/40",
    selectedCardClassName:
      "bg-indigo-500/[0.08] border-indigo-400/45 shadow-[0_0_0_1px_rgba(129,140,248,0.18)]",
    selectedBadgeClassName: "bg-indigo-500/20 text-indigo-200",
    dotClassName: "bg-indigo-400",
    formatVersion: (raw) => (raw ? formatSemverBadge(raw, raw) : ""),
    getFallbackStatus: () =>
      makeDefaultFallback(normalized, normalized, WORKER_CLI_CAPABILITIES),
  };
}

export function normalizeProviderId(raw?: string | null): string {
  const v = (raw || "").trim().toLowerCase();
  if (!v) return "agy";
  return ALIAS_TO_ID.get(v) ?? v;
}

export function getProviderDescriptor(
  providerId?: string | null
): ProviderDescriptor {
  const id = normalizeProviderId(providerId);
  return DESCRIPTOR_BY_ID.get(id) ?? createDynamicFallbackDescriptor(id);
}

export function formatProviderShortName(
  displayName: string,
  providerId: string
): string {
  const descriptor = DESCRIPTOR_BY_ID.get(normalizeProviderId(providerId));
  if (descriptor) return descriptor.shortName;
  const cleaned = displayName.replace(/\s*\([^)]*\)\s*$/g, "").trim();
  return cleaned || providerId;
}

export function resolveProviderStatuses(
  detected: ProviderBinaryStatus[] = []
): ProviderBinaryStatus[] {
  if (detected.length === 0) {
    return BUILTIN_PROVIDERS.map((p) => p.getFallbackStatus());
  }
  return detected;
}

const CAPABILITY_BADGE_SPECS: readonly ProviderCapabilityBadge[] = [
  {
    key: "supportsAcp",
    label: "ACP",
    className: "bg-indigo-500/15 text-indigo-300",
  },
  {
    key: "supportsMcp",
    label: "MCP",
    className: "bg-sky-500/15 text-sky-300",
  },
  {
    key: "supportsSessionResume",
    label: "Resume",
    className: "bg-violet-500/15 text-violet-300",
  },
  {
    key: "supportsImages",
    label: "Images",
    className: "bg-emerald-500/15 text-emerald-300",
  },
];

export function getProviderCapabilityBadges(
  caps: AgentProviderCapabilities
): ProviderCapabilityBadge[] {
  return CAPABILITY_BADGE_SPECS.filter((spec) => Boolean(caps[spec.key]));
}

export function getProviderBadgeStyle(provider?: string | null): string {
  return getProviderDescriptor(provider).badgeClassName;
}

export function getProviderActiveButtonStyle(provider?: string | null): string {
  return getProviderDescriptor(provider).activeButtonClassName;
}
