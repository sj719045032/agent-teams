import React, {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useI18n } from "../../i18n";
import {
  clampSelection,
  deleteBackwardAtSelection,
  deleteForwardAtSelection,
  deleteRange,
  extractSelectedSegments,
  getDocumentLength,
  getMentionImmediatelyAfter,
  getMentionImmediatelyBefore,
  hasAnyDocumentNodes,
  insertTextAtRange,
  replaceRangeWithSegments,
  serializeComposerSegments,
  type ComposerSegment,
  type ComposerSelection,
} from "./composerDocument";
import {
  BATON_SEGMENTS_MIME,
  hasNonCanonicalDomNodes,
  parseClipboardSegments,
  patchMentionChipsInDom,
  readEditorDomState,
  reconcileTrailingSentinelBr,
  setEditorDomSelection,
  writeEditorDomState,
  type InlineChipLabels,
} from "./inlineEditorDom";
import { useImeEnterGuard } from "./imeEnterGuard";
import { mentionKey, type ComposerMention } from "./mentionTypes";

const useIsomorphicLayoutEffect =
  typeof window !== "undefined" ? useLayoutEffect : useEffect;

export interface InlineMentionEditorHandle {
  focus: (targetOffset?: number) => void;
  getSelection: () => ComposerSelection;
  setSelection: (selection: ComposerSelection) => void;
  isElement: (target: EventTarget | null) => boolean;
  containsNode: (node: Node | null) => boolean;
}

export interface InlineEditorKeyContext {
  selection: ComposerSelection;
  isComposing: boolean;
}

interface InlineMentionEditorProps {
  segments: ComposerSegment[];
  selection: ComposerSelection;
  domSyncVersion: number;
  placeholder: string;
  paddingTopClass: string;
  onDocumentChange: (
    nextSegments: ComposerSegment[],
    nextSelection: ComposerSelection,
    opts?: { syncDom?: boolean }
  ) => void;
  onSelectionChange: (nextSelection: ComposerSelection) => void;
  onRemoveMentionAt: (segmentIndex: number, key: string) => void;
  onPasteFiles: (files: FileList) => void;
  onKeyDownIntercept?: (
    e: React.KeyboardEvent<HTMLDivElement>,
    ctx: InlineEditorKeyContext
  ) => boolean;
}

export const InlineMentionEditor = forwardRef<
  InlineMentionEditorHandle,
  InlineMentionEditorProps
