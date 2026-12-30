import { useCallback, useRef } from "react";

/**
 * Tight guard window (ms) for macOS WebKit (WKWebView) where `compositionend`
 * fires immediately before the same-keystroke `keydown(Enter)` when confirming
 * IME input with Enter. Kept short (and invalidated on non-Enter keyup/keydown)
 * so fast Space-confirm -> Enter-send typing is never misclassified.
 */
export const POST_COMPOSITION_ENTER_WINDOW_MS = 30;

export type ImeEnterDecision =
  | "pass_to_ime"
  | "swallow_enter"
  | "allow_editor";

export interface ImeKeyDownInput {
  key: string;
  keyCode: number;
  shiftKey: boolean;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  nativeIsComposing: boolean;
  isComposingRef: boolean;
  pendingCompositionEndAt: number;
  now: number;
}

/**
 * Classifies a `keydown` event with respect to IME composition state:
 * - `"pass_to_ime"`: actively composing; let the IME handle the key without `preventDefault()`.
 * - `"swallow_enter"`: WebKit's trailing plain `Enter` emitted right after `compositionend`
 *   on the same physical keystroke; callers MUST call `e.preventDefault()` so neither form/chat
 *   submission nor native `contentEditable` newline insertion occurs.
 * - `"allow_editor"`: normal editor keystroke (`Enter` send, `Shift+Enter` newline, etc.).
 */
export function classifyImeKeyDown(input: ImeKeyDownInput): ImeEnterDecision {
  if (
    input.nativeIsComposing ||
    input.isComposingRef ||
    input.keyCode === 229
  ) {
    return "pass_to_ime";
  }

  const isPlainEnter =
    input.key === "Enter" &&
    !input.shiftKey &&
    !input.metaKey &&
    !input.ctrlKey &&
    !input.altKey;

  if (
    isPlainEnter &&
    input.pendingCompositionEndAt > 0 &&
    input.now - input.pendingCompositionEndAt < POST_COMPOSITION_ENTER_WINDOW_MS
  ) {
    return "swallow_enter";
  }

  return "allow_editor";
}

export function shouldClearPendingCompositionEndOnKeyUp(key: string): boolean {
  return (
    key !== "Enter" &&
    key !== "Process" &&
    key !== "Shift" &&
    key !== "Meta" &&
    key !== "Control" &&
    key !== "Alt"
  );
}

export interface ImeEnterGuard {
  isComposingRef: React.RefObject<boolean>;
  markCompositionStart: () => void;
  markCompositionEnd: () => void;
  refreshCompositionEndTimestamp: () => void;
  clearPendingCompositionEnd: () => void;
  handleKeyUp: (e: React.KeyboardEvent<HTMLElement>) => void;
  evaluateKeyDown: (e: React.KeyboardEvent<HTMLElement>) => ImeEnterDecision;
}

export function useImeEnterGuard(): ImeEnterGuard {
  const isComposingRef = useRef(false);
  const pendingCompositionEndAtRef = useRef(0);

  const markCompositionStart = useCallback(() => {
    isComposingRef.current = true;
    pendingCompositionEndAtRef.current = 0;
  }, []);

  const markCompositionEnd = useCallback(() => {
    isComposingRef.current = false;
    pendingCompositionEndAtRef.current = Date.now();
  }, []);

  const refreshCompositionEndTimestamp = useCallback(() => {
    if (!isComposingRef.current) {
      pendingCompositionEndAtRef.current = Date.now();
    }
  }, []);

  const clearPendingCompositionEnd = useCallback(() => {
    pendingCompositionEndAtRef.current = 0;
  }, []);

  const handleKeyUp = useCallback((e: React.KeyboardEvent<HTMLElement>) => {
    if (
      !isComposingRef.current &&
      pendingCompositionEndAtRef.current > 0 &&
      shouldClearPendingCompositionEndOnKeyUp(e.key)
    ) {
      pendingCompositionEndAtRef.current = 0;
    }
  }, []);

  const evaluateKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLElement>): ImeEnterDecision => {
      const decision = classifyImeKeyDown({
        key: e.key,
        keyCode: e.keyCode,
        shiftKey: e.shiftKey,
        metaKey: e.metaKey,
        ctrlKey: e.ctrlKey,
        altKey: e.altKey,
        nativeIsComposing: e.nativeEvent.isComposing,
        isComposingRef: isComposingRef.current,
        pendingCompositionEndAt: pendingCompositionEndAtRef.current,
        now: Date.now(),
      });

      if (decision === "swallow_enter") {
        // Consume the single trailing WebKit Enter so a subsequent Enter works immediately.
        pendingCompositionEndAtRef.current = 0;
      } else if (decision === "allow_editor") {
        pendingCompositionEndAtRef.current = 0;
      }

      return decision;
    },
    []
  );

  return {
    isComposingRef,
    markCompositionStart,
    markCompositionEnd,
    refreshCompositionEndTimestamp,
    clearPendingCompositionEnd,
    handleKeyUp,
    evaluateKeyDown,
  };
}
