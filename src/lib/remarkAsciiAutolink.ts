/**
 * Strictly-ASCII GFM autolink literal remark plugin.
 *
 * Replaces `remark-gfm`'s default URL autolink literal matchers (at both the
 * micromark tokenizer layer and the `mdast-util-from-markdown` transform layer)
 * so bare `http://`, `https://`, and `www.` autolinks only consume legal
 * RFC 3986 ASCII URL characters and immediately stop before CJK full-width
 * punctuation (e.g. `（`, `）`, `、`, `。`, `，`, `「`, `」`) or any other
 * non-ASCII characters.
 *
 * Preserves:
 * - Balanced ASCII parentheses inside URLs (e.g. Wikipedia `Foo_(bar)`)
 * - Query strings, fragments, ports, and percent-encoded paths
 * - Trailing ASCII punctuation stripping (`!`, `'`, `)`, `*`, `,`, `.`, `:`,
 *   `;`, `?`, `]`, `_`, `~`, `&entity;`) before both whitespace and non-ASCII
 * - Markdown constructs immediately following a URL after CJK punctuation
 *   (e.g. `https://example.com/a（**说明**）`, `https://a.com、https://b.com`)
 * - All other GFM features (tables, strikethrough, footnotes, task lists,
 *   email/mailto/xmpp autolinks) and explicit `[label](url)` / `<url>` links.
 */

type Code = number | null;
type State = (code: Code) => State | undefined;

interface MicromarkToken {
  type: string;
  _balanced?: boolean;
  _gfmAutolinkLiteralWalkedInto?: boolean;
}

type MicromarkEvent = [string, MicromarkToken, unknown];

interface MicromarkEffects {
  enter: (type: string) => void;
  exit: (type: string) => void;
  consume: (code: Code) => void;
  check: (construct: MicromarkConstruct, ok: State, nok: State) => State;
  attempt: (construct: MicromarkConstruct, ok: State, nok?: State) => State;
}

interface MicromarkTokenizeContext {
  previous: Code;
  events: MicromarkEvent[];
}

interface MicromarkConstruct {
  name?: string;
  tokenize: (
    this: MicromarkTokenizeContext,
    effects: MicromarkEffects,
    ok: State,
    nok: State
  ) => State;
  previous?: (this: MicromarkTokenizeContext, code: Code) => boolean;
  partial?: boolean;
}

interface MicromarkExtension {
  text?: Record<number, MicromarkConstruct | MicromarkConstruct[]>;
  [key: string]: unknown;
}

interface MdastNode {
  type: string;
  value?: string;
  url?: string;
  title?: string | null;
  children?: MdastNode[];
  position?: undefined;
}

interface FromMarkdownExtension {
  enter?: Record<string, unknown>;
  exit?: Record<string, unknown>;
  transforms?: Array<(tree: MdastNode) => void>;
  [key: string]: unknown;
}

interface ProcessorDataLike {
  micromarkExtensions?: MicromarkExtension[];
  fromMarkdownExtensions?: Array<
    FromMarkdownExtension | FromMarkdownExtension[]
  >;
}

interface UnifiedProcessorLike {
  data: () => unknown;
}

const UNICODE_WHITESPACE_OR_PUNCT_RE = /[\p{White_Space}\p{P}]/u;

function isAsciiAlpha(code: Code): boolean {
  return (
    code !== null &&
    ((code >= 65 && code <= 90) || (code >= 97 && code <= 122))
  );
}

function isAsciiAlphanumeric(code: Code): boolean {
  return (
    code !== null &&
    ((code >= 48 && code <= 57) ||
      (code >= 65 && code <= 90) ||
      (code >= 97 && code <= 122))
  );
}

function isMarkdownLineEndingOrSpace(code: Code): boolean {
  return code !== null && (code < 0 || code === 32);
}

function isUnicodeWhitespaceOrPunctuation(code: Code): boolean {
  if (code === null || code < 0) return true;
  if (code <= 0x20) return true;
  return UNICODE_WHITESPACE_OR_PUNCT_RE.test(String.fromCodePoint(code));
}

