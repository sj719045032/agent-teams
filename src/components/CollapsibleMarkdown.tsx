import React, { useMemo, useState } from "react";
import { ChevronDown, ChevronUp } from "lucide-react";
import { useI18n } from "../i18n";
import { buildCollapsedMarkdownPreview } from "../lib/markdownBlocks";
import {
  MarkdownBlock,
  type MarkdownDensity,
  type MarkdownInlineMentionConfig,
  type MarkdownTone,
} from "./MarkdownBlock";

interface CollapsibleMarkdownProps {
  content: string;
  className?: string;
  density?: MarkdownDensity;
  tone?: MarkdownTone;
  baseDir?: string;
  preserveLineBreaks?: boolean;
  inlineMentions?: MarkdownInlineMentionConfig;
  maxChars?: number;
  maxLines?: number;
  previewChars?: number;
  previewLines?: number;
}

/**
 * Renders Markdown content with automatic folding for long prompts/messages.
 * While collapsed, only the fence-safe head preview slice is passed to
 * `MarkdownBlock`, avoiding upfront AST parsing of multi-kilobyte instructions.
 */
export const CollapsibleMarkdown: React.FC<CollapsibleMarkdownProps> =
  React.memo(
    ({
      content,
      className = "",
      density = "default",
      tone = "default",
      baseDir,
      preserveLineBreaks = false,
      inlineMentions,
      maxChars,
      maxLines,
      previewChars,
      previewLines,
    }) => {
      const { t } = useI18n();
      const [expanded, setExpanded] = useState(false);

      const collapsed = useMemo(
        () =>
          buildCollapsedMarkdownPreview(content, {
            maxChars,
            maxLines,
            previewChars,
            previewLines,
          }),
        [content, maxChars, maxLines, previewChars, previewLines]
      );

      if (!collapsed.isCollapsible) {
        return (
          <MarkdownBlock
            content={content}
            className={className}
            density={density}
            tone={tone}
            baseDir={baseDir}
            preserveLineBreaks={preserveLineBreaks}
            inlineMentions={inlineMentions}
          />
        );
      }

      const displayContent = expanded ? content : collapsed.preview;
      const isUserBubble = tone === "user-bubble";

      return (
        <div data-collapsed={expanded ? "false" : "true"}>
          <MarkdownBlock
            content={displayContent}
            className={className}
            density={density}
            tone={tone}
            baseDir={baseDir}
            preserveLineBreaks={preserveLineBreaks}
            inlineMentions={inlineMentions}
          />
          <button
            type="button"
            data-testid="collapsible-markdown-toggle"
            onClick={() => setExpanded((prev) => !prev)}
            className={`mt-2 inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
              isUserBubble
                ? "user-skill-badge hover:opacity-90"
                : "bg-indigo-500/12 hover:bg-indigo-500/22 text-indigo-200 border border-indigo-400/25"
            }`}
          >
            {expanded ? (
              <>
                <ChevronUp className="w-3 h-3 shrink-0" />
                <span>{t("common.actions.collapseContent")}</span>
              </>
            ) : (
              <>
                <ChevronDown className="w-3 h-3 shrink-0" />
                <span>
                  {t("common.actions.expandFullContent", {
                    lines: collapsed.totalLines,
                  })}
                </span>
              </>
            )}
          </button>
        </div>
      );
    }
  );
