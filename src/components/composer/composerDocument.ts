import type { Locale } from "../../i18n";
import type { SkillDef } from "../../types";
import {
  formatSingleMention,
  parseUserMessageContent,
  tokenizeUserMessageBody,
} from "./mentionParser";
import { refreshMentionsFromEntities } from "./mentionReconcile";
import {
  mentionKey,
  type ComposerMention,
  type ComposerPrefill,
  type MentionLookupContext,
} from "./mentionTypes";

export type ComposerSegment =
  | { kind: "text"; text: string }
  | { kind: "mention"; mention: ComposerMention };

export interface ComposerSelection {
  /** Inclusive linear start offset (each character = 1, each mention chip = 1). */
  start: number;
  /** Exclusive linear end offset (`start <= end`, collapsed when `start === end`). */
  end: number;
}

export interface ComposerTriggerMatch {
  mode: "slash" | "mention";
  query: string;
  /** Linear start offset of `/` or `@`. */
  start: number;
  /** Linear end offset (active caret offset). */
  end: number;
}

export interface DocumentEditResult {
  segments: ComposerSegment[];
  cursor: number;
}

export function normalizeSegments(
  segments: ReadonlyArray<ComposerSegment>
): ComposerSegment[] {
  const out: ComposerSegment[] = [];
  for (const seg of segments) {
    if (seg.kind === "text") {
      if (!seg.text) continue;
      const last = out[out.length - 1];
      if (last && last.kind === "text") {
        last.text += seg.text;
      } else {
        out.push({ kind: "text", text: seg.text });
      }
    } else {
      out.push({ kind: "mention", mention: { ...seg.mention } });
    }
  }
  return out;
}

export function cloneSegments(
  segments: ReadonlyArray<ComposerSegment>
): ComposerSegment[] {
  return segments.map((seg) =>
    seg.kind === "text"
      ? { kind: "text", text: seg.text }
      : { kind: "mention", mention: { ...seg.mention } }
  );
}

export function getDocumentLength(
  segments: ReadonlyArray<ComposerSegment>
): number {
  let len = 0;
  for (const seg of segments) {
    len += seg.kind === "text" ? seg.text.length : 1;
  }
  return len;
}

export function getDocumentPlainText(
  segments: ReadonlyArray<ComposerSegment>
): string {
  let out = "";
  for (const seg of segments) {
    if (seg.kind === "text") out += seg.text;
  }
  return out;
}

export function getDocumentMentions(
  segments: ReadonlyArray<ComposerSegment>
): ComposerMention[] {
  const mentions: ComposerMention[] = [];
  for (const seg of segments) {
    if (seg.kind === "mention") {
      mentions.push(seg.mention);
    }
  }
  return mentions;
}

export function hasVisibleDocumentText(
  segments: ReadonlyArray<ComposerSegment>
): boolean {
  return segments.some(
    (seg) => seg.kind === "text" && seg.text.trim().length > 0
  );
}

export function isDocumentEmpty(
  segments: ReadonlyArray<ComposerSegment>
): boolean {
  return !segments.some(
    (seg) => seg.kind === "mention" || seg.text.trim().length > 0
  );
}

export function hasAnyDocumentNodes(
  segments: ReadonlyArray<ComposerSegment>
): boolean {
  return segments.some((seg) => seg.kind === "mention" || seg.text.length > 0);
}

export function clampSelection(
  segments: ReadonlyArray<ComposerSegment>,
  selection: ComposerSelection
): ComposerSelection {
  const max = getDocumentLength(segments);
  const a = Math.max(0, Math.min(max, Math.floor(selection.start)));
  const b = Math.max(0, Math.min(max, Math.floor(selection.end)));
  return a <= b ? { start: a, end: b } : { start: b, end: a };
}

/**
 * Slices a document at linear `[0, offset]` and `[offset, len]`.
 */