/**
 * Characters that immediately terminate a bare ASCII URL autolink:
 * - EOF (`null`), micromark line endings/virtual spaces (`< 0`), ASCII control
 *   chars & space (`<= 0x20`), DEL (`0x7f`), and ALL non-ASCII chars (`>= 0x80`)
 * - Characters forbidden in RFC 3986 URIs: `"`, `<`, `>`, `\`, `^`, `` ` ``,
 *   `{`, `|`, `}`
 */
function isAsciiUrlEnd(code: Code): boolean {
  return (
    code === null ||
    code <= 0x20 ||
    code >= 0x7f ||
    code === 34 /* `"` */ ||
    code === 60 /* `<` */ ||
    code === 62 /* `>` */ ||
    code === 92 /* `\` */ ||
    code === 94 /* `^` */ ||
    code === 96 /* `` ` `` */ ||
    code === 123 /* `{` */ ||
    code === 124 /* `|` */ ||
    code === 125 /* `}` */
  );
}

function isSimpleTrailingPunct(code: Code): boolean {
  return (
    code === 33 /* `!` */ ||
    code === 39 /* `'` */ ||
    code === 41 /* `)` */ ||
    code === 42 /* `*` */ ||
    code === 44 /* `,` */ ||
    code === 46 /* `.` */ ||
    code === 58 /* `:` */ ||
    code === 59 /* `;` */ ||
    code === 63 /* `?` */ ||
    code === 91 /* `[` */ ||
    code === 95 /* `_` */ ||
    code === 126 /* `~` */
  );
}

function previousProtocol(code: Code): boolean {
  return !isAsciiAlpha(code);
}

function previousWww(code: Code): boolean {
  if (
    code === null ||
    code === 40 /* `(` */ ||
    code === 42 /* `*` */ ||
    code === 91 /* `[` */ ||
    code === 93 /* `]` */ ||
    code === 95 /* `_` */ ||
    code === 126 /* `~` */ ||
    isMarkdownLineEndingOrSpace(code)
  ) {
    return true;
  }
  return code > 0x7f && isUnicodeWhitespaceOrPunctuation(code);
}

function previousUnbalanced(events: MicromarkEvent[]): boolean {
  let index = events.length;
  let result = false;
  while (index--) {
    const token = events[index][1];
    if (
      (token.type === "labelLink" || token.type === "labelImage") &&
      !token._balanced
    ) {
      result = true;
      break;
    }
    if (token._gfmAutolinkLiteralWalkedInto) {
      result = false;
      break;
    }
  }
  if (events.length > 0 && !result) {
    events[events.length - 1][1]._gfmAutolinkLiteralWalkedInto = true;
  }
  return result;
}

const wwwPrefixConstruct: MicromarkConstruct = {
  tokenize: tokenizeWwwPrefix,
  partial: true,
};

const domainConstruct: MicromarkConstruct = {
  tokenize: tokenizeAsciiDomain,
  partial: true,
};

const pathConstruct: MicromarkConstruct = {
  tokenize: tokenizeAsciiPath,
  partial: true,
};

const trailConstruct: MicromarkConstruct = {
  tokenize: tokenizeAsciiTrail,
  partial: true,
};

const asciiProtocolAutolink: MicromarkConstruct = {
  name: "protocolAutolink",
  tokenize: tokenizeAsciiProtocolAutolink,
  previous: previousProtocol,
};

const asciiWwwAutolink: MicromarkConstruct = {
  name: "wwwAutolink",
  tokenize: tokenizeAsciiWwwAutolink,
  previous: previousWww,
};

