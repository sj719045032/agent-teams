import type { AgentProviderCapabilities, ProviderBinaryStatus } from "../types";

export interface ProviderCapabilityBadge {
  key: keyof AgentProviderCapabilities & string;
  label: string;
  className: string;
}

export interface ProviderDescriptor {
  id: string;
  aliases: readonly string[];
  shortName: string;
  defaultCapabilities: AgentProviderCapabilities;
  badgeClassName: string;
  activeButtonClassName: string;
  selectedCardClassName: string;
  selectedBadgeClassName: string;
  dotClassName: string;
  formatVersion: (raw?: string | null) => string;
  getFallbackStatus: () => ProviderBinaryStatus;
}