export function splitSegmentsAtOffset(
  segments: ReadonlyArray<ComposerSegment>,
  rawOffset: number
): { before: ComposerSegment[]; after: ComposerSegment[] } {
  const total = getDocumentLength(segments);
  const offset = Math.max(0, Math.min(total, rawOffset));
  const before: ComposerSegment[] = [];
  const after: ComposerSegment[] = [];
  let pos = 0;

  for (const seg of segments) {
    const segLen = seg.kind === "text" ? seg.text.length : 1;
    const segEnd = pos + segLen;
    if (segEnd <= offset) {
      before.push(
        seg.kind === "text"
          ? { kind: "text", text: seg.text }
          : { kind: "mention", mention: { ...seg.mention } }
      );
    } else if (pos >= offset) {
      after.push(
        seg.kind === "text"
          ? { kind: "text", text: seg.text }
          : { kind: "mention", mention: { ...seg.mention } }
      );
    } else if (seg.kind === "text") {
      const cut = offset - pos;
      const left = seg.text.slice(0, cut);
      const right = seg.text.slice(cut);
      if (left) before.push({ kind: "text", text: left });
      if (right) after.push({ kind: "text", text: right });
    }
    pos = segEnd;
  }

  return {
    before: normalizeSegments(before),
    after: normalizeSegments(after),
  };
}

export function extractSelectedSegments(
  segments: ReadonlyArray<ComposerSegment>,
  selection: ComposerSelection
): ComposerSegment[] {
  const { start, end } = clampSelection(segments, selection);
  if (start === end) return [];
  const { after } = splitSegmentsAtOffset(segments, start);
  const { before } = splitSegmentsAtOffset(after, end - start);
  return before;
}

export function replaceRangeWithSegments(
  segments: ReadonlyArray<ComposerSegment>,
  start: number,
  end: number,
  inserted: ReadonlyArray<ComposerSegment>
): DocumentEditResult {
  const clamped = clampSelection(segments, { start, end });
  const { before } = splitSegmentsAtOffset(segments, clamped.start);
  const { after } = splitSegmentsAtOffset(segments, clamped.end);
  const normalizedInsert = normalizeSegments(inserted);
  const next = normalizeSegments([...before, ...normalizedInsert, ...after]);
  return {
    segments: next,
    cursor: clamped.start + getDocumentLength(normalizedInsert),
  };
}

export function insertTextAtRange(
  segments: ReadonlyArray<ComposerSegment>,
  start: number,
  end: number,
  rawText: string
): DocumentEditResult {
  const text = rawText.replace(/\r\n?/g, "\n");
  return replaceRangeWithSegments(
    segments,
    start,
    end,
    text ? [{ kind: "text", text }] : []
  );
}

export function deleteRange(
  segments: ReadonlyArray<ComposerSegment>,
  start: number,
  end: number
): DocumentEditResult {
  return replaceRangeWithSegments(segments, start, end, []);
}

/**
 * Returns the mention segment immediately before `offset` if one sits directly
 * at the left boundary of the caret.
 */
export function getMentionImmediatelyBefore(
  segments: ReadonlyArray<ComposerSegment>,
  offset: number
): { segmentIndex: number; mention: ComposerMention; start: number } | null {
  if (offset <= 0) return null;
  let pos = 0;
  for (let i = 0; i < segments.length; i++) {
    const seg = segments[i];
    const segLen = seg.kind === "text" ? seg.text.length : 1;
    const segEnd = pos + segLen;
    if (segEnd === offset) {
      if (seg.kind === "mention") {
        return { segmentIndex: i, mention: seg.mention, start: pos };
      }
      return null;
    }
    if (segEnd > offset) return null;
    pos = segEnd;
  }
  return null;
}

/**
 * Returns the mention segment immediately after `offset` if one sits directly
 * at the right boundary of the caret.
 */
export function getMentionImmediatelyAfter(
  segments: ReadonlyArray<ComposerSegment>,
  offset: number
): { segmentIndex: number; mention: ComposerMention; end: number } | null {
  let pos = 0;
  for (let i = 0; i < segments.length; i++) {
    const seg = segments[i];
    const segLen = seg.kind === "text" ? seg.text.length : 1;
    if (pos === offset) {
      if (seg.kind === "mention") {
        return { segmentIndex: i, mention: seg.mention, end: pos + 1 };
      }
      return null;
    }
    if (pos > offset) return null;
    pos += segLen;
  }
  return null;
}