function tokenizeAsciiProtocolAutolink(
  this: MicromarkTokenizeContext,
  effects: MicromarkEffects,
  ok: State,
  nok: State
): State {
  const self = this;
  let buffer = "";
  let seenSlash = false;
  return protocolStart;

  function protocolStart(code: Code): State | undefined {
    if (
      (code === 72 || code === 104) &&
      previousProtocol(self.previous) &&
      !previousUnbalanced(self.events)
    ) {
      effects.enter("literalAutolink");
      effects.enter("literalAutolinkHttp");
      buffer += String.fromCodePoint(code);
      effects.consume(code);
      return protocolPrefixInside;
    }
    return nok(code);
  }

  function protocolPrefixInside(code: Code): State | undefined {
    if (isAsciiAlpha(code) && buffer.length < 5) {
      buffer += String.fromCodePoint(code as number);
      effects.consume(code);
      return protocolPrefixInside;
    }
    if (code === 58 /* `:` */) {
      const protocol = buffer.toLowerCase();
      if (protocol === "http" || protocol === "https") {
        effects.consume(code);
        return protocolSlashesInside;
      }
    }
    return nok(code);
  }

  function protocolSlashesInside(code: Code): State | undefined {
    if (code === 47 /* `/` */) {
      effects.consume(code);
      if (seenSlash) {
        return afterProtocol;
      }
      seenSlash = true;
      return protocolSlashesInside;
    }
    return nok(code);
  }

  function afterProtocol(code: Code): State | undefined {
    if (!isAsciiAlphanumeric(code)) {
      return nok(code);
    }
    return effects.attempt(
      domainConstruct,
      effects.attempt(pathConstruct, protocolAfter),
      nok
    )(code);
  }

  function protocolAfter(code: Code): State | undefined {
    effects.exit("literalAutolinkHttp");
    effects.exit("literalAutolink");
    return ok(code);
  }
}

function tokenizeAsciiWwwAutolink(
  this: MicromarkTokenizeContext,
  effects: MicromarkEffects,
  ok: State,
  nok: State
): State {
  const self = this;
  return wwwStart;

  function wwwStart(code: Code): State | undefined {
    if (
      (code !== 87 && code !== 119) ||
      !previousWww(self.previous) ||
      previousUnbalanced(self.events)
    ) {
      return nok(code);
    }
    effects.enter("literalAutolink");
    effects.enter("literalAutolinkWww");
    return effects.check(
      wwwPrefixConstruct,
      effects.attempt(
        domainConstruct,
        effects.attempt(pathConstruct, wwwAfter),
        nok
      ),
      nok
    )(code);
  }

  function wwwAfter(code: Code): State | undefined {
    effects.exit("literalAutolinkWww");
    effects.exit("literalAutolink");
    return ok(code);
  }
}

function tokenizeWwwPrefix(
  effects: MicromarkEffects,
  ok: State,
  nok: State
): State {
  let size = 0;
  return wwwPrefixInside;

  function wwwPrefixInside(code: Code): State | undefined {
    if ((code === 87 || code === 119) && size < 3) {
      size++;
      effects.consume(code);
      return wwwPrefixInside;
    }
    if (code === 46 /* `.` */ && size === 3) {
      effects.consume(code);
      return wwwPrefixAfter;
    }
    return nok(code);
  }

  function wwwPrefixAfter(code: Code): State | undefined {
    return isAsciiAlphanumeric(code) ? ok(code) : nok(code);
  }
}

function tokenizeAsciiDomain(
  effects: MicromarkEffects,
  ok: State,
  nok: State
): State {
  let underscoreInLastSegment = false;
  let underscoreInLastLastSegment = false;
  let seen = false;
  return domainInside;

  function domainInside(code: Code): State | undefined {
    if (code === 46 /* `.` */ || code === 95 /* `_` */) {
      return effects.check(trailConstruct, domainAfter, domainAtPunctuation)(
        code
      );
    }
    if (code === 45 /* `-` */ || isAsciiAlphanumeric(code)) {
      seen = true;
      effects.consume(code);
      return domainInside;
    }
    return domainAfter(code);
  }

  function domainAtPunctuation(code: Code): State | undefined {
    if (code === 95 /* `_` */) {
      underscoreInLastSegment = true;
    } else {
      underscoreInLastLastSegment = underscoreInLastSegment;
      underscoreInLastSegment = false;
    }
    effects.consume(code);
    return domainInside;
  }

  function domainAfter(code: Code): State | undefined {
    if (underscoreInLastLastSegment || underscoreInLastSegment || !seen) {
      return nok(code);
    }
    return ok(code);
  }
}

