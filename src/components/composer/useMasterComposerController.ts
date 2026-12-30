import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Project, SkillDef, Task, TeamDetail } from "../../types";
import { useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";
import type { PendingAttachment } from "../AttachmentStrip";
import {
  addMentionUnique,
  extractRelatedEntityIds,
  popLastMention,
  refreshMentionsFromEntities,
  removeMentionByKey,
  resolveComposerPrefill,
  serializeComposerMentions,
  stripMentionTrigger,
  type ComposerMention,
  type ComposerPrefill,
} from "./mentionHelpers";
import {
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

  const [input, setInput] = useState("");
  const [selectedSkillId, setSelectedSkillId] = useState<string | null>(null);
  const [mentions, setMentions] = useState<ComposerMention[]>([]);
  const [quote, setQuote] = useState<ComposerQuote | null>(null);

  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const inputRef = useRef(input);
  inputRef.current = input;

  const liveMentions = useMemo(
    () =>
      refreshMentionsFromEntities(mentions, {
        projects,
        teams: allTeams,
        tasks: allTasks,
      }),
    [mentions, projects, allTeams, allTasks]
  );
  const mentionsRef = useRef(liveMentions);
  mentionsRef.current = liveMentions;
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

  const palette = useComposerPalette({
    input,
    selectedSkill,
    skills,
    projects,
    activeTeams,
    activeTasks,
    mentions,
  });
  const {
    setPaletteIdx,
    safePaletteIdx,
    setPaletteDismissedFor,
    triggerMatch,
    paletteItems,
    paletteOpen,
  } = palette;

  const focusComposer = useCallback(() => {
    requestAnimationFrame(() => {
      const ta = textareaRef.current;
      if (!ta) return;
      ta.focus();
      const len = ta.value.length;
      ta.setSelectionRange(len, len);
    });
  }, []);

  const submitDroppedMessage = useCallback(
    (msg: string) => handleSubmitRef.current(msg),
    []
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
    inputRef,
    onDragOverChange,
    onSubmitDirectMessage: submitDroppedMessage,
    onAppendInput: setInput,
    focusComposer,
  });
  attachmentsRef.current = attachments;

  useEffect(() => {
    const ta = textareaRef.current;
    if (!ta) return;
    ta.style.height = "auto";
    ta.style.height = `${Math.min(168, Math.max(46, ta.scrollHeight))}px`;
  }, [input]);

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
        text: inputRef.current,
        mentions: mentionsRef.current,
        skillId: selectedSkillRef.current?.id ?? null,
        attachments: attachmentsRef.current,
        quote: quoteRef.current,
      }
    );
    lastSubmittedDraftRef.current = null;
    onCancelMaster();
    if (restorable) {
      setInput(restorable.text);
      setMentions(restorable.mentions);
      setSelectedSkillId(restorable.skillId);
      setAttachments(restorable.attachments);
      setQuote(restorable.quote ?? null);
      setPaletteDismissedFor(null);
      focusComposer();
    }
  }, [focusComposer, onCancelMaster, setAttachments, setPaletteDismissedFor]);

  const handleResetSession = useCallback(async () => {
    lastSubmittedDraftRef.current = null;
    setQuote(null);
    await onReset();
  }, [onReset]);

  useEffect(() => {
    if (!prefillInput) return;
    const resolved = resolveComposerPrefill(
      prefillInput,
      mentionsRef.current,
      { projects, teams: activeTeams, tasks: activeTasks },
      skills
    );
    if (typeof prefillInput !== "string" && prefillInput.replaceInput) {
      setSelectedSkillId(resolved.matchedSkillId);
    } else if (resolved.matchedSkillId) {
      setSelectedSkillId(resolved.matchedSkillId);
    }
    if (resolved.mentions !== mentionsRef.current) {
      setMentions(resolved.mentions);
    }
    if (resolved.nextInput !== null) setInput(resolved.nextInput);
    focusComposer();
    onClearPrefill?.();
  }, [
    prefillInput,
    projects,
    activeTeams,
    activeTasks,
    skills,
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
      const isOwnTextarea = activeEl === textareaRef.current;
      const isOtherInput =
        !isOwnTextarea &&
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
      const rawText = (val ?? inputRef.current).trim();
      const activeMentions =
        explicitMentions !== undefined
          ? explicitMentions
          : val === undefined
          ? mentionsRef.current
          : [];
      const activeSkill =
        explicitSkillId !== undefined
          ? skills.find((s) => s.id === explicitSkillId) ?? null
          : selectedSkillRef.current;

      if (
        !activeSkill &&
        activeMentions.length === 0 &&
        rawText.startsWith("/") &&
        !/\s/.test(rawText)
      ) {
        const matchedDirect = skills.find(
          (s) =>
            s.executionMode === "direct_action" &&
            s.cmd.toLowerCase() === rawText.toLowerCase()
        );
        if (matchedDirect && runDirectAction(matchedDirect.directAction)) {
          setInput("");
          setSelectedSkillId(null);
          setMentions([]);
          setPaletteDismissedFor(null);
          return;
        }
      }

      const attIds = attachments.map((a) => a.meta.id);
      const allowEmptyWithSkill = Boolean(
        activeSkill &&
          (!activeSkill.requiresTarget || activeMentions.length > 0)
      );
      if (
        (!rawText && attIds.length === 0 && !allowEmptyWithSkill) ||
        isWorking ||
        submittingRef.current
      ) {
        return;
      }

      const activeQuote = val === undefined ? quoteRef.current : null;
      const bodyWithMentions = serializeComposerMentions(
        activeMentions,
        rawText,
        locale
      );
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
        text: rawText,
        mentions: [...activeMentions],
        skillId: activeSkill?.id ?? null,
        attachments: [...attachments],
        quote: activeQuote,
      };
      submittingRef.current = true;
      setInput("");
      setSelectedSkillId(null);
      setMentions([]);
      setAttachments([]);
      setQuote(null);
      setAttachError(null);
      setPaletteDismissedFor(null);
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
      isWorking,
      locale,
      onBeforeSendScroll,
      onSend,
      onSendingChange,
      projects,
      runDirectAction,
      setAttachError,
      setAttachments,
      setPaletteDismissedFor,
      skills,
    ]
  );
  handleSubmitRef.current = handleSubmit;

  const hasMentionTargets =
    projects.length > 0 || activeTeams.length > 0 || activeTasks.length > 0;

  const applyPaletteItem = (item: ComposerPaletteItem) => {
    if (!triggerMatch) return;
    if (item.kind === "slash") {
      const skill = item.skill;
      setPaletteDismissedFor(null);
      if (skill.executionMode === "direct_action") {
        setInput("");
        setSelectedSkillId(null);
        runDirectAction(skill.directAction);
        return;
      }
      if (skill.executionMode === "prompt_seed") {
        setSelectedSkillId(null);
        setInput(skill.promptSeed ?? "");
        focusComposer();
        return;
      }
      if (skill.autoSend) {
        setInput("");
        setSelectedSkillId(null);
        void handleSubmit("", skill.id);
        return;
      }
      setSelectedSkillId(skill.id);
      if (
        skill.requiresTarget &&
        mentionsRef.current.length === 0 &&
        hasMentionTargets
      ) {
        setInput("@");
      } else {
        setInput("");
      }
      focusComposer();
      return;
    }
    setMentions((prev) => addMentionUnique(prev, item.mention));
    setInput((prev) => stripMentionTrigger(prev, triggerMatch.start));
    setPaletteDismissedFor(null);
    focusComposer();
  };

  const handleRemoveMention = useCallback(
    (key: string) => {
      setMentions((prev) => removeMentionByKey(prev, key));
      focusComposer();
    },
    [focusComposer]
  );

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing) return;

    if (e.key === "Backspace" && !input) {
      if (mentions.length > 0) {
        e.preventDefault();
        setMentions((prev) => popLastMention(prev));
        return;
      }
      if (selectedSkill) {
        e.preventDefault();
        setSelectedSkillId(null);
        return;
      }
      if (quote) {
        e.preventDefault();
        setQuote(null);
        return;
      }
    }

    if (paletteItems.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setPaletteIdx((i) => (i + 1) % paletteItems.length);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setPaletteIdx(
          (i) => (i - 1 + paletteItems.length) % paletteItems.length
        );
        return;
      }
      if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") {
        e.preventDefault();
        applyPaletteItem(paletteItems[safePaletteIdx] ?? paletteItems[0]);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setPaletteDismissedFor(input);
        return;
      }
    }

    if (e.key === "Escape" && isWorking) {
      e.preventDefault();
      e.stopPropagation();
      e.nativeEvent.stopImmediatePropagation();
      handleCancelMaster();
      return;
    }

    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void handleSubmit();
    }
  };

  const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    if (e.clipboardData?.files && e.clipboardData.files.length > 0) {
      e.preventDefault();
      void handlePasteFiles(e.clipboardData.files);
    }
  };

  const insertTrigger = (char: "@" | "/") => {
    setPaletteDismissedFor(null);
    if (char === "/") {
      setSelectedSkillId(null);
      setInput("/");
    } else {
      setInput((prev) => (!prev || /\s$/.test(prev) ? `${prev}@` : `${prev} @`));
    }
    focusComposer();
  };

  const handleApplyTemplate = useCallback(
    (plan: AppliedTemplatePlan) => {
      setPaletteDismissedFor(null);
      if (plan.mode === "send") {
        void handleSubmit(plan.text, plan.skillId, plan.mentions);
        return;
      }
      setMentions(plan.mentions);
      setSelectedSkillId(plan.skillId);
      setInput(plan.text);
      focusComposer();
    },
    [focusComposer, handleSubmit, setPaletteDismissedFor]
  );

  const canSend = Boolean(
    input.trim() ||
      attachments.length > 0 ||
      (selectedSkill && (!selectedSkill.requiresTarget || mentions.length > 0))
  );

  return {
    ...palette,
    input,
    setInput,
    skills,
    selectedSkill,
    clearSelectedSkill: () => {
      setSelectedSkillId(null);
      focusComposer();
    },
    mentions,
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
    textareaRef,
    hasMentionTargets,
    canSend,
    focusComposer,
    handleCancelMaster,
    handleResetSession,
    handleSubmit,
    handlePickImages,
    applyPaletteItem,
    handleRemoveMention,
    handleKeyDown,
    handlePaste,
    insertTrigger,
    handleApplyTemplate,
  };
}
