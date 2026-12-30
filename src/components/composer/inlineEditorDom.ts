import { MENTION_VISUAL_CONFIG } from "./MentionChip";
import {
  clampSelection,
  getDocumentLength,
  normalizeSegments,
  type ComposerSegment,
  type ComposerSelection,
} from "./composerDocument";
import {
  mentionKey,
  type ComposerMention,
  type MentionEntityKind,
} from "./mentionTypes";

export const BATON_SEGMENTS_MIME = "application/x-baton-composer-segments";

export interface InlineChipLabels {
  badgeProject: string;
  badgeTeam: string;
  badgeTask: string;
  removeMentionTitle: string;
}

const SVG_NS = "http://www.w3.org/2000/svg";

function createSvgIcon(
  doc: Document,
  kind: MentionEntityKind | "remove",
  className: string
): SVGSVGElement {
  const svg = doc.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("class", className);

  const add = (tag: string, attrs: Record<string, string>) => {
    const el = doc.createElementNS(SVG_NS, tag);
    for (const [k, v] of Object.entries(attrs)) {
      el.setAttribute(k, v);
    }
    svg.appendChild(el);
  };

  if (kind === "project") {
    // Matches lucide FolderGit2
    add("path", {
      d: "M9 20H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H20a2 2 0 0 1 2 2v5",
    });
    add("circle", { cx: "13", cy: "12", r: "2" });
    add("path", { d: "M18 19c-2.8 0-5-2.2-5-5v8" });
    add("circle", { cx: "20", cy: "19", r: "2" });
  } else if (kind === "team") {
    // Matches lucide Users
    add("path", { d: "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" });
    add("circle", { cx: "9", cy: "7", r: "4" });
    add("path", { d: "M22 21v-2a4 4 0 0 0-3-3.87" });
    add("path", { d: "M16 3.13a4 4 0 0 1 0 7.75" });
  } else if (kind === "task") {
    // Matches lucide ListTodo
    add("rect", { x: "3", y: "5", width: "6", height: "6", rx: "1" });
    add("path", { d: "m3 17 2 2 4-4" });
    add("path", { d: "M13 6h8" });
    add("path", { d: "M13 12h8" });
    add("path", { d: "M13 18h8" });
  } else {
    // Matches lucide X
    add("path", { d: "M18 6 6 18" });
    add("path", { d: "m6 6 12 12" });
  }

  return svg;
}

function formatMentionTooltip(
  mention: ComposerMention,
  labels: InlineChipLabels
): string {
  const kindLabel =
    mention.kind === "project"
      ? labels.badgeProject
      : mention.kind === "team"
      ? labels.badgeTeam
      : labels.badgeTask;
  return mention.subtitle
    ? `${kindLabel} · ${mention.label} (${mention.subtitle})`
    : `${kindLabel} · ${mention.label}`;
}

export function createMentionChipElement(
  doc: Document,
  mention: ComposerMention,
  segIndex: number,
  labels: InlineChipLabels
): HTMLSpanElement {
  const visual = MENTION_VISUAL_CONFIG[mention.kind];
  const key = mentionKey(mention);

  const chip = doc.createElement("span");
  chip.contentEditable = "false";
  chip.draggable = false;
  chip.dataset.mentionChip = "true";
  chip.dataset.mentionKey = key;
  chip.dataset.mentionKind = mention.kind;
  chip.dataset.mentionSegIdx = String(segIndex);
  chip.title = formatMentionTooltip(mention, labels);
  chip.className = `inline-flex items-center gap-1 align-middle mx-0.5 pl-1.5 pr-1 py-[1px] rounded-md border text-[12px] leading-[1.35] max-w-[260px] select-none ${visual.composerPill}`;

  chip.appendChild(
    createSvgIcon(doc, mention.kind, `w-3 h-3 shrink-0 ${visual.composerIcon}`)
  );

  const labelEl = doc.createElement("span");
  labelEl.dataset.mentionLabel = "true";
  labelEl.className = "font-medium truncate max-w-[160px]";
  labelEl.textContent = mention.label;
  chip.appendChild(labelEl);

  if (mention.subtitle) {
    const subEl = doc.createElement("span");
    subEl.dataset.mentionSub = "true";
    subEl.className = `text-[10.5px] truncate max-w-[80px] ${visual.composerSub}`;
    subEl.textContent = `· ${mention.subtitle}`;
    chip.appendChild(subEl);
  }

  const removeBtn = doc.createElement("button");
  removeBtn.type = "button";
  removeBtn.tabIndex = -1;
  removeBtn.dataset.mentionRemove = "true";
  removeBtn.dataset.mentionKey = key;
  removeBtn.dataset.mentionSegIdx = String(segIndex);
  removeBtn.title = labels.removeMentionTitle;
  removeBtn.setAttribute("aria-label", labels.removeMentionTitle);
  removeBtn.className = `ml-0.5 p-[1px] rounded transition-colors cursor-pointer ${visual.composerRemove}`;
  removeBtn.appendChild(createSvgIcon(doc, "remove", "w-2.5 h-2.5"));
  chip.appendChild(removeBtn);

  return chip;
}