function tokenizeAsciiPath(effects: MicromarkEffects, ok: State): State {
  let sizeOpen = 0;
  let sizeClose = 0;
  return pathInside;

  function pathInside(code: Code): State | undefined {
    if (isAsciiUrlEnd(code)) {
      return ok(code);
    }

    if (code === 40 /* `(` */) {
      return effects.check(trailConstruct, ok, pathAtOpenParen)(code);
    }

    if (code === 41 /* `)` */ && sizeClose < sizeOpen) {
      return pathAtPunctuation(code);
    }

    if (
      isSimpleTrailingPunct(code) ||
      code === 38 /* `&` */ ||
      code === 93 /* `]` */
    ) {
      return effects.check(trailConstruct, ok, pathAtPunctuation)(code);
    }

    effects.consume(code);
    return pathInside;
  }

  function pathAtOpenParen(code: Code): State | undefined {
    sizeOpen++;
    effects.consume(code);
    return pathInside;
  }

  function pathAtPunctuation(code: Code): State | undefined {
    if (code === 41 /* `)` */) {
      sizeClose++;
    }
    effects.consume(code);
    return pathInside;
  }
}

function tokenizeAsciiTrail(
  effects: MicromarkEffects,
  ok: State,
  nok: State
): State {
  let seenOpenParen = false;
  return trail;

  function trail(code: Code): State | undefined {
    // Once an unclosed `(` has been consumed into a candidate trail, a matching
    // `)` balances it (e.g. `https://example.com/api/fn()`), so it is NOT a
    // trailing punctuation sequence.
    if (code === 40 /* `(` */) {
      seenOpenParen = true;
      effects.consume(code);
      return trail;
    }

    if (code === 41 /* `)` */ && seenOpenParen) {
      return nok(code);
    }

    if (isSimpleTrailingPunct(code)) {
      effects.consume(code);
      return trail;
    }

    if (code === 38 /* `&` */) {
      effects.consume(code);
      return trailCharacterReferenceStart;
    }

    if (code === 93 /* `]` */) {
      effects.consume(code);
      return trailBracketAfter;
    }

    if (isAsciiUrlEnd(code)) {
      return ok(code);
    }

    return nok(code);
  }

  function trailBracketAfter(code: Code): State | undefined {
    if (
      code === 40 /* `(` */ ||
      code === 91 /* `[` */ ||
      isAsciiUrlEnd(code)
    ) {
      return ok(code);
    }
    return trail(code);
  }

  function trailCharacterReferenceStart(code: Code): State | undefined {
    return isAsciiAlpha(code) ? trailCharacterReferenceInside(code) : nok(code);
  }

  function trailCharacterReferenceInside(code: Code): State | undefined {
    if (code === 59 /* `;` */) {
      effects.consume(code);
      return trail;
    }
    if (isAsciiAlpha(code)) {
      effects.consume(code);
      return trailCharacterReferenceInside;
    }
    return nok(code);
  }
}

// ---------------------------------------------------------------------------
// mdast-util-from-markdown transform replacement (handles decoded entities,
// mailto:/xmpp:/email literals, and any remaining text-node autolinks using
// the exact same strictly-ASCII URL boundary rules).
// ---------------------------------------------------------------------------

const SKIP_AUTOLINK_PARENTS = new Set([
  "link",
  "linkReference",
  "code",
  "inlineCode",
  "html",
  "definition",
  "image",
]);

const ASCII_URL_BODY_CLASS =
  "\\x21\\x23-\\x3b\\x3d\\x3f-\\x5b\\x5d\\x5f\\x61-\\x7a\\x7e";

