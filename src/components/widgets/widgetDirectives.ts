export interface NextActionChip {
  label: string;
  prompt: string;
  send: boolean;
}

export interface UiCardSpec {
  type: string;
  [key: string]: unknown;
}

export interface ParsedMessageDirectives {
  cleanText: string;
  cards: UiCardSpec[];
  actions: NextActionChip[];
}

type DirectiveTag = "ui_cards" | "next_actions";

interface Span {
  start: number;
  end: number;
}

interface DirectiveFenceSpan {
  start: number;
  end: number;
  innerStart: number;
  innerEnd: number;
}

interface DirectiveMatch {
  tag: DirectiveTag;
  start: number;
  end: number;
  body: string;
}

const SINGLETON_CARD_TYPES = new Set(["tasks", "projects", "repos"]);
const DIRECTIVE_TAGS: readonly DirectiveTag[] = ["ui_cards", "next_actions"];
const DIRECTIVE_OPEN_TAGS = DIRECTIVE_TAGS.map((t) => `<${t}>`);

export const REGISTERED_WIDGET_TYPES = new Set(["tasks", "projects", "repos"]);

export function isRegisteredWidgetType(type: string): boolean {
  return REGISTERED_WIDGET_TYPES.has(type.trim());
}

function isInsideSpans(pos: number, spans: readonly Span[]): boolean {
  for (const s of spans) {
    if (pos < s.start) return false;
    if (pos >= s.start && pos < s.end) return true;
  }
  return false;
}

/**
 * Checks whether a trimmed directive payload looks like JSON (array/object) or empty,
 * distinguishing real `<ui_cards>[...]` / `<next_actions>[...]` payloads from prose
 * mentions like `禁止在 <next_actions> 中引导...`.
 */
function looksLikeDirectiveBody(trimmedBody: string): boolean {
  return (
    trimmedBody.length === 0 ||
    trimmedBody.startsWith("[") ||
    trimmedBody.startsWith("{")
  );
}

/**
 * Checks whether an unclosed text tail (inside a fenced block or after an open tag)
 * looks like an in-progress streaming directive rather than regular code or prose.
 */
function looksLikeStreamingDirectivePrefix(trimmed: string): boolean {
  if (!trimmed) return false;
  const lower = trimmed.toLowerCase();
  for (const openTag of DIRECTIVE_OPEN_TAGS) {
    if (lower.startsWith(openTag)) {
      const rest = trimmed.slice(openTag.length).trimStart();
      return looksLikeDirectiveBody(rest);
    }
    if (lower.length < openTag.length && openTag.startsWith(lower)) {
      // Require at least `<ui_` or `<next_` inside an unclosed fence so normal
      // HTML/JSX fences starting with `<` aren't prematurely hidden.
      return lower.length >= 4;
    }
  }
  return false;
}

/**
 * Matches closed `<ui_cards>...</ui_cards>` and `<next_actions>...</next_actions>`
 * blocks within `text`, skipping any index covered by `protectedSpans`.
 */
function findDirectiveBlocks(
  text: string,
  protectedSpans: readonly Span[]
): DirectiveMatch[] {
  const matches: DirectiveMatch[] = [];
  const lower = text.toLowerCase();
  let cursor = 0;

  while (cursor < text.length) {
    let bestTag: DirectiveTag | null = null;
    let bestStart = -1;

    for (const tag of DIRECTIVE_TAGS) {
      const openToken = `<${tag}>`;
      let searchFrom = cursor;
      while (searchFrom < text.length) {
        const idx = lower.indexOf(openToken, searchFrom);
        if (idx === -1) break;
        if (isInsideSpans(idx, protectedSpans)) {
          searchFrom = idx + openToken.length;
          continue;
        }
        if (bestStart === -1 || idx < bestStart) {
          bestStart = idx;
          bestTag = tag;
        }
        break;
      }
    }

    if (bestTag === null || bestStart === -1) break;

    const openToken = `<${bestTag}>`;
    const closeToken = `</${bestTag}>`;
    const openEnd = bestStart + openToken.length;

    // Find the first matching closing tag outside protected spans
    let closeStart = -1;
    let closeSearch = openEnd;
    while (closeSearch < text.length) {
      const idx = lower.indexOf(closeToken, closeSearch);
      if (idx === -1) break;
      if (!isInsideSpans(idx, protectedSpans)) {
        closeStart = idx;
        break;
      }
      closeSearch = idx + closeToken.length;
    }

    if (closeStart === -1) {
      // No closing tag; advance past this opening tag and leave for streaming tail check
      cursor = openEnd;
      continue;
    }

    const rawBody = text.slice(openEnd, closeStart);
    const trimmedBody = rawBody.trim();

    if (!looksLikeDirectiveBody(trimmedBody)) {
      // Prose mention like `禁止在 <next_actions> 中引导...` before a real trailing tag
      cursor = openEnd;
      continue;
    }

    // If the candidate fails JSON.parse AND contains another opening `<tag>` inside,
    // an unclosed prose example preceded a real directive — skip the outer tag.
    if (trimmedBody.length > 0 && lower.indexOf(openToken, openEnd) !== -1 && lower.indexOf(openToken, openEnd) < closeStart) {
      let validJson = false;
      try {
        JSON.parse(trimmedBody);
        validJson = true;
      } catch {
        validJson = false;
      }
      if (!validJson) {
        cursor = openEnd;
        continue;
      }
    }

    const closeEnd = closeStart + closeToken.length;
    matches.push({
      tag: bestTag,
      start: bestStart,
      end: closeEnd,
      body: trimmedBody,
    });
    cursor = closeEnd;
  }

  return matches;
}