const BLOCK_TAGS = new Set(["DIV", "P", "LI", "BLOCKQUOTE"]);

function isMentionChipEl(node: Node): boolean {
  return (
    node.nodeType === 1 &&
    (node as HTMLElement).dataset?.mentionChip === "true"
  );
}

function isSentinelBr(node: Node): boolean {
  return (
    node.nodeType === 1 &&
    (node as HTMLElement).tagName === "BR" &&
    (node as HTMLElement).dataset?.editorSentinel === "true"
  );
}

function isOnlyEmptyEditorBr(root: HTMLElement): boolean {
  return (
    root.childNodes.length === 1 &&
    root.childNodes[0].nodeType === 1 &&
    ((root.childNodes[0] as HTMLElement).tagName === "BR" ||
      (BLOCK_TAGS.has((root.childNodes[0] as HTMLElement).tagName) &&
        root.childNodes[0].childNodes.length === 1 &&
        root.childNodes[0].childNodes[0].nodeType === 1 &&
        (root.childNodes[0].childNodes[0] as HTMLElement).tagName === "BR"))
  );
}

function isValidTrailingSentinelBr(root: HTMLElement, index: number): boolean {
  const children = root.childNodes;
  if (index !== children.length - 1 || index === 0) return false;
  if (!isSentinelBr(children[index])) return false;
  const prev = children[index - 1];
  return prev.nodeType === 3 && (prev as Text).data.endsWith("\n");
}

function endsWithEmittedNewline(segments: ReadonlyArray<ComposerSegment>): boolean {
  for (let i = segments.length - 1; i >= 0; i--) {
    const seg = segments[i];
    if (seg.kind === "mention") return false;
    if (seg.text.length > 0) return seg.text.endsWith("\n");
  }
  return false;
}

/**
 * Returns true if the `contenteditable` root contains browser-inserted non-canonical DOM
 * (such as `<div>`/`<p>` block wrappers, rich-text formatting elements like `<b>`/`<i>`/`<span>`,
 * non-sentinel `<br>` tags, or a misplaced/stale sentinel `<br>`) that should be re-normalized
 * to flat `[Text, Chip]` children.
 */
export function hasNonCanonicalDomNodes(root: HTMLElement): boolean {
  const children = root.childNodes;
  for (let i = 0; i < children.length; i++) {
    const child = children[i];
    if (child.nodeType === 3) continue;
    if (child.nodeType !== 1) return true;
    const el = child as HTMLElement;
    if (isMentionChipEl(el)) continue;
    if (isValidTrailingSentinelBr(root, i)) continue;
    return true;
  }
  return false;
}

/**
 * Reconciles the trailing sentinel `<br data-editor-sentinel="true">` in place
 * without rebuilding text nodes or disturbing caret / native undo history:
 * - Removes a stale sentinel once the preceding text no longer ends with `\n`.
 * - Appends a sentinel if a canonical root's last text node now ends with `\n`
 *   (e.g. after deleting the last character on line 2).
 */
