import React from "react";

export const KNOWN_PROVIDERS = ["agy", "codex", "claude"] as const;

export function normalizeProviderId(raw?: string | null): string {
  const v = (raw || "").trim().toLowerCase();
  if (v === "codex" || v === "openai" || v === "openai-codex") return "codex";
  if (v === "claude" || v === "cc" || v === "claude-code") return "claude";
  return "agy";
}

export function getProviderBadgeStyle(provider?: string | null): string {
  const id = normalizeProviderId(provider);
  if (id === "codex") {
    return "bg-emerald-500/15 text-emerald-300 border-emerald-400/25";
  }
  if (id === "claude") {
    return "bg-amber-500/15 text-amber-300 border-amber-400/25";
  }
  return "bg-violet-500/15 text-violet-300 border-violet-400/25";
}

export function getProviderActiveButtonStyle(provider?: string | null): string {
  const id = normalizeProviderId(provider);
  if (id === "codex") {
    return "bg-emerald-500/22 text-emerald-100 border-emerald-400/40";
  }
  if (id === "claude") {
    return "bg-amber-500/22 text-amber-100 border-amber-400/40";
  }
  return "bg-violet-500/22 text-violet-100 border-violet-400/40";
}

interface ProviderBadgeProps {
  provider?: string | null;
  className?: string;
}

export const ProviderBadge: React.FC<ProviderBadgeProps> = React.memo(
  ({ provider, className = "" }) => {
    const id = normalizeProviderId(provider);
    return (
      <span
        title={`Worker CLI: ${id}`}
        className={`inline-flex items-center px-1.5 py-0.2 rounded border text-[10px] font-mono font-medium uppercase tracking-tight shrink-0 ${getProviderBadgeStyle(
          id
        )} ${className}`}
      >
        {id}
      </span>
    );
  }
);
