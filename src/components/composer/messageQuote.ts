import type { Locale } from "../../i18n";

export interface ComposerQuote {
  /** Source message ID in MasterChat. */
  messageId: string;
  /** Human-readable label of the quoted sender/report (e.g. "后台任务完成", "总控大管家", "我"). */
  sourceLabel: string;
  /** Concise quoted excerpt (either user's text selection or summarized message text). */
  excerpt: string;
}

export interface ParsedUserQuote {
  sourceLabel?: string;
  excerpt: string;
}

const DEFAULT_EXCERPT_MAX_CHARS = 280;

/**
 * Normalizes whitespace and caps length for a quoted message excerpt while preserving
 * authentic Markdown formatting (bold, inline code, links) for compact Markdown rendering
 * and faithful context handoff to Master.
 */
export function extractQuoteExcerpt(
  rawText: string,
  maxChars = DEFAULT_EXCERPT_MAX_CHARS
): string {
  const cleaned = rawText
    .replace(/\r\n?/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();

  if (!cleaned) return "";
  const chars = Array.from(cleaned);
  if (chars.length <= maxChars) return cleaned;

  let truncated = chars
    .slice(0, Math.max(1, maxChars - 1))
    .join("")
    .trimEnd();

  // If truncation cut inside a trailing unclosed inline code span or bold marker, trim back
  // to the start of that unclosed token so rendered Markdown never leaks half a delimiter.
  const backticks = (truncated.match(/`/g) ?? []).length;
  if (backticks % 2 === 1) {
    const lastTick = truncated.lastIndexOf("`");
    if (lastTick > 0) {
      truncated = truncated.slice(0, lastTick).trimEnd();
    }
  }
  const boldMarkers = (truncated.match(/\*\*/g) ?? []).length;
  if (boldMarkers % 2 === 1) {
    const lastBold = truncated.lastIndexOf("**");
    if (lastBold > 0) {
      truncated = truncated.slice(0, lastBold).trimEnd();
    }
  }

  return `${truncated}…`;
}

/**
 * Serializes a composer quote + user follow-up into clean, standard Markdown blockquote
 * format so it stays human-readable in SQLite and natively understood by every CLI engine
 * (`agy`, `claude`, `codex`) without custom XML wrappers.
 */
export function serializeQuotedUserMessage(
  quote: ComposerQuote | null | undefined,
  body: string,
  locale: Locale
): string {
  const trimmedBody = body.trim();
  if (!quote) return trimmedBody;
  const excerpt = quote.excerpt.trim();
  if (!excerpt) return trimmedBody;

  const prefix =
    locale === "en-US"
      ? quote.sourceLabel
        ? `**Quote · ${quote.sourceLabel}**: `
        : "**Quote**: "
      : quote.sourceLabel
      ? `**引用 · ${quote.sourceLabel}**：`
      : "**引用**：";

  const quoteLines = excerpt
    .split("\n")
    .map((line, idx) => (idx === 0 ? `> ${prefix}${line}` : `> ${line}`))
    .join("\n");

  return trimmedBody ? `${quoteLines}\n\n${trimmedBody}` : quoteLines;
}

/**
 * Extracts a leading Markdown blockquote from a persisted user message so the chat
 * bubble renders a sleek compact quote block above the user's actual instruction
 * while leaving `@mention` and `/skill` parsing on the remaining body untouched.
 */
export function parseLeadingUserQuote(content: string): {
  quote: ParsedUserQuote | null;
  rest: string;
} {
  const normalized = content.replace(/\r\n?/g, "\n");
  if (!normalized.startsWith("> ")) {
    return { quote: null, rest: content };
  }

  const lines = normalized.split("\n");
  const quoteLines: string[] = [];
  let idx = 0;
  while (idx < lines.length && lines[idx].startsWith(">")) {
    quoteLines.push(lines[idx].replace(/^>\s?/, ""));
    idx += 1;
  }

  // Must be separated from follow-up body by at least one blank line (or be quote-only)
  if (idx < lines.length && lines[idx].trim() !== "") {
    return { quote: null, rest: content };
  }
  while (idx < lines.length && lines[idx].trim() === "") {
    idx += 1;
  }

  const rest = lines.slice(idx).join("\n").trim();
  if (!rest) {
    return { quote: null, rest: content };
  }

  let sourceLabel: string | undefined;
  const firstLine = quoteLines[0] ?? "";
  const labelMatch = firstLine.match(
    /^\*\*(?:引用|Quote)(?:\s*·\s*([^*]+))?\*\*[：:]\s*(.*)$/
  );
  if (labelMatch) {
    sourceLabel = labelMatch[1]?.trim() || undefined;
    quoteLines[0] = labelMatch[2] ?? "";
  }

  const excerpt = quoteLines.join("\n").trim();
  if (!excerpt) {
    return { quote: null, rest: content };
  }

  return {
    quote: { sourceLabel, excerpt },
    rest,
  };
}