export function reconcileTrailingSentinelBr(root: HTMLElement): void {
  const children = root.childNodes;
  if (children.length === 0) return;

  const last = children[children.length - 1];
  if (last.nodeType === 1 && isSentinelBr(last)) {
    const prev = children.length >= 2 ? children[children.length - 2] : null;
    const needsSentinel =
      prev !== null && prev.nodeType === 3 && (prev as Text).data.endsWith("\n");
    if (!needsSentinel) {
      root.removeChild(last);
    }
    return;
  }

  if (last.nodeType === 3 && (last as Text).data.endsWith("\n")) {
    const sentinel = root.ownerDocument.createElement("br");
    sentinel.dataset.editorSentinel = "true";
    root.appendChild(sentinel);
  }
}

export interface EditorDomReadResult {
  segments: ComposerSegment[];
  selection: ComposerSelection;
}

/**
 * Reads structured `ComposerSegment[]` and linear `ComposerSelection` from a
 * `contenteditable` root in a single DOM traversal. Never re-parses chip innerText;
 * restores authoritative `ComposerMention` records from `mentionRegistry`.
 */
export function readEditorDomState(
  root: HTMLElement,
  mentionRegistry: ReadonlyMap<string, ComposerMention>,
  fallbackSelection?: ComposerSelection
): EditorDomReadResult {
  const rawSegments: ComposerSegment[] = [];
  let linearPos = 0;

  const win = root.ownerDocument.defaultView;
  const domSel = win?.getSelection() ?? null;
  let activeRange: Range | null = null;
  if (domSel && domSel.rangeCount > 0) {
    const r = domSel.getRangeAt(0);
    if (root.contains(r.startContainer) && root.contains(r.endContainer)) {
      activeRange = r;
    }
  }

  let selStart: number | null = null;
  let selEnd: number | null = null;

  const recordBoundary = (container: Node, childOffset: number) => {
    if (!activeRange) return;
    if (
      selStart === null &&
      activeRange.startContainer === container &&
      activeRange.startOffset === childOffset
    ) {
      selStart = linearPos;
    }
    if (
      selEnd === null &&
      activeRange.endContainer === container &&
      activeRange.endOffset === childOffset
    ) {
      selEnd = linearPos;
    }
  };

  const pushText = (text: string) => {
    if (!text) return;
    rawSegments.push({ kind: "text", text });
    linearPos += text.length;
  };

  // Detect a browser-auto-inserted lone `<br>` or `<div><br></div>` inside an otherwise empty editor.
  const isOnlyEmptyBr = isOnlyEmptyEditorBr(root);

  let hasEmittedBlockOrContent = false;

  const walkChildren = (container: Node) => {
    const children = container.childNodes;
    for (let i = 0; i < children.length; i++) {
      recordBoundary(container, i);
      const child = children[i];

      if (child.nodeType === 3) {
        const raw = (child as Text).data.replace(/\u00A0/g, " ");
        const startOfText = linearPos;
        if (activeRange) {
          if (selStart === null && activeRange.startContainer === child) {
            selStart =
              startOfText + Math.min(activeRange.startOffset, raw.length);
          }
          if (selEnd === null && activeRange.endContainer === child) {
            selEnd = startOfText + Math.min(activeRange.endOffset, raw.length);
          }
        }
        if (raw) {
          hasEmittedBlockOrContent = true;
          pushText(raw);
        }
        continue;
      }

      if (child.nodeType !== 1) continue;
      const el = child as HTMLElement;

      if (isMentionChipEl(el)) {
        const chipStart = linearPos;
        const key = el.dataset.mentionKey ?? "";
        const mention = mentionRegistry.get(key);
        if (mention) {
          hasEmittedBlockOrContent = true;
          rawSegments.push({ kind: "mention", mention: { ...mention } });
          linearPos += 1;
        }
        if (activeRange) {
          if (selStart === null && el.contains(activeRange.startContainer)) {
            selStart =
              activeRange.startOffset === 0 ? chipStart : linearPos;
          }
          if (selEnd === null && el.contains(activeRange.endContainer)) {
            selEnd = activeRange.endOffset === 0 ? chipStart : linearPos;
          }
        }
        continue;
      }

      if (el.tagName === "BR") {
        if (!isSentinelBr(el) && !isOnlyEmptyBr) {
          // Inside a block wrapper (`<div><br></div>` or trailing `<br>`), the block itself
          // carries the line break so the placeholder `<br>` does not emit an extra `\n`.
          // At the `root` level, browsers also append a trailing placeholder `<br>` right
          // after a line-breaking `<br>` or `\n` (e.g. `[Text("a"), <br>, <br>]`) so an
          // empty trailing line stays focusable — skip that placeholder to avoid `\n\n`.
          const isTrailingPlaceholderBr =
            i === children.length - 1 &&
            (container !== root || endsWithEmittedNewline(rawSegments));
          if (!isTrailingPlaceholderBr) {
            hasEmittedBlockOrContent = true;
            pushText("\n");
          }
        }
        continue;
      }

      if (BLOCK_TAGS.has(el.tagName)) {
        if (hasEmittedBlockOrContent) {
          pushText("\n");
        }
        hasEmittedBlockOrContent = true;
        walkChildren(el);
        continue;
      }

      walkChildren(el);
    }
    recordBoundary(container, children.length);
  };

  walkChildren(root);

  const segments = normalizeSegments(rawSegments);
  const totalLen = getDocumentLength(segments);
  const resolvedStart =
    selStart ?? fallbackSelection?.start ?? totalLen;
  const resolvedEnd =
    selEnd ?? fallbackSelection?.end ?? resolvedStart;

  return {
    segments,
    selection: clampSelection(segments, {
      start: resolvedStart,
      end: resolvedEnd,
    }),
  };
}

