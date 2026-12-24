import React from "react";
import {
  KNOWN_PROVIDERS,
  getProviderActiveButtonStyle,
  getProviderBadgeStyle,
  normalizeProviderId,
} from "../providers";

export {
  KNOWN_PROVIDERS,
  getProviderActiveButtonStyle,
  getProviderBadgeStyle,
  normalizeProviderId,
};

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