export function selectionIntersectsMention(
  segments: ReadonlyArray<ComposerSegment>,
  selection: ComposerSelection
): boolean {
  const { start, end } = clampSelection(segments, selection);
  if (start === end) return false;
  let pos = 0;
  for (const seg of segments) {
    const segLen = seg.kind === "text" ? seg.text.length : 1;
    const segEnd = pos + segLen;
    if (seg.kind === "mention" && pos < end && segEnd > start) {
      return true;
    }
    pos = segEnd;
  }
  return false;
}

/**
 * Handles atomic Backspace deletion for mention chips and selections overlapping chips.
 * Returns `null` when normal native text Backspace should proceed untouched.
 */
export function deleteBackwardAtSelection(
  segments: ReadonlyArray<ComposerSegment>,
  selection: ComposerSelection
): DocumentEditResult | null {
  const clamped = clampSelection(segments, selection);
  if (clamped.start !== clamped.end) {
    if (!selectionIntersectsMention(segments, clamped)) return null;
    return deleteRange(segments, clamped.start, clamped.end);
  }
  const beforeMention = getMentionImmediatelyBefore(segments, clamped.start);
  if (!beforeMention) return null;
  return deleteRange(segments, beforeMention.start, clamped.start);
}

/**
 * Handles atomic Forward Delete for mention chips and selections overlapping chips.
 * Returns `null` when normal native text Delete should proceed untouched.
 */
export function deleteForwardAtSelection(
  segments: ReadonlyArray<ComposerSegment>,
  selection: ComposerSelection
): DocumentEditResult | null {
  const clamped = clampSelection(segments, selection);
  if (clamped.start !== clamped.end) {
    if (!selectionIntersectsMention(segments, clamped)) return null;
    return deleteRange(segments, clamped.start, clamped.end);
  }
  const afterMention = getMentionImmediatelyAfter(segments, clamped.start);
  if (!afterMention) return null;
  return deleteRange(segments, clamped.start, afterMention.end);
}

function getFirstCharOfSegments(
  segments: ReadonlyArray<ComposerSegment>
): string | null {
  const first = segments[0];
  if (!first || first.kind !== "text" || !first.text) return null;
  return first.text[0];
}

function getLastCharOfSegments(
  segments: ReadonlyArray<ComposerSegment>
): string | null {
  const last = segments[segments.length - 1];
  if (!last || last.kind !== "text" || !last.text) return null;
  return last.text[last.text.length - 1];
}

const CLOSING_OR_INLINE_PUNCTUATION = /^[\s,，。！？；：、)）\]】}」》"']/;

/**
 * Inserts an inline mention chip replacing `[start, end]` (typically the active `@query` token).
 * Automatically adds a single trailing space when at end-of-input or before non-space/non-punctuation
 * text so typing flows immediately after the chip without words colliding.
 */
export function insertMentionAtRange(
  segments: ReadonlyArray<ComposerSegment>,
  start: number,
  end: number,
  mention: ComposerMention
): DocumentEditResult {
  const clamped = clampSelection(segments, { start, end });
  const { before } = splitSegmentsAtOffset(segments, clamped.start);
  const { after } = splitSegmentsAtOffset(segments, clamped.end);

  const nextChar = getFirstCharOfSegments(after);
  const needsTrailingSpace =
    nextChar === null || !CLOSING_OR_INLINE_PUNCTUATION.test(nextChar);

  const inserted: ComposerSegment[] = [{ kind: "mention", mention }];
  if (needsTrailingSpace) {
    inserted.push({ kind: "text", text: " " });
  }

  const next = normalizeSegments([...before, ...inserted, ...after]);
  return {
    segments: next,
    cursor: clamped.start + getDocumentLength(inserted),
  };
}

/**
 * Inserts `@` at the active cursor position (used by the toolbar `@` button),
 * adding a separating leading space only when directly preceded by non-whitespace text.
 */