interface DomPoint {
  node: Node;
  offset: number;
}

function resolveLinearOffsetToDomPoint(
  root: HTMLElement,
  targetOffset: number
): DomPoint {
  const clampedTarget = Math.max(0, targetOffset);
  const isOnlyEmptyBr = isOnlyEmptyEditorBr(root);
  let pos = 0;
  let hasEmittedBlockOrContent = false;
  let lastEmittedEndsWithNewline = false;
  let resolved: DomPoint | null = null;
  let lastValidPoint: DomPoint = { node: root, offset: 0 };

  const walk = (container: Node) => {
    const children = container.childNodes;
    for (let i = 0; i < children.length; i++) {
      if (resolved) return;
      const child = children[i];

      if (child.nodeType === 3) {
        const textData = (child as Text).data;
        const len = textData.length;
        if (clampedTarget <= pos + len) {
          resolved = {
            node: child,
            offset: Math.max(0, clampedTarget - pos),
          };
          return;
        }
        if (len > 0) {
          hasEmittedBlockOrContent = true;
          lastEmittedEndsWithNewline = textData.endsWith("\n");
        }
        pos += len;
        lastValidPoint = { node: child, offset: len };
        continue;
      }

      if (child.nodeType !== 1) continue;
      const el = child as HTMLElement;

      if (isMentionChipEl(el)) {
        if (clampedTarget <= pos) {
          resolved = { node: container, offset: i };
          return;
        }
        hasEmittedBlockOrContent = true;
        lastEmittedEndsWithNewline = false;
        pos += 1;
        const next = children[i + 1];
        const afterPoint: DomPoint =
          next && next.nodeType === 3
            ? { node: next, offset: 0 }
            : { node: container, offset: i + 1 };
        lastValidPoint = afterPoint;
        if (clampedTarget === pos) {
          resolved = afterPoint;
          return;
        }
        continue;
      }

      if (el.tagName === "BR") {
        if (isSentinelBr(el) || isOnlyEmptyBr) {
          if (clampedTarget <= pos) {
            resolved =
              lastValidPoint.node.nodeType === 3
                ? lastValidPoint
                : { node: container, offset: i };
            return;
          }
          continue;
        }
        const isTrailingPlaceholderBr =
          i === children.length - 1 &&
          (container !== root || lastEmittedEndsWithNewline);
        if (isTrailingPlaceholderBr) {
          if (clampedTarget <= pos) {
            resolved = { node: container, offset: i };
            return;
          }
          lastValidPoint = { node: container, offset: i };
          continue;
        }
        if (clampedTarget <= pos) {
          resolved = { node: container, offset: i };
          return;
        }
        hasEmittedBlockOrContent = true;
        lastEmittedEndsWithNewline = true;
        pos += 1;
        lastValidPoint = { node: container, offset: i + 1 };
        if (clampedTarget === pos) {
          resolved = { node: container, offset: i + 1 };
          return;
        }
        continue;
      }

      if (BLOCK_TAGS.has(el.tagName)) {
        if (hasEmittedBlockOrContent) {
          if (clampedTarget <= pos) {
            resolved = lastValidPoint;
            return;
          }
          pos += 1;
          lastEmittedEndsWithNewline = true;
        }
        hasEmittedBlockOrContent = true;
        if (clampedTarget === pos) {
          const first = el.childNodes[0];
          resolved =
            first && first.nodeType === 3
              ? { node: first, offset: 0 }
              : { node: el, offset: 0 };
          return;
        }
        lastValidPoint = { node: el, offset: 0 };
        walk(el);
        continue;
      }

      walk(el);
    }
  };

  walk(root);
  return resolved ?? lastValidPoint;
}