const ASCII_AUTOLINK_TOKEN_RE = new RegExp(
  [
    // 1..3: http(s):// or www. ASCII URL
    // Domain consumes [A-Za-z0-9._-]* greedily with negative lookahead so
    // trailing `_` in invalid domains (e.g. `https://example.com_/a`) cannot
    // backtrack into the path group and bypass domain validation.
    `(?<![\\da-zA-Z])(https?:\\/\\/|www\\.)([A-Za-z0-9][A-Za-z0-9._-]*)((?![A-Za-z0-9._-])[${ASCII_URL_BODY_CLASS}]*)`,
    // 4..6: xmpp:
    `(?<![\\w+\\-.@])xmpp:([\\w+\\-.]+)@([\\w-]+(?:\\.[\\w-]+)+)(\\/(?:[\\w\\-/]|\\.(?=[\\dA-Za-z]))*)?`,
    // 7..8: mailto:
    `(?<![\\w+\\-.@])mailto:([\\w+\\-.]+)@([\\w-]+(?:\\.[\\w-]+)+)`,
    // 9..10: bare email
    `(?<![\\w+\\-.]|(?:^|[^\\d@A-Za-z])(?:mailto|xmpp):)([\\w+\\-.]+)@([\\w-]+(?:\\.[\\w-]+)+)`,
  ].join("|"),
  "gi"
);

const TRAILING_ENTITY_RE = /&[A-Za-z]+;$/;
const DOMAIN_PREFIX_RE = /^[A-Za-z0-9._-]*/;

function countChar(str: string, ch: string): number {
  let count = 0;
  for (let i = 0; i < str.length; i++) {
    if (str[i] === ch) count++;
  }
  return count;
}

function isValidDomainForTransform(
  domain: string,
  requireDot: boolean
): boolean {
  const parts = domain.split(".");
  if (requireDot && parts.length < 2) {
    return false;
  }
  const last = parts[parts.length - 1];
  const prev = parts.length >= 2 ? parts[parts.length - 2] : "";
  if (!last || /_/.test(last) || !/[\dA-Za-z]/.test(last)) {
    return false;
  }
  if (prev && (/_/.test(prev) || !/[\dA-Za-z]/.test(prev))) {
    return false;
  }
  return true;
}

/**
 * Splits trailing ASCII punctuation and unbalanced closing parentheses off a
 * matched ASCII URL while keeping balanced parentheses (e.g. `Foo_(bar)`).
 */
export function splitAsciiAutolinkUrl(rawUrl: string): [string, string] {
  let url = rawUrl;
  let trail = "";
  let strippedCloseParen = false;

  while (url.length > 0) {
    const entityMatch = TRAILING_ENTITY_RE.exec(url);
    if (entityMatch) {
      trail = entityMatch[0] + trail;
      url = url.slice(0, url.length - entityMatch[0].length);
      continue;
    }

    const code = url.charCodeAt(url.length - 1);
    // Only strip a trailing unclosed `(` when no `)` has already been stripped
    // into `trail`; otherwise keep `(` so paired `()` (e.g. `fn()`) is restored.
    if (code === 40 /* `(` */ && !strippedCloseParen) {
      trail = "(" + trail;
      url = url.slice(0, -1);
      continue;
    }

    if (isSimpleTrailingPunct(code) || code === 93 /* `]` */) {
      if (code === 41 /* `)` */) {
        strippedCloseParen = true;
      }
      trail = url[url.length - 1] + trail;
      url = url.slice(0, -1);
      continue;
    }
    break;
  }

  if (!trail) {
    return [url, ""];
  }

  let openingParens = countChar(url, "(");
  let closingParens = countChar(url, ")");
  let closingParenIndex = trail.indexOf(")");

  while (closingParenIndex !== -1 && openingParens > closingParens) {
    const restored = trail.slice(0, closingParenIndex + 1);
    // Avoid restoring characters that were preceded by non-paren punctuation
    // if another `(` appeared inside the restored prefix
    openingParens += countChar(restored, "(");
    url += restored;
    trail = trail.slice(closingParenIndex + 1);
    closingParens++;
    closingParenIndex = trail.indexOf(")");
  }

  return [url, trail];
}

function getPrecedingCodePoint(input: string, index: number): Code {
  if (index <= 0) return null;
  const low = input.charCodeAt(index - 1);
  if (index >= 2 && low >= 0xdc00 && low <= 0xdfff) {
    const high = input.charCodeAt(index - 2);
    if (high >= 0xd800 && high <= 0xdbff) {
      return input.codePointAt(index - 2) ?? low;
    }
  }
  return low;
}

