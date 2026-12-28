import {
  reconcileMentionsWithRelatedIds,
  tokenizeUserMessageBody,
  type ComposerMention,
  type MentionLookupContext,
} from "../components/composer/mentionHelpers";

export const STREAMING_BLOCK_SPLIT_MIN_CHARS = 400;
export const LONG_PROMPT_CHAR_THRESHOLD = 720;
export const LONG_PROMPT_LINE_THRESHOLD = 14;
export const LONG_PROMPT_PREVIEW_CHARS = 540;
export const LONG_PROMPT_PREVIEW_LINES = 10;

const FENCE_OPEN_RE = /^[ ]{0,3}(`{3,}|~{3,})/;
const REF_LINK_DEF_RE = /^[ ]{0,3}\[[^\]]+\]:[ \t]*\S/m;
const TRIVIAL_MD_SYNTAX_RE = /[\r\n*_`#[\]<>~|\\&]/;
const TRIVIAL_URL_OR_LIST_RE =
  /(?:https?:\/\/|www\.|^[ \t]*[-+][ \t]|^[ \t]*\d+[.)][ \t])/i;

interface FenceState {
  char: "`" | "~";
  length: number;
}

function updateFenceState(
  line: string,
  current: FenceState | null
): FenceState | null {
  if (!current) {
    const match = line.match(FENCE_OPEN_RE);
    if (!match) return null;
    const seq = match[1];
    const ch = seq[0] as "`" | "~";
    // CommonMark: backtick info strings cannot contain backticks
    if (ch === "`" && line.slice(match[0].length).includes("`")) {
      return null;
    }
    return { char: ch, length: seq.length };
  }
  const closeRe =
    current.char === "`"
      ? new RegExp(`^[ ]{0,3}\`{${current.length},}[ \\t]*$`)
      : new RegExp(`^[ ]{0,3}~{${current.length},}[ \\t]*$`);
  if (closeRe.test(line)) {
    return null;
  }
  return current;
}

/**
 * Returns true only for single-line text guaranteed to contain zero Markdown
 * formatting, autolinks, HTML entities, or list/quote markers.
 */
export function isTrivialPlainText(content: string): boolean {
  if (!content) return true;
  if (TRIVIAL_MD_SYNTAX_RE.test(content)) return false;
  if (TRIVIAL_URL_OR_LIST_RE.test(content)) return false;
  return true;
}

/**
 * Splits a streaming Markdown document into stable top-level blocks so finalized
 * prefix blocks stay byte-for-byte immutable across incoming chunks and can be
 * skipped by React.memo, reducing streaming parse cost from O(N^2) to O(N).
 *
 * Respects fenced code blocks (``` / ~~~), blockquote continuations, indented
 * multi-paragraph list continuations, and reference-style link definitions.
 */
export function splitStreamingMarkdownBlocks(content: string): string[] {
  if (
    content.length < STREAMING_BLOCK_SPLIT_MIN_CHARS ||
    REF_LINK_DEF_RE.test(content)
  ) {
    return [content];
  }

  const lines = content.split("\n");
  const blocks: string[] = [];
  let currentLines: string[] = [];
  let fence: FenceState | null = null;
  let lastNonBlankLine = "";

  // Precompute next non-blank line index for O(n) lookahead
  const nextNonBlankIdx = new Int32Array(lines.length);
  let nextIdx = -1;
  for (let i = lines.length - 1; i >= 0; i--) {
    nextNonBlankIdx[i] = nextIdx;
    if (lines[i].trim().length > 0) {
      nextIdx = i;
    }
  }

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const trimmed = line.trim();

    if (fence) {
      currentLines.push(line);
      fence = updateFenceState(line, fence);
      if (trimmed.length > 0) {
        lastNonBlankLine = line;
      }
      continue;
    }

    if (trimmed.length === 0) {
      const lookahead = nextNonBlankIdx[i];
      // Only finalize a prefix block when non-blank content follows after the blank line
      if (currentLines.length > 0 && lookahead !== -1) {
        const nextLine = lines[lookahead];
        const isIndentedContinuation = /^(?: {2,}|\t)/.test(nextLine);
        const isBlockquoteContinuation =
          /^[ ]{0,3}>/.test(lastNonBlankLine) && /^[ ]{0,3}>/.test(nextLine);

        if (!isIndentedContinuation && !isBlockquoteContinuation) {
          // Consume consecutive blank lines as separator between finalized block and next block
          const blockText = currentLines.join("\n").trimEnd();
          if (blockText.length > 0) {
            blocks.push(blockText);
          }
          currentLines = [];
          lastNonBlankLine = "";
          // Skip additional consecutive blank lines cleanly
          while (i + 1 < lookahead) {
            i++;
          }
          continue;
        }
      }
      currentLines.push(line);
      continue;
    }

    fence = updateFenceState(line, fence);
    currentLines.push(line);
    lastNonBlankLine = line;
  }

  const tail = currentLines.join("\n").trimEnd();
  if (tail.length > 0) {
    blocks.push(tail);
  }

  return blocks.length > 0 ? blocks : [content];
}

export interface CollapsedMarkdownPreview {
  isCollapsible: boolean;
  preview: string;
  totalLines: number;
}

/**
 * Builds a fence-safe collapsed Markdown preview for long prompts/messages so
 * collapsed bubbles only parse the visible head slice instead of the full text.
 */
