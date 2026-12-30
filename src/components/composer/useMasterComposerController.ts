import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Project, SkillDef, Task, TeamDetail } from "../../types";
import { useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";
import type { PendingAttachment } from "../AttachmentStrip";
import {
  extractRelatedEntityIds,
  mentionKey,
  type ComposerMention,
  type ComposerPrefill,
} from "./mentionHelpers";
import {
  applyPrefillToSegments,
  clampSelection,
  cloneSegments,
  deleteRange,
  getDocumentLength,
  getDocumentMentions,
  getDocumentPlainText,
  hasAnyDocumentNodes,
  hasVisibleDocumentText,
  insertAtTriggerAtSelection,
  insertMentionAtRange,
  insertSlashTrigger,
  insertTextAtRange,
  isDocumentEmpty,
  normalizeSegments,
  refreshSegmentsFromEntities,
  removeMentionAtSegmentIndex,
  removeMentionByKeyFromSegments,
  segmentsFromLegacyDraft,
  serializeComposerSegments,
  type ComposerSegment,
  type ComposerSelection,
} from "./composerDocument";
import type {
  InlineEditorKeyContext,
  InlineMentionEditorHandle,
} from "./InlineMentionEditor";
import {
  triggerDismissKey,
  useComposerPalette,
  type ComposerPaletteItem,
} from "./useComposerPalette";
import { useComposerAttachments } from "./useComposerAttachments";
import {
  resolveRestorableDraftOnCancel,
  shouldGlobalEscCancelMaster,
  type ComposerDraftSnapshot,
} from "./composerDraft";
import {
  serializeQuotedUserMessage,
  type ComposerQuote,
} from "./messageQuote";
import type { AppliedTemplatePlan } from "../../utils/promptTemplates";

interface UseMasterComposerControllerParams {
  projects: Project[];
  activeTeams: TeamDetail[];
  activeTasks: Task[];
  isWorking: boolean;
  nativeDropEnabled: boolean;
  canEscCancelMaster: boolean;
  prefillInput?: string | ComposerPrefill;
  onClearPrefill?: () => void;
  quotedMessage?: ComposerQuote | null;
  onClearQuote?: () => void;
  onSend: (
    text: string,
    attachmentIds: string[],
    skillId?: string | null,
    quotedMessageId?: string | null,
    relatedTaskIds?: string[]
  ) => Promise<void>;
  onCancelMaster: () => void;
  onReset: () => Promise<void>;
  onSendingChange: (sending: boolean) => void;
  onBeforeSendScroll: () => void;
  onDragOverChange: (over: boolean) => void;
  onOpenOnboarding?: () => void;
  onOpenSettings?: () => void;
}

export function useMasterComposerController({
  projects,
  activeTeams,
  activeTasks,
  isWorking,
  nativeDropEnabled,
  canEscCancelMaster,
  prefillInput,
  onClearPrefill,
  quotedMessage,
  onClearQuote,
  onSend,
  onCancelMaster,
  onReset,
  onSendingChange,
  onBeforeSendScroll,
  onDragOverChange,
  onOpenOnboarding,
  onOpenSettings,
}: UseMasterComposerControllerParams) {
  const { locale } = useI18n();
  const skills = useAppStore((s) => s.skills);
  const masterBusy = useAppStore((s) => s.masterBusy);
  const allTasks = useAppStore((s) => s.tasks);
  const allTeams = useAppStore((s) => s.teams);

  const [segments, setSegments] = useState<ComposerSegment[]>([]);
  const [selection, setSelection] = useState<ComposerSelection>({
    start: 0,
    end: 0,
  });
  const [domSyncVersion, setDomSyncVersion] = useState(0);
  const [selectedSkillId, setSelectedSkillId] = useState<string | null>(null);
  const [quote, setQuote] = useState<ComposerQuote | null>(null);

  const editorRef = useRef<InlineMentionEditorHandle>(null);

  const liveSegments = useMemo(
    () =>
      refreshSegmentsFromEntities(segments, {
        projects,
        teams: allTeams,
        tasks: allTasks,
      }),
    [segments, projects, allTeams, allTasks]
  );
  const liveMentions = useMemo(
    () => getDocumentMentions(liveSegments),
    [liveSegments]
  );
  const draftText = useMemo(
    () => getDocumentPlainText(liveSegments),
    [liveSegments]
  );
  const isComposerEmpty = useMemo(
    () => isDocumentEmpty(liveSegments),
    [liveSegments]
  );

  const segmentsRef = useRef(liveSegments);
  segmentsRef.current = liveSegments;
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  const mentionsRef = useRef<ComposerMention[]>(liveMentions);
  mentionsRef.current = liveMentions;
  const isComposerEmptyRef = useRef(isComposerEmpty);
  isComposerEmptyRef.current = isComposerEmpty;
  const attachmentsRef = useRef<PendingAttachment[]>([]);
  const quoteRef = useRef<ComposerQuote | null>(quote);
  quoteRef.current = quote;
  const submittingRef = useRef(false);
  const lastSubmittedDraftRef = useRef<ComposerDraftSnapshot | null>(null);
  const prevMasterBusyRef = useRef(masterBusy);
  const handleSubmitRef = useRef<(msg: string) => Promise<void>>(async () => {});

  const selectedSkill = useMemo<SkillDef | null>(
    () =>
      selectedSkillId
        ? skills.find((s) => s.id === selectedSkillId) ?? null
        : null,
    [skills, selectedSkillId]
  );
  const selectedSkillRef = useRef<SkillDef | null>(selectedSkill);
  selectedSkillRef.current = selectedSkill;

  const commitDocument = useCallback(
    (
      nextSegments: ComposerSegment[],
      nextSelection: ComposerSelection,
      opts?: { syncDom?: boolean }
    ) => {
      const normalized = normalizeSegments(nextSegments);
      const clamped = clampSelection(normalized, nextSelection);
      segmentsRef.current = normalized;
      selectionRef.current = clamped;
      setSegments(normalized);
      setSelection(clamped);
      if (opts?.syncDom ?? true) {
        setDomSyncVersion((v) => v + 1);
      }
    },
    []
  );

  const palette = useComposerPalette({
    segments: liveSegments,
    cursorOffset: selection.end,
    selectionCollapsed: selection.start === selection.end,
    selectedSkill,
    skills,
    projects,
    activeTeams,
    activeTasks,
    mentions: liveMentions,
  });
  const {
    setPaletteIdx,
    safePaletteIdx,
    setPaletteDismissedKey,
    triggerMatch,
    paletteItems,
    paletteOpen,
  } = palette;

  const focusComposer = useCallback((targetOffset?: number) => {
    editorRef.current?.focus(targetOffset);
  }, []);

  const submitDroppedMessage = useCallback(
    (msg: string) => handleSubmitRef.current(msg),
    []
  );

  const appendDroppedText = useCallback(
    (msg: string) => {
      const cur = segmentsRef.current;
      const len = getDocumentLength(cur);
      const prefix = hasAnyDocumentNodes(cur) ? "\n" : "";
      const res = insertTextAtRange(cur, len, len, `${prefix}${msg}`);
      commitDocument(
        res.segments,
        { start: res.cursor, end: res.cursor },
        { syncDom: true }
      );
    },
    [commitDocument]
  );

  const {
    attachments,
    setAttachments,
    removeAttachment,
    uploadingImage,
    attachError,
    setAttachError,
    handlePickImages,
    handlePasteFiles,
  } = useComposerAttachments({
    nativeDropEnabled,
    isWorking,
    isComposerEmptyRef,
    onDragOverChange,
    onSubmitDirectMessage: submitDroppedMessage,
    onAppendText: appendDroppedText,
    focusComposer,
  });
  attachmentsRef.current = attachments;

  useEffect(() => {
    if (prevMasterBusyRef.current && !masterBusy) {
      lastSubmittedDraftRef.current = null;
    }
    prevMasterBusyRef.current = masterBusy;
  }, [masterBusy]);

  const handleCancelMaster = useCallback(() => {
    const restorable = resolveRestorableDraftOnCancel(
      lastSubmittedDraftRef.current,
      {
        text: getDocumentPlainText(segmentsRef.current),
        mentions: mentionsRef.current,
        segments: segmentsRef.current,
        skillId: selectedSkillRef.current?.id ?? null,
        attachments: attachmentsRef.current,
        quote: quoteRef.current,
      }
    );
    lastSubmittedDraftRef.current = null;
    onCancelMaster();
    if (restorable) {
      const restoredSegments =
        restorable.segments ??
        segmentsFromLegacyDraft(restorable.mentions, restorable.text);
      const endOffset = getDocumentLength(restoredSegments);
      commitDocument(
        restoredSegments,
        { start: endOffset, end: endOffset },
        { syncDom: true }
      );
      setSelectedSkillId(restorable.skillId);
      setAttachments(restorable.attachments);
      setQuote(restorable.quote ?? null);
      setPaletteDismissedKey(null);
      focusComposer(endOffset);
    }
  }, [
    commitDocument,
    focusComposer,
    onCancelMaster,
    setAttachments,
    setPaletteDismissedKey,
  ]);

  const handleResetSession = useCallback(async () => {
    lastSubmittedDraftRef.current = null;
    setQuote(null);
    await onReset();
  }, [onReset]);

  useEffect(() => {
    if (!prefillInput) return;
    const applied = applyPrefillToSegments(
      segmentsRef.current,
      prefillInput,
      { projects, teams: activeTeams, tasks: activeTasks },
      skills
    );
    if (typeof prefillInput !== "string" && prefillInput.replaceInput) {
      setSelectedSkillId(applied.matchedSkillId);
    } else if (applied.matchedSkillId) {
      setSelectedSkillId(applied.matchedSkillId);
    }
    commitDocument(
      applied.segments,
      { start: applied.cursor, end: applied.cursor },
      { syncDom: true }
    );
    setPaletteDismissedKey(null);
    focusComposer(applied.cursor);
    onClearPrefill?.();
  }, [
    prefillInput,
    projects,
    activeTeams,
    activeTasks,
    skills,
    commitDocument,
    setPaletteDismissedKey,
    onClearPrefill,
    focusComposer,
  ]);

  useEffect(() => {
    if (!quotedMessage) return;
    setQuote(quotedMessage);
    focusComposer();
    onClearQuote?.();
  }, [quotedMessage, focusComposer, onClearQuote]);

  useEffect(() => {
    if (!isWorking) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.isComposing) return;
      const activeEl = document.activeElement;
      const isOwnEditor = Boolean(
        editorRef.current?.isElement(activeEl) ||
          editorRef.current?.containsNode(activeEl)
      );
      const isOtherInput =
        !isOwnEditor &&
        activeEl instanceof HTMLElement &&
        (activeEl.tagName === "TEXTAREA" ||
          activeEl.tagName === "INPUT" ||
          activeEl.isContentEditable);
      if (
        shouldGlobalEscCancelMaster({
          isWorking,
          canEscCancelMaster,
          paletteOpen,
          defaultPrevented: e.defaultPrevented,
          activeElementIsOtherInput: isOtherInput,
        })
      ) {
        e.preventDefault();
        handleCancelMaster();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [isWorking, canEscCancelMaster, paletteOpen, handleCancelMaster]);

  const runDirectAction = useCallback(
    (action: SkillDef["directAction"]) => {
      if (action === "open_onboarding") {
        onOpenOnboarding?.();
        return true;
      }
      if (action === "open_settings") {
        onOpenSettings?.();
        return true;
      }
      return false;
    },
    [onOpenOnboarding, onOpenSettings]
  );

  const handleSubmit = useCallback(
    async (
      val?: string,
      explicitSkillId?: string | null,
      explicitMentions?: ComposerMention[]
    ) => {
      const hasExplicitPayload =
        val !== undefined || explicitMentions !== undefined;
      const activeSegments: ComposerSegment[] = hasExplicitPayload
        ? segmentsFromLegacyDraft(explicitMentions ?? [], (val ?? "").trim())
        : segmentsRef.current;
      const activeMentions =
        explicitMentions !== undefined
          ? explicitMentions
          : val !== undefined
          ? []
          : getDocumentMentions(activeSegments);
      const rawPlainText = getDocumentPlainText(activeSegments).trim();
      const activeSkill =
        explicitSkillId !== undefined
          ? skills.find((s) => s.id === explicitSkillId) ?? null
          : selectedSkillRef.current;

      if (
        !activeSkill &&
        activeMentions.length === 0 &&
        rawPlainText.startsWith("/") &&
        !/\s/.test(rawPlainText)
      ) {
        const matchedDirect = skills.find(
          (s) =>
            s.executionMode === "direct_action" &&
            s.cmd.toLowerCase() === rawPlainText.toLowerCase()
        );
        if (matchedDirect && runDirectAction(matchedDirect.directAction)) {
          commitDocument([], { start: 0, end: 0 }, { syncDom: true });
          setSelectedSkillId(null);
          setPaletteDismissedKey(null);
          return;
        }
      }

      const attIds = attachments.map((a) => a.meta.id);
      const hasText = hasVisibleDocumentText(activeSegments);
      const allowEmptyWithSkill = Boolean(
        activeSkill &&
          (!activeSkill.requiresTarget || activeMentions.length > 0)
      );
      if (
        (!hasText && attIds.length === 0 && !allowEmptyWithSkill) ||
        isWorking ||
        submittingRef.current
      ) {
        return;
      }

      const activeQuote =
        val === undefined && explicitMentions === undefined
          ? quoteRef.current
          : null;
      const bodyWithMentions =
        val !== undefined && explicitMentions === undefined
          ? val.trim()
          : serializeComposerSegments(activeSegments, locale);
      const relatedTaskIds = extractRelatedEntityIds(
        activeMentions,
        bodyWithMentions,
        { projects, teams: allTeams, tasks: allTasks }
      );
      const payloadText = serializeQuotedUserMessage(
        activeQuote,
        bodyWithMentions,
        locale
      );

      lastSubmittedDraftRef.current = {
        text: rawPlainText,
        mentions: [...activeMentions],
        segments: cloneSegments(activeSegments),
        skillId: activeSkill?.id ?? null,
        attachments: [...attachments],
        quote: activeQuote,
      };
      submittingRef.current = true;
      commitDocument([], { start: 0, end: 0 }, { syncDom: true });
      setSelectedSkillId(null);
      setAttachments([]);
      setQuote(null);
      setAttachError(null);
      setPaletteDismissedKey(null);
      onBeforeSendScroll();
      onSendingChange(true);
      try {
        await onSend(
          payloadText,
          attIds,
          activeSkill?.id ?? null,
          activeQuote?.messageId ?? null,
          relatedTaskIds
        );
      } finally {
        submittingRef.current = false;
        onSendingChange(false);
      }
    },
    [
      allTasks,
      allTeams,
      attachments,
      commitDocument,
      isWorking,
      locale,
      onBeforeSendScroll,
      onSend,
      onSendingChange,
      projects,
      runDirectAction,
      setAttachError,
      setAttachments,
      setPaletteDismissedKey,
      skills,
    ]
  );
  handleSubmitRef.current = handleSubmit;

  const hasMentionTargets =
    projects.length > 0 || activeTeams.length > 0 || activeTasks.length > 0;

  const applyPaletteItem = useCallback(
    (item: ComposerPaletteItem) => {
      if (!triggerMatch) return;
      if (item.kind === "slash") {
        const skill = item.skill;
        setPaletteDismissedKey(null);
        const stripped = deleteRange(
          segmentsRef.current,
          triggerMatch.start,
          triggerMatch.end
        );
        const preservedMentions = getDocumentMentions(stripped.segments);

        if (skill.executionMode === "direct_action") {
          const nextSegs = preservedMentions.length > 0 ? stripped.segments : [];
          const nextCursor = getDocumentLength(nextSegs);
          commitDocument(
            nextSegs,
            { start: nextCursor, end: nextCursor },
            { syncDom: true }
          );
          setSelectedSkillId(null);
          runDirectAction(skill.directAction);
          return;
        }
        if (skill.executionMode === "prompt_seed") {
          const seed = skill.promptSeed ?? "";
          setSelectedSkillId(null);
          const seeded = insertTextAtRange(
            segmentsRef.current,
            triggerMatch.start,
            triggerMatch.end,
            seed
          );
          commitDocument(
            seeded.segments,
            { start: seeded.cursor, end: seeded.cursor },
            { syncDom: true }
          );
          focusComposer(seeded.cursor);
          return;
        }
        if (skill.autoSend) {
          commitDocument([], { start: 0, end: 0 }, { syncDom: true });
          setSelectedSkillId(null);
          void handleSubmit("", skill.id);
          return;
        }
        setSelectedSkillId(skill.id);
        if (preservedMentions.length > 0) {
          // Preserve existing inline @ mention chips and keep caret ready for typing
          const last = stripped.segments[stripped.segments.length - 1];
          const nextSegs =
            last && last.kind === "mention"
              ? normalizeSegments([
                  ...stripped.segments,
                  { kind: "text", text: " " },
                ])
              : stripped.segments;
          const nextCursor = getDocumentLength(nextSegs);
          commitDocument(
            nextSegs,
            { start: nextCursor, end: nextCursor },
            { syncDom: true }
          );
          focusComposer(nextCursor);
        } else if (skill.requiresTarget && hasMentionTargets) {
          commitDocument(
            [{ kind: "text", text: "@" }],
            { start: 1, end: 1 },
            { syncDom: true }
          );
          focusComposer(1);
        } else {
          commitDocument([], { start: 0, end: 0 }, { syncDom: true });
          focusComposer(0);
        }
        return;
      }

      const res = insertMentionAtRange(
        segmentsRef.current,
        triggerMatch.start,
        triggerMatch.end,
        item.mention
      );
      commitDocument(
        res.segments,
        { start: res.cursor, end: res.cursor },
        { syncDom: true }
      );
      setPaletteDismissedKey(null);
      focusComposer(res.cursor);
    },
    [
      commitDocument,
      focusComposer,
      handleSubmit,
      hasMentionTargets,
      runDirectAction,
      setPaletteDismissedKey,
      triggerMatch,
    ]
  );

  const handleRemoveMentionAt = useCallback(
    (segmentIndex: number, key: string) => {
      const cur = segmentsRef.current;
      const target = cur[segmentIndex];
      const res =
        segmentIndex >= 0 &&
        target?.kind === "mention" &&
        (!key || mentionKey(target.mention) === key)
          ? removeMentionAtSegmentIndex(cur, segmentIndex)
          : removeMentionByKeyFromSegments(cur, key);
      commitDocument(
        res.segments,
        { start: res.cursor, end: res.cursor },
        { syncDom: true }
      );
      focusComposer(res.cursor);
    },
    [commitDocument, focusComposer]
  );

  const handleDocumentChange = useCallback(
    (
      nextSegments: ComposerSegment[],
      nextSelection: ComposerSelection,
      opts?: { syncDom?: boolean }
    ) => {
      commitDocument(nextSegments, nextSelection, opts);
    },
    [commitDocument]
  );

  const handleSelectionChange = useCallback(
    (nextSelection: ComposerSelection) => {
      const clamped = clampSelection(segmentsRef.current, nextSelection);
      selectionRef.current = clamped;
      setSelection(clamped);
    },
    []
  );

  const handleKeyDownIntercept = useCallback(
    (
      e: React.KeyboardEvent<HTMLDivElement>,
      { isComposing }: InlineEditorKeyContext
    ): boolean => {
      if (isComposing) return false;

      if (e.key === "Backspace" && !hasAnyDocumentNodes(segmentsRef.current)) {
        if (selectedSkill) {
          e.preventDefault();
          setSelectedSkillId(null);
          return true;
        }
        if (quote) {
          e.preventDefault();
          setQuote(null);
          return true;
        }
      }

      if (paletteItems.length > 0) {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          setPaletteIdx((i) => (i + 1) % paletteItems.length);
          return true;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          setPaletteIdx(
            (i) => (i - 1 + paletteItems.length) % paletteItems.length
          );
          return true;
        }
        if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") {
          e.preventDefault();
          applyPaletteItem(paletteItems[safePaletteIdx] ?? paletteItems[0]);
          return true;
        }
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          if (triggerMatch) {
            setPaletteDismissedKey(triggerDismissKey(triggerMatch));
          }
          return true;
        }
      }

      if (e.key === "Escape" && isWorking) {
        e.preventDefault();
        e.stopPropagation();
        e.nativeEvent.stopImmediatePropagation();
        handleCancelMaster();
        return true;
      }

      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        void handleSubmit();
        return true;
      }

      return false;
    },
    [
      applyPaletteItem,
      handleCancelMaster,
      handleSubmit,
      isWorking,
      paletteItems,
      quote,
      safePaletteIdx,
      selectedSkill,
      setPaletteDismissedKey,
      setPaletteIdx,
      triggerMatch,
    ]
  );

  const insertTrigger = useCallback(
    (char: "@" | "/") => {
      setPaletteDismissedKey(null);
      if (char === "/") {
        setSelectedSkillId(null);
        const res = insertSlashTrigger(segmentsRef.current);
        commitDocument(
          res.segments,
          { start: res.cursor, end: res.cursor },
          { syncDom: true }
        );
        focusComposer(res.cursor);
        return;
      }
      const curSel = editorRef.current?.getSelection() ?? selectionRef.current;
      const res = insertAtTriggerAtSelection(segmentsRef.current, curSel);
      commitDocument(
        res.segments,
        { start: res.cursor, end: res.cursor },
        { syncDom: true }
      );
      focusComposer(res.cursor);
    },
    [commitDocument, focusComposer, setPaletteDismissedKey]
  );

  const fillPlainText = useCallback(
    (prompt: string) => {
      const nextSegs: ComposerSegment[] = prompt
        ? [{ kind: "text", text: prompt }]
        : [];
      commitDocument(
        nextSegs,
        { start: prompt.length, end: prompt.length },
        { syncDom: true }
      );
      setPaletteDismissedKey(null);
      focusComposer(prompt.length);
    },
    [commitDocument, focusComposer, setPaletteDismissedKey]
  );

  const handleApplyTemplate = useCallback(
    (plan: AppliedTemplatePlan) => {
      setPaletteDismissedKey(null);
      if (plan.mode === "send") {
        void handleSubmit(plan.text, plan.skillId, plan.mentions);
        return;
      }
      const nextSegments = segmentsFromLegacyDraft(plan.mentions, plan.text);
      const endOffset = getDocumentLength(nextSegments);
      commitDocument(
        nextSegments,
        { start: endOffset, end: endOffset },
        { syncDom: true }
      );
      setSelectedSkillId(plan.skillId);
      focusComposer(endOffset);
    },
    [commitDocument, focusComposer, handleSubmit, setPaletteDismissedKey]
  );

  const canSend = Boolean(
    hasVisibleDocumentText(liveSegments) ||
      attachments.length > 0 ||
      (selectedSkill &&
        (!selectedSkill.requiresTarget || liveMentions.length > 0))
  );

  return {
    ...palette,
    segments: liveSegments,
    selection,
    domSyncVersion,
    isComposerEmpty,
    draftText,
    skills,
    selectedSkill,
    clearSelectedSkill: () => {
      setSelectedSkillId(null);
      focusComposer();
    },
    mentions: liveMentions,
    liveMentions,
    attachments,
    removeAttachment,
    quote,
    clearQuote: () => {
      setQuote(null);
      focusComposer();
    },
    uploadingImage,
    attachError,
    editorRef,
    hasMentionTargets,
    canSend,
    focusComposer,
    fillPlainText,
    handleCancelMaster,
    handleResetSession,
    handleSubmit,
    handlePickImages,
    handlePasteFiles,
    applyPaletteItem,
    handleRemoveMentionAt,
    handleDocumentChange,
    handleSelectionChange,
    handleKeyDownIntercept,
    insertTrigger,
    handleApplyTemplate,
  };
}