function isAllowedBeforeTransformUrl(
  input: string,
  index: number,
  isWww: boolean
): boolean {
  const prevCode = getPrecedingCodePoint(input, index);
  if (prevCode === null) return true;
  if (!isWww) {
    return !isAsciiAlpha(prevCode);
  }
  return isUnicodeWhitespaceOrPunctuation(prevCode);
}

function autolinkTextValue(value: string): MdastNode[] | null {
  ASCII_AUTOLINK_TOKEN_RE.lastIndex = 0;
  let lastIndex = 0;
  let result: MdastNode[] | null = null;
  let match: RegExpExecArray | null;

  while ((match = ASCII_AUTOLINK_TOKEN_RE.exec(value)) !== null) {
    const matchIndex = match.index;
    const fullMatch = match[0];
    let linkNode: MdastNode | null = null;
    let trailingText = "";

    if (match[1] !== undefined) {
      const rawProtocol = match[1];
      const rawDomain = match[2];
      const rawPath = match[3] ?? "";
      const isWww = /^w/i.test(rawProtocol);

      if (!isAllowedBeforeTransformUrl(value, matchIndex, isWww)) {
        continue;
      }

      const fullDomain = isWww ? rawProtocol + rawDomain : rawDomain;
      const [cleanBody, trail] = splitAsciiAutolinkUrl(fullDomain + rawPath);
      if (!cleanBody) {
        continue;
      }

      const cleanDomain = DOMAIN_PREFIX_RE.exec(cleanBody)?.[0] ?? "";
      if (!isValidDomainForTransform(cleanDomain, isWww)) {
        continue;
      }

      const displayPrefix = isWww ? "" : rawProtocol;
      const hrefPrefix = isWww ? "http://" : rawProtocol;
      linkNode = {
        type: "link",
        title: null,
        url: hrefPrefix + cleanBody,
        children: [{ type: "text", value: displayPrefix + cleanBody }],
      };
      trailingText = trail;
    } else if (match[4] !== undefined) {
      const atext = match[4];
      const label = match[5];
      const resource = match[6] ?? "";
      if (
        /[\d\-_]$/.test(label) ||
        (resource &&
          (!/[A-Za-z]$/.test(resource) ||
            value.charAt(matchIndex + fullMatch.length) === "@"))
      ) {
        continue;
      }
      const addr = `xmpp:${atext}@${label}${resource}`;
      linkNode = {
        type: "link",
        title: null,
        url: addr,
        children: [{ type: "text", value: addr }],
      };
    } else if (match[7] !== undefined) {
      const atext = match[7];
      const label = match[8];
      if (/[\d\-_]$/.test(label)) {
        continue;
      }
      const addr = `mailto:${atext}@${label}`;
      linkNode = {
        type: "link",
        title: null,
        url: addr,
        children: [{ type: "text", value: addr }],
      };
    } else if (match[9] !== undefined) {
      const atext = match[9];
      const label = match[10];
      if (/[\d\-_]$/.test(label)) {
        continue;
      }
      const addr = `${atext}@${label}`;
      linkNode = {
        type: "link",
        title: null,
        url: `mailto:${addr}`,
        children: [{ type: "text", value: addr }],
      };
    }

    if (!linkNode) continue;

    if (!result) {
      result = [];
    }
    if (matchIndex > lastIndex) {
      result.push({ type: "text", value: value.slice(lastIndex, matchIndex) });
    }
    result.push(linkNode);
    if (trailingText) {
      result.push({ type: "text", value: trailingText });
    }
    lastIndex = matchIndex + fullMatch.length;
  }

  if (!result) return null;
  if (lastIndex < value.length) {
    result.push({ type: "text", value: value.slice(lastIndex) });
  }
  return result;
}

