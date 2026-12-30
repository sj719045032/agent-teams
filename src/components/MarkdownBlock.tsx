import React, { useMemo } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkCjkFriendly from "remark-cjk-friendly";
import { remarkAsciiAutolink } from "../lib/remarkAsciiAutolink";
import {
  STREAMING_BLOCK_SPLIT_MIN_CHARS,
  createInlineMentionsRemarkPlugin,
  isTrivialPlainText,
  remarkSoftBreaks,
  splitStreamingMarkdownBlocks,
} from "../lib/markdownBlocks";
import {
  isLocalFileHref,
  safeMarkdownUrlTransform,
  type MarkdownDensity,
  type MarkdownInlineMentionConfig,
  type MarkdownTone,
} from "./markdown/markdownUrlHelpers";
import { getCachedMarkdownComponents } from "./markdown/markdownComponents";

export {
  isLocalFileHref,
  safeMarkdownUrlTransform,
  type MarkdownDensity,
  type MarkdownInlineMentionConfig,
  type MarkdownTone,
};

interface MarkdownBlockProps {
  content: string;
  className?: string;
  isStreaming?: boolean;
  /** Visual density: `"default"` for full prose, `"compact"` for popovers/banners/prompts, `"quote"` for inline previews. */
  density?: MarkdownDensity;
  /** Color tone: `"default"` for standard cards, `"inherit"` to follow container foreground, `"user-bubble"` for Master user bubbles. */
  tone?: MarkdownTone;
  /** Optional base directory used to resolve relative local file links inside Markdown. */
  baseDir?: string;
  /** Preserve single newlines as `<br />` (useful for user-typed chat messages & task prompts). */
  preserveLineBreaks?: boolean;
  /** Render links as non-interactive spans (required when nested inside `<button>`). */
  disableLinks?: boolean;
  /** Render root and paragraph wrappers as `<span>` (useful inside buttons or inline headers). */
  inline?: boolean;
  /** Optional inline `@mention` chip resolver operating on mdast text nodes (skips code & links). */
  inlineMentions?: MarkdownInlineMentionConfig;
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const REMARK_PLUGINS_DEFAULT: any[] = [
  remarkGfm,
  remarkAsciiAutolink,
  remarkCjkFriendly,
];
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const REMARK_PLUGINS_BREAKS: any[] = [
  remarkGfm,
  remarkAsciiAutolink,
  remarkCjkFriendly,
  remarkSoftBreaks,
];

const MarkdownSegment: React.FC<{
  content: string;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  remarkPlugins: any[];
  components: Components;
}> = React.memo(({ content, remarkPlugins, components }) => (
  <div>
    <ReactMarkdown
      remarkPlugins={remarkPlugins}
      urlTransform={safeMarkdownUrlTransform}
      components={components}
    >
      {content}
    </ReactMarkdown>
  </div>
));

export const MarkdownBlock: React.FC<MarkdownBlockProps> = React.memo(
  ({
    content,
    className = "",
    isStreaming = false,
    density = "default",
    tone = "default",
    baseDir,
    preserveLineBreaks = false,
    disableLinks = false,
    inline = false,
    inlineMentions,
  }) => {
    const mentionHandle = useMemo(() => {
      if (!inlineMentions) return null;
      return createInlineMentionsRemarkPlugin({
        context: inlineMentions.context,
        relatedTaskIds: inlineMentions.relatedTaskIds,
        headerMentions: inlineMentions.headerMentions,
      });
    }, [
      inlineMentions?.context,
      inlineMentions?.relatedTaskIds,
      inlineMentions?.headerMentions,
    ]);

    const remarkPlugins = useMemo(() => {
      const base = preserveLineBreaks
        ? REMARK_PLUGINS_BREAKS
        : REMARK_PLUGINS_DEFAULT;
      if (!mentionHandle) return base;
      return [...base, mentionHandle.plugin];
    }, [preserveLineBreaks, mentionHandle]);

    const baseComponents = useMemo(
      () =>
        getCachedMarkdownComponents({
          density,
          tone,
          isStreaming,
          baseDir,
          disableLinks,
          inline,
        }),
      [density, tone, isStreaming, baseDir, disableLinks, inline]
    );

    const components = useMemo<Components>(() => {
      if (!mentionHandle || !inlineMentions) return baseComponents;
      const renderMention = inlineMentions.renderMention;
      return {
        ...baseComponents,
        span: (props) => {
          const rawIdx = (props as Record<string, unknown>)[
            "data-baton-mention-idx"
          ];
          if (typeof rawIdx === "string") {
            const idx = Number(rawIdx);
            const mention = Number.isFinite(idx)
              ? mentionHandle.getMention(idx)
              : undefined;
            if (mention) {
              return (
                <span className="inline-flex align-middle mx-0.5">
                  {renderMention(mention, `${mention.kind}:${mention.id}-${idx}`)}
                </span>
              );
            }
          }
          const { children, ...rest } = props;
          return <span {...rest}>{children}</span>;
        },
      };
    }, [baseComponents, mentionHandle, inlineMentions?.renderMention]);

    const rootClass = useMemo(() => {
      if (density === "quote") {
        return `break-words ${className}`.trim();
      }
      const sizeLeading =
        density === "compact"
          ? "text-[12px] leading-[1.6]"
          : "text-[13.5px] leading-[1.7]";
      const fg = tone === "default" ? "text-slate-200" : "text-inherit";
      return `${sizeLeading} ${fg} break-words ${className}`.trim();
    }, [density, tone, className]);

    const usePlainFastPath = !inlineMentions && isTrivialPlainText(content);

    const streamingBlocks = useMemo(() => {
      if (
        usePlainFastPath ||
        !isStreaming ||
        density === "quote" ||
        inlineMentions ||
        content.length < STREAMING_BLOCK_SPLIT_MIN_CHARS
      ) {
        return null;
      }
      const blocks = splitStreamingMarkdownBlocks(content);
      return blocks.length > 1 ? blocks : null;
    }, [usePlainFastPath, isStreaming, density, inlineMentions, content]);

    if (usePlainFastPath) {
      if (inline) {
        return <span className={rootClass}>{content}</span>;
      }
      return <div className={rootClass}>{content}</div>;
    }

    if (streamingBlocks) {
      const segmentGap = density === "compact" ? "space-y-1.5" : "space-y-2";
      return (
        <div className={`${rootClass} ${segmentGap}`.trim()}>
          {streamingBlocks.map((block, idx) => (
            <MarkdownSegment
              key={idx}
              content={block}
              remarkPlugins={remarkPlugins}
              components={components}
            />
          ))}
        </div>
      );
    }

    if (inline) {
      return (
        <span className={rootClass}>
          <ReactMarkdown
            remarkPlugins={remarkPlugins}
            urlTransform={safeMarkdownUrlTransform}
            components={components}
          >
            {content}
          </ReactMarkdown>
        </span>
      );
    }

    return (
      <div className={rootClass}>
        <ReactMarkdown
          remarkPlugins={remarkPlugins}
          urlTransform={safeMarkdownUrlTransform}
          components={components}
        >
          {content}
        </ReactMarkdown>
      </div>
    );
  }
);