>(function InlineMentionEditor(
  {
    segments,
    selection,
    domSyncVersion,
    placeholder,
    paddingTopClass,
    onDocumentChange,
    onSelectionChange,
    onRemoveMentionAt,
    onPasteFiles,
    onKeyDownIntercept,
  },
  ref
) {
  const { t, locale } = useI18n();
  const editorRef = useRef<HTMLDivElement>(null);
  const [isComposing, setIsComposing] = useState(false);

  const imeGuard = useImeEnterGuard();
  const segmentsRef = useRef(segments);
  segmentsRef.current = segments;
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  const lastDomSyncVersionRef = useRef(-1);

  // Preserve mention metadata across edits and browser undo/redo
  const mentionRegistryRef = useRef<Map<string, ComposerMention>>(new Map());
  for (const seg of segments) {
    if (seg.kind === "mention") {
      mentionRegistryRef.current.set(mentionKey(seg.mention), seg.mention);
    }
  }

  const chipLabels = useMemo<InlineChipLabels>(
    () => ({
      badgeProject: t("composer.badgeProject"),
      badgeTeam: t("composer.badgeTeam"),
      badgeTask: t("composer.badgeTask"),
      removeMentionTitle: t("composer.removeMentionTitle"),
    }),
    [t]
  );

  // Synchronize structural/programmatic changes from model -> DOM
  useIsomorphicLayoutEffect(() => {
    const el = editorRef.current;
    if (!el) return;
    if (domSyncVersion !== lastDomSyncVersionRef.current) {
      lastDomSyncVersionRef.current = domSyncVersion;
      const shouldRestoreSel = document.activeElement === el;
      writeEditorDomState(
        el,
        segments,
        shouldRestoreSel ? selection : null,
        chipLabels
      );
      return;
    }

    // Live entity rename or locale change while editing: patch chips in place
    // without touching text nodes, caret, or active IME composition.
    if (!imeGuard.isComposingRef.current) {
      patchMentionChipsInDom(el, segments, chipLabels);
    }
  }, [domSyncVersion, segments, selection, chipLabels, imeGuard.isComposingRef]);

  const readCurrentSelection = useCallback((): ComposerSelection => {
    const el = editorRef.current;
    if (!el) return selectionRef.current;
    const { selection: liveSel } = readEditorDomState(
      el,
      mentionRegistryRef.current,
      selectionRef.current
    );
    return liveSel;
  }, []);

  useImperativeHandle(
    ref,
    () => ({
      focus: (targetOffset?: number) => {
        const applyFocus = () => {
          const el = editorRef.current;
          if (!el) return;
          el.focus();
          const len = getDocumentLength(segmentsRef.current);
          const offset =
            targetOffset === undefined
              ? len
              : Math.max(0, Math.min(len, targetOffset));
          const nextSel = { start: offset, end: offset };
          setEditorDomSelection(el, nextSel);
          selectionRef.current = nextSel;
          onSelectionChange(nextSel);
        };
        if (
          editorRef.current &&
          document.activeElement === editorRef.current
        ) {
          // When already focused after a programmatic commitDocument, useLayoutEffect
          // restores the exact targetOffset synchronously without risking a stale rAF jump.
          if (targetOffset === undefined) {
            applyFocus();
          }
          return;
        }
        requestAnimationFrame(applyFocus);
      },
      getSelection: () => readCurrentSelection(),
      setSelection: (nextSelection: ComposerSelection) => {
        const el = editorRef.current;
        const clamped = clampSelection(segmentsRef.current, nextSelection);
        selectionRef.current = clamped;
        if (el && document.activeElement === el) {
          setEditorDomSelection(el, clamped);
        }
        onSelectionChange(clamped);
      },
      isElement: (target: EventTarget | null) =>
        target !== null && target === editorRef.current,
      containsNode: (node: Node | null) =>
        Boolean(node && editorRef.current?.contains(node)),
    }),
    [onSelectionChange, readCurrentSelection]
  );

  // Track caret movements (mouse click, arrow keys, Home/End) for cursor-aware `@` triggers
  useEffect(() => {
    const handleSelectionChange = () => {
      const el = editorRef.current;
      if (
        !el ||
        imeGuard.isComposingRef.current ||
        document.activeElement !== el
      ) {
        return;
      }
      const { selection: liveSel } = readEditorDomState(
        el,
        mentionRegistryRef.current,
        selectionRef.current
      );
      if (
        liveSel.start !== selectionRef.current.start ||
        liveSel.end !== selectionRef.current.end
      ) {
        selectionRef.current = liveSel;
        onSelectionChange(liveSel);
      }
    };
    document.addEventListener("selectionchange", handleSelectionChange);
    return () =>
      document.removeEventListener("selectionchange", handleSelectionChange);
  }, [imeGuard.isComposingRef, onSelectionChange]);

  const syncModelFromDom = useCallback(() => {
    const el = editorRef.current;
    if (!el) return;
    const { segments: nextSegments, selection: nextSel } = readEditorDomState(
      el,
      mentionRegistryRef.current,
      selectionRef.current
    );
    if (!imeGuard.isComposingRef.current) {
      reconcileTrailingSentinelBr(el);
    }
    const needsCanonicalSync =
      !imeGuard.isComposingRef.current && hasNonCanonicalDomNodes(el);
    selectionRef.current = nextSel;
    onDocumentChange(nextSegments, nextSel, { syncDom: needsCanonicalSync });
  }, [imeGuard.isComposingRef, onDocumentChange]);

  const insertNewlineAtSelection = useCallback(
    (sel: ComposerSelection) => {
      const res = insertTextAtRange(
        segmentsRef.current,
        sel.start,
        sel.end,
        "\n"
      );
      const nextSel = { start: res.cursor, end: res.cursor };
      selectionRef.current = nextSel;
      onDocumentChange(res.segments, nextSel, { syncDom: true });
    },
    [onDocumentChange]
  );

  const handleCompositionStart = () => {
    imeGuard.markCompositionStart();
    setIsComposing(true);
  };

  const handleCompositionEnd = () => {
    imeGuard.markCompositionEnd();
    setIsComposing(false);
    syncModelFromDom();
    imeGuard.refreshCompositionEndTimestamp();
  };

  const handleBeforeInput = (e: React.FormEvent<HTMLDivElement>) => {
    const inputType = (e.nativeEvent as InputEvent | undefined)?.inputType ?? "";
    // Block rich-text formatting commands (`formatBold`, `formatItalic`, `formatUnderline`, etc.)
    // so the inline editor never accumulates styling elements like `<b>`/`<i>`/`<u>`/`<font>`.
    if (inputType.startsWith("format")) {
      e.preventDefault();
      return;
    }
    // Never let contentEditable inject native `<div>`/`<br>` line breaks directly.
    // Enter (send) and Shift+Enter (controlled `\n`) are handled in `handleKeyDown`;
    // route OS/soft-keyboard `insertLineBreak` through the canonical `\n` path.
    if (inputType === "insertParagraph" || inputType === "insertLineBreak") {
      e.preventDefault();
      if (inputType === "insertLineBreak" && !imeGuard.isComposingRef.current) {
        insertNewlineAtSelection(readCurrentSelection());
      }
    }
  };

  const handleInput = () => {
    if (imeGuard.isComposingRef.current) return;
    syncModelFromDom();
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const imeDecision = imeGuard.evaluateKeyDown(e);
    if (imeDecision === "swallow_enter") {
      // WebKit emitted a trailing Enter right after `compositionend`: preventDefault()
      // so contentEditable never inserts a stray newline AND never triggers send.
      e.preventDefault();
      return;
    }

    const composing = imeDecision === "pass_to_ime";
    const liveSel = composing ? selectionRef.current : readCurrentSelection();
    selectionRef.current = liveSel;

    if (onKeyDownIntercept?.(e, { selection: liveSel, isComposing: composing })) {
      return;
    }
    if (composing) return;

    // Fallback guard against Cmd/Ctrl+B/I/U rich-text formatting shortcuts in WebViews
    // that do not emit cancellable `beforeinput` `format*` events.
    if (
      (e.metaKey || e.ctrlKey) &&
      !e.altKey &&
      !e.shiftKey &&
      ["b", "i", "u"].includes(e.key.toLowerCase())
    ) {
      e.preventDefault();
      return;
    }

    // Shift+Enter inserts a clean `\n` into the segment model
    if (e.key === "Enter" && e.shiftKey) {
      e.preventDefault();
      insertNewlineAtSelection(liveSel);
      return;
    }

    // Atomic whole-chip Backspace (plain or Option+Backspace right after chip, or range spanning chip)
    if (e.key === "Backspace" && !e.metaKey && !e.ctrlKey) {
      const res = deleteBackwardAtSelection(segmentsRef.current, liveSel);
      if (res) {
        e.preventDefault();
        const nextSel = { start: res.cursor, end: res.cursor };
        selectionRef.current = nextSel;
        onDocumentChange(res.segments, nextSel, { syncDom: true });
        return;
      }
    }

    // Atomic whole-chip Forward Delete
    if (e.key === "Delete" && !e.metaKey && !e.ctrlKey) {
      const res = deleteForwardAtSelection(segmentsRef.current, liveSel);
      if (res) {
        e.preventDefault();
        const nextSel = { start: res.cursor, end: res.cursor };
        selectionRef.current = nextSel;
        onDocumentChange(res.segments, nextSel, { syncDom: true });
        return;
      }
    }

    // Smooth single-step caret movement across atomic mention chips (avoids WKWebView sticky edges)
    if (
      !e.shiftKey &&
      !e.metaKey &&
      !e.ctrlKey &&
      !e.altKey &&
      liveSel.start === liveSel.end
    ) {
      if (e.key === "ArrowLeft") {
        const beforeChip = getMentionImmediatelyBefore(
          segmentsRef.current,
          liveSel.start
        );
        if (beforeChip && editorRef.current) {
          e.preventDefault();
          const nextSel = { start: beforeChip.start, end: beforeChip.start };
          setEditorDomSelection(editorRef.current, nextSel);
          selectionRef.current = nextSel;
          onSelectionChange(nextSel);
          return;
        }
      }
      if (e.key === "ArrowRight") {
        const afterChip = getMentionImmediatelyAfter(
          segmentsRef.current,
          liveSel.start
        );
        if (afterChip && editorRef.current) {
          e.preventDefault();
          const nextSel = { start: afterChip.end, end: afterChip.end };
          setEditorDomSelection(editorRef.current, nextSel);
          selectionRef.current = nextSel;
          onSelectionChange(nextSel);
          return;
        }
      }
    }
  };

  const handlePaste = (e: React.ClipboardEvent<HTMLDivElement>) => {
    if (e.clipboardData?.files && e.clipboardData.files.length > 0) {
      e.preventDefault();
      onPasteFiles(e.clipboardData.files);
      return;
    }

    e.preventDefault();
    const liveSel = readCurrentSelection();
    const structuredRaw = e.clipboardData?.getData(BATON_SEGMENTS_MIME) ?? "";
    const structuredSegments = parseClipboardSegments(structuredRaw);

    if (structuredSegments && structuredSegments.length > 0) {
      const res = replaceRangeWithSegments(
        segmentsRef.current,
        liveSel.start,
        liveSel.end,
        structuredSegments
      );
      const nextSel = { start: res.cursor, end: res.cursor };
      selectionRef.current = nextSel;
      onDocumentChange(res.segments, nextSel, { syncDom: true });
      return;
    }

    const plainText = e.clipboardData?.getData("text/plain") ?? "";
    if (!plainText) return;
    const res = insertTextAtRange(
      segmentsRef.current,
      liveSel.start,
      liveSel.end,
      plainText
    );
    const nextSel = { start: res.cursor, end: res.cursor };
    selectionRef.current = nextSel;
    onDocumentChange(res.segments, nextSel, { syncDom: true });
  };

  const handleCopyOrCut = (
    e: React.ClipboardEvent<HTMLDivElement>,
    isCut: boolean
  ) => {
    const liveSel = readCurrentSelection();
    if (liveSel.start === liveSel.end) return;
    const selected = extractSelectedSegments(segmentsRef.current, liveSel);
    if (!selected.some((s) => s.kind === "mention")) {
      // Pure text copy/cut: let browser handle natively (and onInput handles cut)
      return;
    }

    e.preventDefault();
    const plain = serializeComposerSegments(selected, locale);
    e.clipboardData.setData("text/plain", plain);
    e.clipboardData.setData(BATON_SEGMENTS_MIME, JSON.stringify(selected));

    if (isCut) {
      const res = deleteRange(segmentsRef.current, liveSel.start, liveSel.end);
      const nextSel = { start: res.cursor, end: res.cursor };
      selectionRef.current = nextSel;
      onDocumentChange(res.segments, nextSel, { syncDom: true });
    }
  };

  const handleDrop = (e: React.DragEvent<HTMLDivElement>) => {
    // Prevent contenteditable from injecting raw HTML/<img>/<a href> on external drops.
    // Native file/directory drops are handled separately by `useNativeImageDrop`.
    e.preventDefault();
    if (e.dataTransfer?.files && e.dataTransfer.files.length > 0) {
      return;
    }
    const liveSel = readCurrentSelection();
    const structuredRaw = e.dataTransfer?.getData(BATON_SEGMENTS_MIME) ?? "";
    const structuredSegments = parseClipboardSegments(structuredRaw);
    if (structuredSegments && structuredSegments.length > 0) {
      const res = replaceRangeWithSegments(
        segmentsRef.current,
        liveSel.start,
        liveSel.end,
        structuredSegments
      );
      const nextSel = { start: res.cursor, end: res.cursor };
      selectionRef.current = nextSel;
      onDocumentChange(res.segments, nextSel, { syncDom: true });
      return;
    }
    const plainText = e.dataTransfer?.getData("text/plain") ?? "";
    if (!plainText) return;
    const res = insertTextAtRange(
      segmentsRef.current,
      liveSel.start,
      liveSel.end,
      plainText
    );
    const nextSel = { start: res.cursor, end: res.cursor };
    selectionRef.current = nextSel;
    onDocumentChange(res.segments, nextSel, { syncDom: true });
  };

  const handleMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement | null;
    const removeBtn = target?.closest<HTMLElement>('[data-mention-remove="true"]');
    if (!removeBtn) return;
    e.preventDefault();
    e.stopPropagation();
    const segIdx = Number(removeBtn.dataset.mentionSegIdx ?? "-1");
    const key = removeBtn.dataset.mentionKey ?? "";
    onRemoveMentionAt(segIdx, key);
  };

  const showPlaceholder = !isComposing && !hasAnyDocumentNodes(segments);

  return (
    <div className="relative w-full">
      {showPlaceholder && (
        <div
          aria-hidden="true"
          data-testid="composer-placeholder"
          className={`pointer-events-none select-none absolute inset-x-0 top-0 px-3.5 ${paddingTopClass} pb-1.5 text-[13.5px] leading-[1.6] text-slate-500 truncate`}
        >
          {placeholder}
        </div>
      )}
      <div
        ref={editorRef}
        role="textbox"
        aria-multiline="true"
        aria-label={placeholder}
        data-testid="master-composer-editor"
        contentEditable
        suppressContentEditableWarning
        onCompositionStart={handleCompositionStart}
        onCompositionEnd={handleCompositionEnd}
        onBeforeInput={handleBeforeInput}
        onInput={handleInput}
        onKeyDown={handleKeyDown}
        onKeyUp={imeGuard.handleKeyUp}
        onPaste={handlePaste}
        onDrop={handleDrop}
        onCopy={(e) => handleCopyOrCut(e, false)}
        onCut={(e) => handleCopyOrCut(e, true)}
        onMouseDown={handleMouseDown}
        className={`w-full min-h-[52px] max-h-[168px] overflow-y-auto whitespace-pre-wrap break-words bg-transparent px-3.5 ${paddingTopClass} pb-1.5 text-[13.5px] leading-[1.6] text-slate-100 focus:outline-none`}
      />
    </div>
  );
});