export function setEditorDomSelection(
  root: HTMLElement,
  selection: ComposerSelection
): void {
  const win = root.ownerDocument.defaultView;
  const domSel = win?.getSelection();
  if (!domSel) return;

  const start = Math.min(selection.start, selection.end);
  const end = Math.max(selection.start, selection.end);

  const startPoint = resolveLinearOffsetToDomPoint(root, start);
  const endPoint =
    start === end ? startPoint : resolveLinearOffsetToDomPoint(root, end);

  const range = root.ownerDocument.createRange();
  range.setStart(startPoint.node, startPoint.offset);
  range.setEnd(endPoint.node, endPoint.offset);
  domSel.removeAllRanges();
  domSel.addRange(range);
}

function scrollSelectionIntoView(root: HTMLElement): void {
  if (
    typeof root.getBoundingClientRect !== "function" ||
    root.scrollHeight <= root.clientHeight
  ) {
    return;
  }
  const win = root.ownerDocument.defaultView;
  const domSel = win?.getSelection();
  if (!domSel || domSel.rangeCount === 0) return;

  const range = domSel.getRangeAt(0);
  if (!root.contains(range.endContainer)) return;

  const caretRange =
    typeof range.cloneRange === "function" ? range.cloneRange() : range;
  if (typeof caretRange.collapse === "function") {
    caretRange.collapse(false);
  }

  let caretRect =
    typeof caretRange.getBoundingClientRect === "function"
      ? caretRange.getBoundingClientRect()
      : null;

  // Collapsed ranges at the end of a trailing `\n` text node can report a zero rect
  // in WebKit/Blink; fall back to the trailing sentinel `<br>` rect when present.
  if (
    !caretRect ||
    (caretRect.height === 0 && caretRect.top === 0 && caretRect.bottom === 0)
  ) {
    const lastChild = root.lastChild;
    if (
      lastChild &&
      lastChild.nodeType === 1 &&
      isSentinelBr(lastChild) &&
      typeof (lastChild as HTMLElement).getBoundingClientRect === "function"
    ) {
      caretRect = (lastChild as HTMLElement).getBoundingClientRect();
    }
  }

  const rootRect = root.getBoundingClientRect();
  if (
    !caretRect ||
    (caretRect.height === 0 && caretRect.top === 0 && caretRect.bottom === 0)
  ) {
    root.scrollTop = root.scrollHeight;
    return;
  }

  const pad = 6;
  if (caretRect.bottom > rootRect.bottom - pad) {
    root.scrollTop += caretRect.bottom - (rootRect.bottom - pad);
  } else if (caretRect.top < rootRect.top + pad) {
    root.scrollTop -= rootRect.top + pad - caretRect.top;
  }
}

/**
 * Renders normalized `ComposerSegment[]` imperatively into `root` and optionally
 * restores DOM `Selection` at `selection`.
 */
export function writeEditorDomState(
  root: HTMLElement,
  segments: ReadonlyArray<ComposerSegment>,
  selection: ComposerSelection | null,
  labels: InlineChipLabels
): void {
  const doc = root.ownerDocument;
  const normalized = normalizeSegments(segments);
  const fragment = doc.createDocumentFragment();

  for (let i = 0; i < normalized.length; i++) {
    const seg = normalized[i];
    if (seg.kind === "text") {
      fragment.appendChild(doc.createTextNode(seg.text));
    } else {
      fragment.appendChild(createMentionChipElement(doc, seg.mention, i, labels));
    }
  }

  const last = normalized[normalized.length - 1];
  if (last && last.kind === "text" && last.text.endsWith("\n")) {
    const sentinel = doc.createElement("br");
    sentinel.dataset.editorSentinel = "true";
    fragment.appendChild(sentinel);
  }

  if (typeof root.replaceChildren === "function") {
    root.replaceChildren(fragment);
  } else {
    while (root.firstChild) root.removeChild(root.firstChild);
    root.appendChild(fragment);
  }

  if (selection) {
    setEditorDomSelection(root, clampSelection(normalized, selection));
    scrollSelectionIntoView(root);
  }
}