export function insertAtTriggerAtSelection(
  segments: ReadonlyArray<ComposerSegment>,
  selection: ComposerSelection
): DocumentEditResult {
  const clamped = clampSelection(segments, selection);
  const { before } = splitSegmentsAtOffset(segments, clamped.start);
  const lastChar = getLastCharOfSegments(before);
  const needsLeadingSpace = lastChar !== null && !/\s/.test(lastChar);
  const token = needsLeadingSpace ? " @" : "@";
  return insertTextAtRange(segments, clamped.start, clamped.end, token);
}

/**
 * Inserts `/` to open the slash-skill palette while preserving any already-mounted
 * `@` mention chips (matching pre-inline behavior where mentions and slash input were independent).
 */
export function insertSlashTrigger(
  segments: ReadonlyArray<ComposerSegment>
): DocumentEditResult {
  const mentions = getDocumentMentions(segments);
  if (mentions.length === 0) {
    return {
      segments: [{ kind: "text", text: "/" }],
      cursor: 1,
    };
  }
  const built: ComposerSegment[] = [];
  for (let i = 0; i < mentions.length; i++) {
    if (i > 0) built.push({ kind: "text", text: " " });
    built.push({ kind: "mention", mention: { ...mentions[i] } });
  }
  built.push({ kind: "text", text: " /" });
  const next = normalizeSegments(built);
  return {
    segments: next,
    cursor: getDocumentLength(next),
  };
}

/**
 * Removes a mention chip by its segment index (from clicking its inline `×` button)
 * and cleans up a redundant double space left behind around the removed chip.
 */
export function removeMentionAtSegmentIndex(
  segments: ReadonlyArray<ComposerSegment>,
  segmentIndex: number
): DocumentEditResult {
  if (
    segmentIndex < 0 ||
    segmentIndex >= segments.length ||
    segments[segmentIndex].kind !== "mention"
  ) {
    return {
      segments: cloneSegments(segments),
      cursor: getDocumentLength(segments),
    };
  }

  let offsetBefore = 0;
  for (let i = 0; i < segmentIndex; i++) {
    const seg = segments[i];
    offsetBefore += seg.kind === "text" ? seg.text.length : 1;
  }

  const before = cloneSegments(segments.slice(0, segmentIndex));
  const after = cloneSegments(segments.slice(segmentIndex + 1));

  // Collapse a redundant space when removing a chip cleanly (e.g. "a [chip] b" -> "a b", "[chip] b" -> "b")
  const prevSeg = before[before.length - 1];
  const nextSeg = after[0];
  if (before.length === 0 && nextSeg?.kind === "text" && nextSeg.text.startsWith(" ")) {
    nextSeg.text = nextSeg.text.slice(1);
  } else if (
    prevSeg?.kind === "text" &&
    prevSeg.text.endsWith(" ") &&
    nextSeg?.kind === "text" &&
    nextSeg.text.startsWith(" ")
  ) {
    nextSeg.text = nextSeg.text.slice(1);
  }

  const next = normalizeSegments([...before, ...after]);
  return {
    segments: next,
    cursor: Math.min(offsetBefore, getDocumentLength(next)),
  };
}

export function removeMentionByKeyFromSegments(
  segments: ReadonlyArray<ComposerSegment>,
  key: string
): DocumentEditResult {
  const idx = segments.findIndex(
    (seg) => seg.kind === "mention" && mentionKey(seg.mention) === key
  );
  if (idx < 0) {
    return {
      segments: cloneSegments(segments),
      cursor: getDocumentLength(segments),
    };
  }
  return removeMentionAtSegmentIndex(segments, idx);
}

/**
 * Cursor-aware trigger detector for `/` slash commands and `@` entity mentions.
 * Works anywhere in the text flow (start, middle, end, or right after another mention chip).
 */
