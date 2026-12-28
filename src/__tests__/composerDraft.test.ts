import { describe, expect, it } from "vitest";
import {
  isComposerDraftEmpty,
  resolveRestorableDraftOnCancel,
  shouldGlobalEscCancelMaster,
  type ComposerDraftSnapshot,
} from "../components/composer/composerDraft";

const EMPTY_STATE = {
  text: "",
  mentions: [],
  skillId: null,
  attachments: [],
};

describe("composerDraft cancel-and-restore helpers", () => {
  it("restores last submitted text, mentions, skill, quote, and attachments when composer is empty", () => {
    const submitted: ComposerDraftSnapshot = {
      text: "为啥不能让我直接能够方案了",
      mentions: [{ kind: "project", id: "p1", label: "cbdc-chain" }],
      skillId: "inspect",
      attachments: [],
      quote: {
        messageId: "m-1",
        sourceLabel: "后台任务完成",
        excerpt: "先拍板 DSI-26 与 DSI-29 冲突",
      },
    };
    const restored = resolveRestorableDraftOnCancel(submitted, EMPTY_STATE);
    expect(restored).toEqual(submitted);
    expect(restored).not.toBe(submitted);
  });

  it("does not overwrite when the user has already started typing a new draft", () => {
    const submitted: ComposerDraftSnapshot = {
      text: "old typo prompt",
      mentions: [],
      skillId: null,
      attachments: [],
    };
    expect(
      resolveRestorableDraftOnCancel(submitted, {
        ...EMPTY_STATE,
        text: "already typing new prompt",
      })
    ).toBeNull();
    expect(
      resolveRestorableDraftOnCancel(submitted, {
        ...EMPTY_STATE,
        mentions: [{ kind: "task", id: "t1", label: "Fix bug" }],
      })
    ).toBeNull();
    expect(
      resolveRestorableDraftOnCancel(submitted, {
        ...EMPTY_STATE,
        skillId: "review",
      })
    ).toBeNull();
  });

  it("returns null when there is no prior draft or prior draft was empty", () => {
    expect(resolveRestorableDraftOnCancel(null, EMPTY_STATE)).toBeNull();
    expect(
      resolveRestorableDraftOnCancel(
        { text: "   ", mentions: [], skillId: null, attachments: [] },
        EMPTY_STATE
      )
    ).toBeNull();
    expect(isComposerDraftEmpty({ ...EMPTY_STATE, text: "   \n  " })).toBe(true);
  });

  it("guards global Esc cancel against palettes, overlays, defaultPrevented, and other inputs", () => {
    expect(
      shouldGlobalEscCancelMaster({
        isWorking: true,
        canEscCancelMaster: true,
        paletteOpen: false,
        defaultPrevented: false,
        activeElementIsOtherInput: false,
      })
    ).toBe(true);

    expect(
      shouldGlobalEscCancelMaster({
        isWorking: false,
        canEscCancelMaster: true,
        paletteOpen: false,
        defaultPrevented: false,
        activeElementIsOtherInput: false,
      })
    ).toBe(false);

    expect(
      shouldGlobalEscCancelMaster({
        isWorking: true,
        canEscCancelMaster: false,
        paletteOpen: false,
        defaultPrevented: false,
        activeElementIsOtherInput: false,
      })
    ).toBe(false);

    expect(
      shouldGlobalEscCancelMaster({
        isWorking: true,
        canEscCancelMaster: true,
        paletteOpen: true,
        defaultPrevented: false,
        activeElementIsOtherInput: false,
      })
    ).toBe(false);

    expect(
      shouldGlobalEscCancelMaster({
        isWorking: true,
        canEscCancelMaster: true,
        paletteOpen: false,
        defaultPrevented: true,
        activeElementIsOtherInput: false,
      })
    ).toBe(false);

    expect(
      shouldGlobalEscCancelMaster({
        isWorking: true,
        canEscCancelMaster: true,
        paletteOpen: false,
        defaultPrevented: false,
        activeElementIsOtherInput: true,
      })
    ).toBe(false);
  });
});