function transformAsciiAutolinkLiterals(tree: MdastNode): void {
  const visit = (node: MdastNode) => {
    if (!node.children || SKIP_AUTOLINK_PARENTS.has(node.type)) {
      return;
    }

    const nextChildren: MdastNode[] = [];
    let changed = false;

    for (const child of node.children) {
      if (child.type === "text" && child.value) {
        const replaced = autolinkTextValue(child.value);
        if (replaced) {
          nextChildren.push(...replaced);
          changed = true;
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
}

function replaceUrlAutolinkConstructsInPlace(
  ext: MicromarkExtension
): { ext: MicromarkExtension; replaced: boolean } {
  if (!ext.text) return { ext, replaced: false };
  const nextText: Record<number, MicromarkConstruct | MicromarkConstruct[]> = {
    ...ext.text,
  };
  let modified = false;

  for (const codeKey of Object.keys(nextText)) {
    const code = Number(codeKey);
    const entry = nextText[code];
    if (Array.isArray(entry)) {
      let entryModified = false;
      const mapped = entry.map((c) => {
        if (c.name === "protocolAutolink") {
          entryModified = true;
          return asciiProtocolAutolink;
        }
        if (c.name === "wwwAutolink") {
          entryModified = true;
          return asciiWwwAutolink;
        }
        return c;
      });
      if (entryModified) {
        modified = true;
        nextText[code] = mapped;
      }
    } else if (entry?.name === "protocolAutolink") {
      modified = true;
      nextText[code] = asciiProtocolAutolink;
    } else if (entry?.name === "wwwAutolink") {
      modified = true;
      nextText[code] = asciiWwwAutolink;
    }
  }

  return {
    ext: modified ? { ...ext, text: nextText } : ext,
    replaced: modified,
  };
}

function patchFromMarkdownExtension(
  ext: FromMarkdownExtension
): FromMarkdownExtension {
  if (!ext.transforms || ext.transforms.length === 0) {
    return ext;
  }
  const hasGfmAutolinkTransform =
    ext.enter && "literalAutolink" in ext.enter;
  if (!hasGfmAutolinkTransform) {
    return ext;
  }
  return {
    ...ext,
    transforms: [transformAsciiAutolinkLiterals],
  };
}

/**
 * Remark plugin that must be registered **after** `remarkGfm`.
 * Replaces GFM's permissive URL autolink literal parser and transform with
 * strictly-ASCII versions that never swallow CJK punctuation or non-ASCII text.
 */
export function remarkAsciiAutolink(this: UnifiedProcessorLike): void {
  const data = this.data() as ProcessorDataLike;
  let hasGfmAutolinkHandlers = false;

  if (Array.isArray(data.fromMarkdownExtensions)) {
    data.fromMarkdownExtensions = data.fromMarkdownExtensions.map((entry) => {
      if (Array.isArray(entry)) {
        return entry.map((sub) => {
          const patched = patchFromMarkdownExtension(sub);
          if (sub.enter && "literalAutolink" in sub.enter) {
            hasGfmAutolinkHandlers = true;
          }
          return patched;
        });
      }
      if (entry.enter && "literalAutolink" in entry.enter) {
        hasGfmAutolinkHandlers = true;
      }
      return patchFromMarkdownExtension(entry);
    });
  }

  if (!hasGfmAutolinkHandlers) {
    return;
  }

  if (Array.isArray(data.micromarkExtensions)) {
    let replacedInPlace = false;
    data.micromarkExtensions = data.micromarkExtensions.map((ext) => {
      const res = replaceUrlAutolinkConstructsInPlace(ext);
      if (res.replaced) {
        replacedInPlace = true;
      }
      return res.ext;
    });
    if (!replacedInPlace) {
      data.micromarkExtensions.push({
        text: {
          72: asciiProtocolAutolink, // `H`
          104: asciiProtocolAutolink, // `h`
          87: asciiWwwAutolink, // `W`
          119: asciiWwwAutolink, // `w`
        },
      });
    }
  } else {
    data.micromarkExtensions = [
      {
        text: {
          72: asciiProtocolAutolink, // `H`
          104: asciiProtocolAutolink, // `h`
          87: asciiWwwAutolink, // `W`
          119: asciiWwwAutolink, // `w`
        },
      },
    ];
  }
}
