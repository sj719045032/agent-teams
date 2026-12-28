import React from "react";
import { Brain } from "lucide-react";

export interface NormalizedStepActivity {
  isThinking: boolean;
  text: string;
}

/**
 * Normalizes a task's live activity preview (`latestStepText` + `latestStepKind`).
 *
 * Backend persists structured `latestStepKind = "thinking" | "step"` with clean text,
 * and we also defensively strip any legacy baked-in `"💭 "` emoji prefix so monochrome
 * vector chrome is guaranteed everywhere across the UI.
 */
export function normalizeStepActivity(
  rawText?: string | null,
  stepKind?: string
): NormalizedStepActivity {
  const trimmed = (rawText ?? "").trim();
  const legacyPrefixMatch = trimmed.match(/^💭\s*(.*)$/s);
  if (legacyPrefixMatch) {
    return {
      isThinking: true,
      text: legacyPrefixMatch[1].trim(),
    };
  }
  return {
    isThinking: stepKind === "thinking",
    text: trimmed,
  };
}

interface StepActivityTextProps {
  text?: string | null;
  kind?: string;
  fallback?: string;
  className?: string;
  iconClassName?: string;
}

export const StepActivityText: React.FC<StepActivityTextProps> = React.memo(
  ({
    text,
    kind,
    fallback = "",
    className = "",
    iconClassName = "w-3.5 h-3.5 text-indigo-300/80 shrink-0",
  }) => {
    const normalized = normalizeStepActivity(text, kind);
    const displayText = normalized.text || fallback;
    if (!displayText && !normalized.isThinking) {
      return null;
    }

    return (
      <span
        className={`inline-flex items-center gap-1.5 min-w-0 max-w-full align-middle ${className}`}
        data-step-kind={normalized.isThinking ? "thinking" : "step"}
      >
        {normalized.isThinking && (
          <Brain
            className={iconClassName}
            aria-hidden="true"
            data-testid="thinking-step-icon"
          />
        )}
        <span className="truncate">{displayText}</span>
      </span>
    );
  }
);