export function findActiveTrigger(
  segments: ReadonlyArray<ComposerSegment>,
  cursorOffset: number,
  selectedSkill: SkillDef | null
): ComposerTriggerMatch | null {
  const normalized = normalizeSegments(segments);
  const totalLen = getDocumentLength(normalized);
  const caret = Math.max(0, Math.min(totalLen, cursorOffset));

  // Slash command triggers when no skill is mounted and all non-mention content
  // consists solely of whitespace plus a single `/query` token at the caret.
  if (!selectedSkill) {
    let pos = 0;
    for (let i = 0; i < normalized.length; i++) {
      const seg = normalized[i];
      const segLen = seg.kind === "text" ? seg.text.length : 1;
      const segEnd = pos + segLen;
      if (seg.kind === "text" && caret > pos && caret <= segEnd) {
        const otherHasNonWhitespace = normalized.some(
          (other, idx) =>
            idx !== i && other.kind === "text" && other.text.trim().length > 0
        );
        if (!otherHasNonWhitespace) {
          const slashMatch = seg.text.match(/^(\s*)(\/[^\s/]*)(\s*)$/);
          if (slashMatch) {
            const slashStart = pos + slashMatch[1].length;
            const slashEnd = slashStart + slashMatch[2].length;
            if (caret >= slashStart + 1 && caret <= slashEnd) {
              return {
                mode: "slash",
                query: seg.text
                  .slice(slashMatch[1].length + 1, caret - pos)
                  .toLowerCase(),
                start: slashStart,
                end: slashEnd,
              };
            }
          }
        }
        break;
      }
      pos = segEnd;
    }
  }

  // Locate the text segment containing `caret` (ending at or spanning `caret`).
  let pos = 0;
  for (let i = 0; i < normalized.length; i++) {
    const seg = normalized[i];
    const segLen = seg.kind === "text" ? seg.text.length : 1;
    const segEnd = pos + segLen;
    if (seg.kind === "text" && caret > pos && caret <= segEnd) {
      const textBeforeCaret = seg.text.slice(0, caret - pos);
      // Since normalizeSegments merges adjacent text segments, `^` in this segment
      // is guaranteed to be either document start or immediately after a mention chip.
      // Exclude ASCII email/path characters (`[a-zA-Z0-9._/-]`) before `@` so emails
      // like `dev@foo.io` and scoped paths like `node_modules/@types` never false-trigger,
      // while whitespace, punctuation, and CJK text like `请看@agent` trigger naturally.
      const match = textBeforeCaret.match(/(^|[^a-zA-Z0-9._/-])@([^\s@]*)$/);
      if (match) {
        const query = match[2];
        const atPosInSeg = textBeforeCaret.length - query.length - 1;
        return {
          mode: "mention",
          query: query.toLowerCase(),
          start: pos + atPosInSeg,
          end: caret,
        };
      }
      return null;
    }
    pos = segEnd;
  }

  return null;
}

/**
 * Updates inline mention labels/subtitles live when entities are renamed elsewhere.
 */
export function refreshSegmentsFromEntities(
  segments: ReadonlyArray<ComposerSegment>,
  context: MentionLookupContext
): ComposerSegment[] {
  const existingMentions = getDocumentMentions(segments);
  if (existingMentions.length === 0) return segments as ComposerSegment[];
  const refreshed = refreshMentionsFromEntities(existingMentions, context);
  if (refreshed === existingMentions) return segments as ComposerSegment[];

  let cursor = 0;
  return segments.map((seg) => {
    if (seg.kind === "mention") {
      return { kind: "mention", mention: refreshed[cursor++] };
    }
    return seg;
  });
}