export function buildCollapsedMarkdownPreview(
  content: string,
  options?: {
    maxChars?: number;
    maxLines?: number;
    previewChars?: number;
    previewLines?: number;
  }
): CollapsedMarkdownPreview {
  const maxChars = options?.maxChars ?? LONG_PROMPT_CHAR_THRESHOLD;
  const maxLines = options?.maxLines ?? LONG_PROMPT_LINE_THRESHOLD;
  const previewChars = options?.previewChars ?? LONG_PROMPT_PREVIEW_CHARS;
  const previewLines = options?.previewLines ?? LONG_PROMPT_PREVIEW_LINES;

  const lines = content.split("\n");
  const totalLines = lines.length;

  if (content.length <= maxChars && totalLines <= maxLines) {
    return {
      isCollapsible: false,
      preview: content,
      totalLines,
    };
  }

  const taken: string[] = [];
  let charCount = 0;
  let fence: FenceState | null = null;

  for (let i = 0; i < lines.length && taken.length < previewLines; i++) {
    const line = lines[i];
    const nextCharCount = charCount + (taken.length > 0 ? 1 : 0) + line.length;

    if (nextCharCount > previewChars) {
      const remaining = Math.max(0, previewChars - charCount - (taken.length > 0 ? 1 : 0));
      if (taken.length === 0 || remaining >= 40) {
        const clipped = line.slice(0, Math.max(remaining, 80)).trimEnd();
        taken.push(`${clipped}…`);
        fence = updateFenceState(line, fence);
      }
      break;
    }

    taken.push(line);
    charCount = nextCharCount;
    fence = updateFenceState(line, fence);
  }

  let preview = taken.join("\n").trimEnd();
  // Close any unclosed code fence so the collapsed preview renders cleanly
  if (fence) {
    preview = `${preview}\n${fence.char.repeat(fence.length)}`;
  }

  return {
    isCollapsible: true,
    preview,
    totalLines,
  };
}

interface MdastNode {
  type: string;
  value?: string;
  children?: MdastNode[];
  data?: {
    hName?: string;
    hProperties?: Record<string, string>;
  };
}

const SKIP_TEXT_TRANSFORM_PARENTS = new Set([
  "code",
  "inlineCode",
  "html",
  "definition",
]);

const SKIP_MENTION_PARENTS = new Set([
  "code",
  "inlineCode",
  "html",
  "link",
  "linkReference",
  "definition",
]);

/**
 * Minimal, dependency-free remark plugin that turns single newlines inside
 * mdast `text` nodes into `<br />` (`{ type: "break" }`) nodes while keeping
 * code blocks, inline code, tables, and lists intact.
 */
export function remarkSoftBreaks() {
  return (tree: MdastNode) => {
    const visit = (node: MdastNode) => {
      if (!node.children || SKIP_TEXT_TRANSFORM_PARENTS.has(node.type)) {
        return;
      }
      const nextChildren: MdastNode[] = [];
      let changed = false;

      for (const child of node.children) {
        if (child.type === "text" && child.value && child.value.includes("\n")) {
          const parts = child.value.split(/\r?\n/);
          for (let i = 0; i < parts.length; i++) {
            if (parts[i].length > 0) {
              nextChildren.push({ type: "text", value: parts[i] });
            }
            if (i < parts.length - 1) {
              nextChildren.push({ type: "break" });
            }
          }
          changed = true;
        } else {
          visit(child);
          nextChildren.push(child);
        }
      }

      if (changed) {
        node.children = nextChildren;
      }
    };

    visit(tree);
  };
}

export interface InlineMentionPluginOptions {
  context: MentionLookupContext;
  relatedTaskIds?: string[];
  headerMentions?: ComposerMention[];
}

export interface InlineMentionPluginHandle {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  plugin: () => (tree: any) => void;
  getMention: (index: number) => ComposerMention | undefined;
}

/**
 * Remark plugin that resolves inline `@project` / `任务「...」` / `小队「...」`
 * references inside Markdown text nodes (automatically skipping fenced code,
 * inline code, and links) and reconciles them with persisted `relatedTaskIds`.
 */
export function createInlineMentionsRemarkPlugin(
  options: InlineMentionPluginOptions
): InlineMentionPluginHandle {
  let resolvedMentions: ComposerMention[] = [];

  const remainingRelatedIds = (() => {
    const related = options.relatedTaskIds ?? [];
    if (related.length === 0) return [];
    const headerIds = new Set(
      (options.headerMentions ?? []).map((m) =>
        m.kind === "team" ? `team:${m.id}` : m.id
      )
    );
    return related.filter((id) => !headerIds.has(id));
  })();

  const plugin = () => (tree: MdastNode) => {
    const collected: ComposerMention[] = [];

    const visit = (node: MdastNode) => {
      if (!node.children || SKIP_MENTION_PARENTS.has(node.type)) {
        return;
      }
      const nextChildren: MdastNode[] = [];
      let changed = false;

      for (const child of node.children) {
        if (child.type === "text" && child.value) {
          const segments = tokenizeUserMessageBody(child.value, options.context);
          if (segments.some((s) => s.kind === "mention")) {
            changed = true;
            for (const seg of segments) {
              if (seg.kind === "text") {
                if (seg.text.length > 0) {
                  nextChildren.push({ type: "text", value: seg.text });
                }
              } else {
                const idx = collected.length;
                collected.push(seg.mention);
                nextChildren.push({
                  type: "batonMention",
                  data: {
                    hName: "span",
                    hProperties: {
                      "data-baton-mention-idx": String(idx),
                    },
                  },
                });
              }
            }
          } else {
            nextChildren.push(child);
          }
        } else {
          visit(child);
          nextChildren.push(child);
        }
      }

      if (changed) {
        node.children = nextChildren;
      }
    };

    visit(tree);

    resolvedMentions =
      collected.length > 0 && remainingRelatedIds.length > 0
        ? reconcileMentionsWithRelatedIds(
            collected,
            remainingRelatedIds,
            options.context
          )
        : collected;
  };

  return {
    plugin,
    getMention: (index: number) => resolvedMentions[index],
  };
}