/**
 * Updates inline mention chip labels/subtitles in place (e.g. when a task/team is renamed
 * while the user is typing) without touching text nodes, caret, or active IME composition.
 * Returns `true` if all chips matched DOM order and were patched in place.
 */
export function patchMentionChipsInDom(
  root: HTMLElement,
  segments: ReadonlyArray<ComposerSegment>,
  labels: InlineChipLabels
): boolean {
  const normalized = normalizeSegments(segments);
  const mentionEntries: Array<{ index: number; mention: ComposerMention }> = [];
  for (let i = 0; i < normalized.length; i++) {
    const seg = normalized[i];
    if (seg.kind === "mention") {
      mentionEntries.push({ index: i, mention: seg.mention });
    }
  }

  const chipEls = root.querySelectorAll<HTMLElement>('[data-mention-chip="true"]');
  if (chipEls.length !== mentionEntries.length) return false;

  for (let i = 0; i < mentionEntries.length; i++) {
    const { index, mention } = mentionEntries[i];
    const chip = chipEls[i];
    const key = mentionKey(mention);
    if (chip.dataset.mentionKey !== key) return false;

    chip.dataset.mentionSegIdx = String(index);
    chip.title = formatMentionTooltip(mention, labels);

    const labelEl = chip.querySelector<HTMLElement>('[data-mention-label="true"]');
    if (labelEl && labelEl.textContent !== mention.label) {
      labelEl.textContent = mention.label;
    }

    const existingSub = chip.querySelector<HTMLElement>('[data-mention-sub="true"]');
    const removeBtn = chip.querySelector<HTMLElement>('[data-mention-remove="true"]');
    if (removeBtn) {
      removeBtn.dataset.mentionSegIdx = String(index);
    }

    if (mention.subtitle) {
      const nextText = `· ${mention.subtitle}`;
      if (existingSub) {
        if (existingSub.textContent !== nextText) {
          existingSub.textContent = nextText;
        }
      } else {
        const visual = MENTION_VISUAL_CONFIG[mention.kind];
        const subEl = root.ownerDocument.createElement("span");
        subEl.dataset.mentionSub = "true";
        subEl.className = `text-[10.5px] truncate max-w-[80px] ${visual.composerSub}`;
        subEl.textContent = nextText;
        if (removeBtn) {
          chip.insertBefore(subEl, removeBtn);
        } else {
          chip.appendChild(subEl);
        }
      }
    } else if (existingSub) {
      existingSub.remove();
    }
  }

  return true;
}

/**
 * Safely parses structured Baton segments from clipboard custom MIME data.
 */
export function parseClipboardSegments(raw: string): ComposerSegment[] | null {
  if (!raw) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return null;
    const out: ComposerSegment[] = [];
    for (const item of parsed) {
      if (!item || typeof item !== "object") return null;
      const obj = item as Record<string, unknown>;
      if (obj.kind === "text" && typeof obj.text === "string") {
        out.push({ kind: "text", text: obj.text });
      } else if (obj.kind === "mention" && obj.mention && typeof obj.mention === "object") {
        const m = obj.mention as Record<string, unknown>;
        if (
          (m.kind === "project" || m.kind === "team" || m.kind === "task") &&
          typeof m.id === "string" &&
          typeof m.label === "string"
        ) {
          out.push({
            kind: "mention",
            mention: {
              kind: m.kind,
              id: m.id,
              label: m.label,
              subtitle: typeof m.subtitle === "string" ? m.subtitle : undefined,
            },
          });
        } else {
          return null;
        }
      } else {
        return null;
      }
    }
    return normalizeSegments(out);
  } catch {
    return null;
  }
}
