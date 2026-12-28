import type { PendingAttachment } from "../AttachmentStrip";
import type { ComposerMention } from "./mentionHelpers";
import type { ComposerQuote } from "./messageQuote";

export interface ComposerDraftSnapshot {
  text: string;
  mentions: ComposerMention[];
  skillId: string | null;
  attachments: PendingAttachment[];
  quote?: ComposerQuote | null;
}

export interface ComposerDraftState {
  text: string;
  mentions: ComposerMention[];
  skillId: string | null;
  attachments: PendingAttachment[];
  quote?: ComposerQuote | null;
}

/**
 * Returns true when the composer holds no unsent text, mentions, skill pill, attachments, or quote.
 */
export function isComposerDraftEmpty(state: ComposerDraftState): boolean {
  return (
    state.text.trim().length === 0 &&
    state.mentions.length === 0 &&
    !state.skillId &&
    state.attachments.length === 0 &&
    !state.quote
  );
}

/**
 * Decides whether a cancelled Master turn should restore the just-submitted prompt back
 * into the composer so the user can edit typos or resend immediately.
 * Never overwrites if the user has already started composing a new draft.
 */
export function resolveRestorableDraftOnCancel(
  lastSubmitted: ComposerDraftSnapshot | null,
  currentState: ComposerDraftState
): ComposerDraftSnapshot | null {
  if (!lastSubmitted) return null;
  if (isComposerDraftEmpty(lastSubmitted)) return null;
  if (!isComposerDraftEmpty(currentState)) return null;
  return {
    text: lastSubmitted.text,
    mentions: [...lastSubmitted.mentions],
    skillId: lastSubmitted.skillId,
    attachments: [...lastSubmitted.attachments],
    quote: lastSubmitted.quote ?? null,
  };
}

export interface EscCancelCheckInput {
  isWorking: boolean;
  canEscCancelMaster: boolean;
  paletteOpen: boolean;
  defaultPrevented: boolean;
  activeElementIsOtherInput: boolean;
}

/**
 * Pure guard determining whether a global `Escape` key press should cancel the active
 * Master turn without clashing with open palettes, modals, drawers, popovers, or other inputs.
 */
export function shouldGlobalEscCancelMaster(input: EscCancelCheckInput): boolean {
  return (
    input.isWorking &&
    input.canEscCancelMaster &&
    !input.paletteOpen &&
    !input.defaultPrevented &&
    !input.activeElementIsOtherInput
  );
}