/**
 * Checks whether a fenced code block's interior consists exclusively of one or more
 * closed directive blocks (e.g. when an LLM wraps `<next_actions>[...]</next_actions>`
 * inside ```json ... ```).
 */
function isDirectiveOnlyFenceInterior(interior: string): boolean {
  const blocks = findDirectiveBlocks(interior, []);
  if (blocks.length === 0) return false;
  let pos = 0;
  for (const b of blocks) {
    if (interior.slice(pos, b.start).trim().length > 0) {
      return false;
    }
    pos = b.end;
  }
  return interior.slice(pos).trim().length === 0;
}

interface CodeScanResult {
  protectedSpans: Span[];
  directiveFences: DirectiveFenceSpan[];
  unclosedDirectiveFenceStart: number;
}

/**
 * Scans Markdown fenced code blocks (``` / ~~~) and inline code spans (`...`)
 * in a single O(N) pass so directive parsing never corrupts code snippets or
 * inline backticked tag mentions like `` `<next_actions>` ``.
 */
function scanMarkdownCodeRegions(text: string): CodeScanResult {
  const protectedSpans: Span[] = [];
  const directiveFences: DirectiveFenceSpan[] = [];
  let unclosedDirectiveFenceStart = -1;

  const len = text.length;
  let i = 0;

  while (i < len) {
    const atLineStart = i === 0 || text[i - 1] === "\n";

    // 1. Check for fenced code block at line start (up to 3 leading spaces)
    if (atLineStart) {
      let lead = i;
      while (lead < len && lead - i < 3 && text[lead] === " ") {
        lead++;
      }
      const ch = text[lead];
      if (ch === "`" || ch === "~") {
        let fenceEnd = lead;
        while (fenceEnd < len && text[fenceEnd] === ch) {
          fenceEnd++;
        }
        const fenceLen = fenceEnd - lead;
        if (fenceLen >= 3) {
          // Find end of opening fence line
          let nl = text.indexOf("\n", fenceEnd);
          const infoStr = nl === -1 ? text.slice(fenceEnd) : text.slice(fenceEnd, nl);
          // CommonMark: backtick fence info strings cannot contain backticks
          const validOpeningFence = ch === "~" || !infoStr.includes("`");
          if (validOpeningFence) {
            const innerStart = nl === -1 ? len : nl + 1;
            let scanLine = innerStart;
            let closeLineEnd = -1;
            let innerEnd = len;

            while (scanLine < len) {
              const nextNl = text.indexOf("\n", scanLine);
              const lineEnd = nextNl === -1 ? len : nextNl;
              const line = text.slice(scanLine, lineEnd).replace(/\r$/, "");
              const match = line.match(/^ {0,3}(`{3,}|~{3,})[ \t]*$/);
              if (match && match[1][0] === ch && match[1].length >= fenceLen) {
                innerEnd = scanLine;
                closeLineEnd = lineEnd;
                break;
              }
              scanLine = nextNl === -1 ? len : nextNl + 1;
            }

            if (closeLineEnd !== -1) {
              const interior = text.slice(innerStart, innerEnd);
              if (isDirectiveOnlyFenceInterior(interior)) {
                directiveFences.push({
                  start: i,
                  end: closeLineEnd,
                  innerStart,
                  innerEnd,
                });
              } else {
                protectedSpans.push({ start: i, end: closeLineEnd });
              }
              i = closeLineEnd;
              continue;
            } else {
              // Unclosed fenced block at EOF (e.g. during streaming)
              const tail = text.slice(innerStart).trim();
              if (looksLikeStreamingDirectivePrefix(tail)) {
                unclosedDirectiveFenceStart = i;
              } else {
                protectedSpans.push({ start: i, end: len });
              }
              break;
            }
          }
        }
      }
    }

    // 2. Check for Markdown inline code span (`...`, ``...``, etc.)
    if (text[i] === "`") {
      let tickEnd = i;
      while (tickEnd < len && text[tickEnd] === "`") {
        tickEnd++;
      }
      const tickLen = tickEnd - i;

      // Search for matching closing backtick run before a blank line (paragraph break)
      let search = tickEnd;
      let closedAt = -1;
      while (search < len) {
        if (text[search] === "\n") {
          // Stop at paragraph boundary (\n[ \t]*\r?\n) so a stray unclosed backtick
          // never swallows subsequent paragraphs or trailing directives.
          let p = search + 1;
          while (p < len && (text[p] === " " || text[p] === "\t" || text[p] === "\r")) {
            p++;
          }
          if (p < len && text[p] === "\n") {
            break;
          }
          search++;
          continue;
        }
        if (text[search] === "`") {
          let runEnd = search;
          while (runEnd < len && text[runEnd] === "`") {
            runEnd++;
          }
          if (runEnd - search === tickLen) {
            closedAt = runEnd;
            break;
          }
          search = runEnd;
          continue;
        }
        search++;
      }

      if (closedAt !== -1) {
        protectedSpans.push({ start: i, end: closedAt });
        i = closedAt;
        continue;
      }

      i = tickEnd;
      continue;
    }

    i++;
  }

  return { protectedSpans, directiveFences, unclosedDirectiveFenceStart };
}

function removeSpans(text: string, spans: readonly Span[]): string {
  if (spans.length === 0) return text;
  const sorted = [...spans].sort((a, b) => a.start - b.start);
  let out = "";
  let pos = 0;
  for (const s of sorted) {
    if (s.start < pos) continue;
    out += text.slice(pos, s.start);
    pos = s.end;
  }
  out += text.slice(pos);
  return out;
}

function consumeDirectivePayload(
  tag: DirectiveTag,
  body: string,
  cards: UiCardSpec[],
  seenSingleton: Set<string>,
  setActions: (next: NextActionChip[]) => void
): void {
  if (!body) return;
  if (tag === "ui_cards") {
    try {
      const parsed = JSON.parse(body);
      const items = Array.isArray(parsed) ? parsed : [parsed];
      for (const item of items) {
        if (
          item &&
          typeof item === "object" &&
          typeof (item as Record<string, unknown>).type === "string"
        ) {
          const cardType = (
            (item as Record<string, unknown>).type as string
          ).trim();
          if (!cardType) continue;
          if (SINGLETON_CARD_TYPES.has(cardType)) {
            if (seenSingleton.has(cardType)) continue;
            seenSingleton.add(cardType);
          }
          cards.push({ ...(item as Record<string, unknown>), type: cardType });
        }
      }
    } catch {
      // Ignore malformed JSON blocks safely
    }
    return;
  }

  try {
    const parsed = JSON.parse(body);
    if (Array.isArray(parsed)) {
      setActions(
        parsed
          .filter(
            (x) =>
              x &&
              typeof x.label === "string" &&
              typeof x.prompt === "string" &&
              x.label.trim() &&
              x.prompt.trim()
          )
          .slice(0, 3)
          .map((x) => ({
            label: x.label.trim().slice(0, 20),
            prompt: x.prompt.trim(),
            send: x.send !== false,
          }))
      );
    }
  } catch {
    // Ignore malformed JSON blocks safely
  }
}

/**
 * Unified message directive parser:
 * - Extracts and strips both `<ui_cards>[...]</ui_cards>` and `<next_actions>[...]</next_actions>`
 * - Preserves Markdown inline code spans (e.g. `` `<next_actions>` ``), fenced code blocks,
 *   and plain prose references to directive tag names without truncating the message body
 * - Protects streaming output from flashing incomplete/partial trailing directive tags
 */
export function parseMessageDirectives(raw: string): ParsedMessageDirectives {
  const cards: UiCardSpec[] = [];
  const seenSingleton = new Set<string>();
  let actions: NextActionChip[] = [];

  const scan = scanMarkdownCodeRegions(raw);

  // Treat directive-only fenced blocks as spans to remove as a whole, while
  // keeping normal code fences and inline code spans strictly protected.
  const combinedProtected: Span[] = [
    ...scan.protectedSpans,
    ...scan.directiveFences.map((f) => ({ start: f.start, end: f.end })),
  ].sort((a, b) => a.start - b.start);

  const bareBlocks = findDirectiveBlocks(raw, combinedProtected);

  // Collect all directives in original document order so singleton precedence matches source order
  const orderedDirectives: { start: number; tag: DirectiveTag; body: string }[] =
    bareBlocks.map((b) => ({ start: b.start, tag: b.tag, body: b.body }));

  for (const fence of scan.directiveFences) {
    const interior = raw.slice(fence.innerStart, fence.innerEnd);
    const innerBlocks = findDirectiveBlocks(interior, []);
    for (const b of innerBlocks) {
      orderedDirectives.push({
        start: fence.innerStart + b.start,
        tag: b.tag,
        body: b.body,
      });
    }
  }

  orderedDirectives.sort((a, b) => a.start - b.start);
  for (const d of orderedDirectives) {
    consumeDirectivePayload(d.tag, d.body, cards, seenSingleton, (next) => {
      actions = next;
    });
  }

  const stripSpans: Span[] = [
    ...bareBlocks.map((b) => ({ start: b.start, end: b.end })),
    ...scan.directiveFences.map((f) => ({ start: f.start, end: f.end })),
  ];

  let cleanText = removeSpans(raw, stripSpans);

  // Hide incomplete unclosed `<ui_cards...` or `<next_actions...` during streaming
  // ONLY when outside protected Markdown code spans and structurally shaped like a directive.
  const tailScan = scanMarkdownCodeRegions(cleanText);
  if (tailScan.unclosedDirectiveFenceStart !== -1) {
    cleanText = cleanText.slice(0, tailScan.unclosedDirectiveFenceStart);
  } else {
    const lower = cleanText.toLowerCase();
    let cutIdx = -1;

    for (const openTag of DIRECTIVE_OPEN_TAGS) {
      let searchFrom = 0;
      while (searchFrom < cleanText.length) {
        const idx = lower.indexOf(openTag, searchFrom);
        if (idx === -1) break;
        searchFrom = idx + openTag.length;
        if (isInsideSpans(idx, tailScan.protectedSpans)) continue;
        // Skip inline-backticked streaming mention like ``禁止在 `<next_actions>``
        if (idx > 0 && cleanText[idx - 1] === "`") continue;
        const afterOpen = cleanText.slice(idx + openTag.length).trimStart();
        if (looksLikeDirectiveBody(afterOpen)) {
          if (cutIdx === -1 || idx < cutIdx) {
            cutIdx = idx;
          }
          break;
        }
      }
    }

    if (cutIdx !== -1) {
      cleanText = cleanText.slice(0, cutIdx);
    } else {
      // Also guard partial tag prefix at very end (e.g. `<`, `<u`, `<ui_`, `<n`, `<next_`)
      const lastLt = cleanText.lastIndexOf("<");
      if (
        lastLt !== -1 &&
        !isInsideSpans(lastLt, tailScan.protectedSpans) &&
        !(lastLt > 0 && cleanText[lastLt - 1] === "`")
      ) {
        const tail = cleanText.slice(lastLt).toLowerCase();
        if (
          DIRECTIVE_OPEN_TAGS.some(
            (openTag) => tail.length < openTag.length && openTag.startsWith(tail)
          )
        ) {
          cleanText = cleanText.slice(0, lastLt);
        }
      }
    }
  }

  return {
    cleanText: cleanText.trimEnd(),
    cards,
    actions,
  };
}

/**
 * Declarative lifecycle policy per widget type:
 * - `"live-singleton"`: global live state view (`tasks`, `projects`).
 *   Only the most recent occurrence in the conversation mounts the live interactive
 *   widget; older occurrences collapse into a zero-subscription static stub so
 *   high-frequency task updates never cause O(N) duplicate re-renders.
 * - `"snapshot"`: point-in-time immutable payload (`repos`).
 */
export type WidgetLifecycle = "live-singleton" | "snapshot";

export const WIDGET_LIFECYCLE_BY_TYPE: Record<string, WidgetLifecycle> = {
  tasks: "live-singleton",
  projects: "live-singleton",
  repos: "snapshot",
};

export function getWidgetLifecycle(type: string): WidgetLifecycle {
  return WIDGET_LIFECYCLE_BY_TYPE[type] ?? "snapshot";
}

/**
 * Computes, for every `"live-singleton"` widget type present in `messages`,
 * the ID of the latest message that actually renders the live mounted view.
 */
export function computeLatestSingletonOwners(
  messages: ReadonlyArray<{
    id: string;
    role: string;
    content: string;
    relatedTaskIds?: ReadonlyArray<string>;
  }>
): Record<string, string> {
  const owners: Record<string, string> = {};
  for (let i = messages.length - 1; i >= 0; i--) {
    const m = messages[i];
    if (m.role === "user") continue;
    if (!m.content.toLowerCase().includes("<ui_cards>")) continue;
    const { cards } = parseMessageDirectives(m.content);
    const suppressesTasksCard =
      m.role === "system_event" || (m.relatedTaskIds?.length ?? 0) > 0;
    for (const card of cards) {
      if (!isRegisteredWidgetType(card.type)) continue;
      if (card.type === "tasks" && suppressesTasksCard) continue;
      if (
        getWidgetLifecycle(card.type) === "live-singleton" &&
        !(card.type in owners)
      ) {
        owners[card.type] = m.id;
      }
    }
  }
  return owners;
}