const OPENING_OR_SPACE_END = /[\s(（[【{「《"'、，,]$/;

/**
 * Serializes structured inline segments into a clean natural-language payload
 * that Master understands natively AND guarantees unambiguous token boundaries
 * so `parseUserMessageContent` / `tokenizeUserMessageBody` round-trip every
 * inline mention chip cleanly in user chat bubbles.
 */
export function serializeComposerSegments(
  segments: ReadonlyArray<ComposerSegment>,
  locale: Locale
): string {
  const normalized = normalizeSegments(segments);
  let out = "";

  for (let i = 0; i < normalized.length; i++) {
    const seg = normalized[i];
    if (seg.kind === "text") {
      out += seg.text;
      continue;
    }

    const formatted = formatSingleMention(seg.mention, locale);
    const prevSeg = normalized[i - 1];
    if (out.length > 0) {
      const prevWasMention = prevSeg?.kind === "mention";
      if (prevWasMention || !OPENING_OR_SPACE_END.test(out)) {
        out += " ";
      }
    }

    out += formatted;

    const nextSeg = normalized[i + 1];
    if (nextSeg && nextSeg.kind === "text" && nextSeg.text.length > 0) {
      if (!CLOSING_OR_INLINE_PUNCTUATION.test(nextSeg.text)) {
        out += " ";
      }
    }
  }

  return out.trim();
}

/**
 * Reconstructs inline segments from a legacy `(mentions, text)` draft snapshot
 * (e.g., cancel-and-restore compatibility or prefill).
 */
export function segmentsFromLegacyDraft(
  mentions: ReadonlyArray<ComposerMention>,
  text: string
): ComposerSegment[] {
  const segs: ComposerSegment[] = [];
  for (let i = 0; i < mentions.length; i++) {
    if (i > 0) segs.push({ kind: "text", text: " " });
    segs.push({ kind: "mention", mention: { ...mentions[i] } });
  }
  const trimmedLeading = text.trimStart();
  if (segs.length > 0 && trimmedLeading) {
    segs.push({ kind: "text", text: " " });
    segs.push({ kind: "text", text: trimmedLeading });
  } else if (segs.length > 0 && text.length === 0) {
    segs.push({ kind: "text", text: " " });
  } else if (text) {
    segs.push({ kind: "text", text });
  }
  return normalizeSegments(segs);
}

function mentionAlreadyInSegments(
  segments: ReadonlyArray<ComposerSegment>,
  item: ComposerMention
): boolean {
  const key = mentionKey(item);
  const normLabel = item.label.trim().toLowerCase();
  const normSub = (item.subtitle ?? "").trim().toLowerCase();
  return segments.some(
    (seg) =>
      seg.kind === "mention" &&
      (mentionKey(seg.mention) === key ||
        (seg.mention.kind === item.kind &&
          seg.mention.label.trim().toLowerCase() === normLabel &&
          (seg.mention.subtitle ?? "").trim().toLowerCase() === normSub))
  );
}

export interface AppliedPrefillResult {
  segments: ComposerSegment[];
  cursor: number;
  matchedSkillId: string | null;
}

/**
 * Applies structured `ComposerPrefill` (task/project/team quote) or plain-text
 * prompt template directly into inline `ComposerSegment[]` without duplicates.
 */
export function applyPrefillToSegments(
  currentSegments: ReadonlyArray<ComposerSegment>,
  prefill: string | ComposerPrefill,
  context: MentionLookupContext,
  skills: Array<{ id: string; cmd: string }>
): AppliedPrefillResult {
  const current = normalizeSegments(currentSegments);

  if (typeof prefill !== "string") {
    const trimmedText = prefill.text?.trim() ?? "";
    const matchedSkill = prefill.skillId
      ? skills.find(
          (s) => s.id.toLowerCase() === prefill.skillId!.toLowerCase()
        ) ?? null
      : null;

    if (prefill.replaceInput) {
      const baseMentions = prefill.replaceProjectMentions
        ? getDocumentMentions(current).filter((m) => m.kind !== "project")
        : getDocumentMentions(current);
      const mergedMentions: ComposerMention[] = [...baseMentions];
      for (const mention of prefill.mentions ?? []) {
        const key = mentionKey(mention);
        const normLabel = mention.label.trim().toLowerCase();
        const normSub = (mention.subtitle ?? "").trim().toLowerCase();
        const exists = mergedMentions.some(
          (m) =>
            mentionKey(m) === key ||
            (m.kind === mention.kind &&
              m.label.trim().toLowerCase() === normLabel &&
              (m.subtitle ?? "").trim().toLowerCase() === normSub)
        );
        if (!exists) mergedMentions.push({ ...mention });
      }
      const next = segmentsFromLegacyDraft(mergedMentions, prefill.text ?? "");
      return {
        segments: next,
        cursor: getDocumentLength(next),
        matchedSkillId: matchedSkill?.id ?? null,
      };
    }

    let baseSegments = current;
    if (prefill.replaceProjectMentions) {
      for (let i = baseSegments.length - 1; i >= 0; i--) {
        const seg = baseSegments[i];
        if (seg.kind === "mention" && seg.mention.kind === "project") {
          baseSegments = removeMentionAtSegmentIndex(baseSegments, i).segments;
        }
      }
    }

    const appended: ComposerSegment[] = [...baseSegments];
    for (const mention of prefill.mentions ?? []) {
      if (mentionAlreadyInSegments(appended, mention)) continue;
      const last = appended[appended.length - 1];
      if (last) {
        if (last.kind === "mention" || !/\s$/.test(last.text)) {
          appended.push({ kind: "text", text: " " });
        }
      }
      appended.push({ kind: "mention", mention: { ...mention } });
      appended.push({ kind: "text", text: " " });
    }

    if (trimmedText) {
      const last = appended[appended.length - 1];
      if (last) {
        if (last.kind === "mention" || !/\s$/.test(last.text)) {
          appended.push({ kind: "text", text: " " });
        }
      }
      appended.push({ kind: "text", text: trimmedText });
    }

    const next = normalizeSegments(appended);
    return {
      segments: next,
      cursor: getDocumentLength(next),
      matchedSkillId: matchedSkill?.id ?? null,
    };
  }

  const parsed = parseUserMessageContent(prefill, context);
  const matchedSkill = parsed.skillCmd
    ? skills.find(
        (s) => s.cmd.toLowerCase() === parsed.skillCmd!.toLowerCase()
      ) ?? null
    : null;

  const tokenizedBody = parsed.body
    ? tokenizeUserMessageBody(parsed.body, context)
    : [];
  const hasInlineBodyMentions = tokenizedBody.some(
    (seg) => seg.kind === "mention"
  );

  if (
    (parsed.mentions.length > 0 || hasInlineBodyMentions) &&
    (!parsed.skillCmd || matchedSkill)
  ) {
    const built: ComposerSegment[] = [...current];
    for (const m of parsed.mentions) {
      if (mentionAlreadyInSegments(built, m)) continue;
      const last = built[built.length - 1];
      if (last && (last.kind === "mention" || !/\s$/.test(last.text))) {
        built.push({ kind: "text", text: " " });
      }
      built.push({ kind: "mention", mention: { ...m } });
      built.push({ kind: "text", text: " " });
    }

    if (tokenizedBody.length > 0) {
      const last = built[built.length - 1];
      if (last && (last.kind === "mention" || !/\s$/.test(last.text))) {
        built.push({ kind: "text", text: " " });
      }
      for (const seg of tokenizedBody) {
        if (seg.kind === "text") {
          built.push({ kind: "text", text: seg.text });
        } else {
          built.push({ kind: "mention", mention: { ...seg.mention } });
        }
      }
    }

    const next = normalizeSegments(built);
    return {
      segments: next,
      cursor: getDocumentLength(next),
      matchedSkillId: matchedSkill?.id ?? null,
    };
  }

  if (matchedSkill) {
    const existingMentions = getDocumentMentions(current);
    let next: ComposerSegment[];
    if (existingMentions.length > 0) {
      if (parsed.body) {
        const built: ComposerSegment[] = [...current];
        const last = built[built.length - 1];
        if (last && (last.kind === "mention" || !/\s$/.test(last.text))) {
          built.push({ kind: "text", text: " " });
        }
        built.push({ kind: "text", text: parsed.body });
        next = normalizeSegments(built);
      } else {
        next = current;
      }
    } else {
      next = parsed.body
        ? normalizeSegments([{ kind: "text", text: parsed.body }])
        : [];
    }
    return {
      segments: next,
      cursor: getDocumentLength(next),
      matchedSkillId: matchedSkill.id,
    };
  }

  const next = prefill ? normalizeSegments([{ kind: "text", text: prefill }]) : [];
  return {
    segments: next,
    cursor: getDocumentLength(next),
    matchedSkillId: null,
  };
}
