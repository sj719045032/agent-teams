import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ConfirmPopover } from "./ConfirmPopover";
import {
  ArrowUp,
  ArrowUpRight,
  CornerUpLeft,
  Paperclip,
  RotateCcw,
  Sparkles,
  Square,
  X,
} from "lucide-react";
import type {
  AutonomyLevel,
  ModelInfo,
  Project,
  ProviderBinaryStatus,
  SkillDef,
  Task,
  TeamDetail,
} from "../types";
import { useAppStore } from "../store/appStore";
import { EngineConfigPopover } from "./EngineConfigPopover";
import { AutonomyLevelPopover } from "./AutonomyLevelPopover";
import { api } from "../lib/api";
import { useI18n } from "../i18n";
import { ONBOARDING_TARGETS } from "./onboarding";
import type { NextActionChip } from "./widgets/widgetDirectives";
import {
  PendingAttachmentBar,
  pickAndUploadImages,
  uploadImageFiles,
  uploadImagePaths,
  useNativeImageDrop,
  type PendingAttachment,
} from "./AttachmentStrip";
import { SkillIcon } from "./composer/SkillIcon";
import { MarkdownBlock } from "./MarkdownBlock";
import { filterSkills, groupSkills } from "./composer/skillHelpers";
import { MentionChipBar } from "./composer/MentionChip";
import { MentionPalette } from "./composer/MentionPalette";
import {
  addMentionUnique,
  buildMentionPaletteGroups,
  extractRelatedEntityIds,
  flattenMentionGroups,
  popLastMention,
  refreshMentionsFromEntities,
  removeMentionByKey,
  resolveComposerPrefill,
  serializeComposerMentions,
  stripMentionTrigger,
  type ComposerMention,
  type ComposerPrefill,
  type MentionCategoryFilter,
  type MentionEntityKind,
  type MentionPaletteEntry,
} from "./composer/mentionHelpers";
import {
  resolveRestorableDraftOnCancel,
  shouldGlobalEscCancelMaster,
  type ComposerDraftSnapshot,
} from "./composer/composerDraft";
import {
  serializeQuotedUserMessage,
  type ComposerQuote,
} from "./composer/messageQuote";

type PaletteItem =
  | { kind: "slash"; key: string; skill: SkillDef }
  | MentionPaletteEntry;

/* ============================================================================
 * Island 3: Zero-lag Native Composer (Supports Folder & Image Drop + @ + /)
 * ============================================================================ */
interface MasterComposerProps {
  projects: Project[];
  activeTeams?: TeamDetail[];
  activeTasks: Task[];
  models: ModelInfo[];
  providers: ProviderBinaryStatus[];
  defaultWorkerProvider: string;
  workerModel?: string;
  defaultWorkerMode?: string;
  defaultAutonomyLevel?: AutonomyLevel;
  hasMessages: boolean;
  isWorking: boolean;
  nativeDropEnabled: boolean;
  canEscCancelMaster?: boolean;
  nextActions: NextActionChip[];
  prefillInput?: string | ComposerPrefill;
  onClearPrefill?: () => void;
  quotedMessage?: ComposerQuote | null;
  onClearQuote?: () => void;
  onJumpToMessage?: (msgId: string) => void;
  onChangeDefaultWorkerProvider?: (provider: string) => void;
  onChangeWorkerModel?: (model: string) => void;
  onChangeWorkerMode?: (mode: string) => void;
  onChangeAutonomyLevel?: (level: AutonomyLevel) => void;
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

export const MasterComposer = React.memo<MasterComposerProps>(
  ({
    projects,
    activeTeams = [],
    activeTasks,
    models,
    providers,
    defaultWorkerProvider,
    workerModel = "",
    defaultWorkerMode = "turbo",
    defaultAutonomyLevel = "milestone",
    hasMessages,
    isWorking,
    nativeDropEnabled,
    canEscCancelMaster = true,
    nextActions,
    prefillInput,
    onClearPrefill,
    quotedMessage,
    onClearQuote,
    onJumpToMessage,
    onChangeDefaultWorkerProvider,
    onChangeWorkerModel,
    onChangeWorkerMode,
    onChangeAutonomyLevel,
    onSend,
    onCancelMaster,
    onReset,
    onSendingChange,
    onBeforeSendScroll,
    onDragOverChange,
    onOpenOnboarding,
    onOpenSettings,
  }) => {
    const { t, locale } = useI18n();
    const skills = useAppStore((s) => s.skills);
    const masterBusy = useAppStore((s) => s.masterBusy);
    const [input, setInput] = useState("");
    const [selectedSkillId, setSelectedSkillId] = useState<string | null>(null);
    const [mentions, setMentions] = useState<ComposerMention[]>([]);
    const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
    const [quote, setQuote] = useState<ComposerQuote | null>(null);
    const [uploadingImage, setUploadingImage] = useState(false);
    const [attachError, setAttachError] = useState<string | null>(null);
    const [paletteIdx, setPaletteIdx] = useState(0);
    const [mentionFilter, setMentionFilter] =
      useState<MentionCategoryFilter>("all");
    const [paletteDismissedFor, setPaletteDismissedFor] = useState<string | null>(
      null
    );
    const textareaRef = useRef<HTMLTextAreaElement>(null);
    const paletteListRef = useRef<HTMLDivElement>(null);
    const inputRef = useRef(input);
    inputRef.current = input;
    const allTasks = useAppStore((s) => s.tasks);
    const allTeams = useAppStore((s) => s.teams);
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
    const attachmentsRef = useRef(attachments);
    attachmentsRef.current = attachments;
    const quoteRef = useRef<ComposerQuote | null>(quote);
    quoteRef.current = quote;
    const submittingRef = useRef(false);
    const lastSubmittedDraftRef = useRef<ComposerDraftSnapshot | null>(null);
    const prevMasterBusyRef = useRef(masterBusy);

    const selectedSkill = useMemo<SkillDef | null>(
      () =>
        selectedSkillId
          ? skills.find((s) => s.id === selectedSkillId) ?? null
          : null,
      [skills, selectedSkillId]
    );
    const selectedSkillRef = useRef<SkillDef | null>(selectedSkill);
    selectedSkillRef.current = selectedSkill;

    const focusComposer = useCallback(() => {
      requestAnimationFrame(() => {
        const ta = textareaRef.current;
        if (!ta) return;
        ta.focus();
        const len = ta.value.length;
        ta.setSelectionRange(len, len);
      });
    }, []);

    useEffect(() => {
      const ta = textareaRef.current;
      if (!ta) return;
      ta.style.height = "auto";
      ta.style.height = `${Math.min(168, Math.max(46, ta.scrollHeight))}px`;
    }, [input]);

    // Clear the restorable prompt snapshot once an uncancelled Master turn completes.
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
    }, [focusComposer, onCancelMaster]);

    const handleResetSession = useCallback(async () => {
      lastSubmittedDraftRef.current = null;
      setQuote(null);
      await onReset();
    }, [onReset]);

    useEffect(() => {
      const onKey = (e: KeyboardEvent) => {
        if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
          e.preventDefault();
          focusComposer();
        }
      };
      window.addEventListener("keydown", onKey);
      return () => window.removeEventListener("keydown", onKey);
    }, [focusComposer]);

    useEffect(() => {
      if (!prefillInput) return;
      const resolved = resolveComposerPrefill(
        prefillInput,
        mentionsRef.current,
        {
          projects,
          teams: activeTeams,
          tasks: activeTasks,
        },
        skills
      );
      if (resolved.matchedSkillId) {
        setSelectedSkillId(resolved.matchedSkillId);
      }
      if (resolved.mentions !== mentionsRef.current) {
        setMentions(resolved.mentions);
      }
      if (resolved.nextInput !== null) {
        setInput(resolved.nextInput);
      }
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

    const triggerMatch = useMemo(() => {
      if (paletteDismissedFor === input) return null;
      if (!selectedSkill) {
        const slashMatch = input.match(/^\/([^\s/]*)$/);
        if (slashMatch) {
          return {
            mode: "slash" as const,
            query: slashMatch[1].toLowerCase(),
            start: 0,
          };
        }
      }
      const mentionMatch = input.match(/(^|\s)@([^\s@]*)$/);
      if (mentionMatch) {
        const start = input.length - mentionMatch[2].length - 1;
        return {
          mode: "mention" as const,
          query: mentionMatch[2].toLowerCase(),
          start,
        };
      }
      return null;
    }, [input, paletteDismissedFor, selectedSkill]);

    const filteredSlashSkills = useMemo(() => {
      if (!triggerMatch || triggerMatch.mode !== "slash") return [];
      return filterSkills(skills, triggerMatch.query);
    }, [triggerMatch, skills]);

    const showSkillCategories = filteredSlashSkills.length > 6;

    const groupedSlashSkills = useMemo(() => {
      if (!showSkillCategories) return [];
      return groupSkills(filteredSlashSkills);
    }, [showSkillCategories, filteredSlashSkills]);

    const allMentionGroups = useMemo(() => {
      if (!triggerMatch || triggerMatch.mode !== "mention") return [];
      return buildMentionPaletteGroups({
        projects,
        teams: activeTeams,
        tasks: activeTasks,
        query: triggerMatch.query,
        selectedMentions: mentions,
        categoryFilter: "all",
      });
    }, [triggerMatch, projects, activeTeams, activeTasks, mentions]);

    const mentionGroups = useMemo(() => {
      if (!triggerMatch || triggerMatch.mode !== "mention") return [];
      if (mentionFilter === "all") return allMentionGroups;
      return buildMentionPaletteGroups({
        projects,
        teams: activeTeams,
        tasks: activeTasks,
        query: triggerMatch.query,
        selectedMentions: mentions,
        categoryFilter: mentionFilter,
      });
    }, [
      triggerMatch,
      mentionFilter,
      allMentionGroups,
      projects,
      activeTeams,
      activeTasks,
      mentions,
    ]);

    const paletteItems = useMemo<PaletteItem[]>(() => {
      if (!triggerMatch) return [];
      if (triggerMatch.mode === "slash") {
        if (!showSkillCategories) {
          return filteredSlashSkills.map((skill) => ({
            kind: "slash" as const,
            key: skill.id,
            skill,
          }));
        }
        const flat: PaletteItem[] = [];
        for (const group of groupedSlashSkills) {
          for (const skill of group.items) {
            flat.push({ kind: "slash", key: skill.id, skill });
          }
        }
        return flat;
      }
      return flattenMentionGroups(mentionGroups);
    }, [
      triggerMatch,
      showSkillCategories,
      filteredSlashSkills,
      groupedSlashSkills,
      mentionGroups,
    ]);

    useEffect(() => {
      setPaletteIdx(0);
    }, [triggerMatch?.mode, triggerMatch?.query, mentionFilter]);

    useEffect(() => {
      if (triggerMatch?.mode !== "mention" || triggerMatch.query) {
        setMentionFilter("all");
      }
    }, [triggerMatch?.mode, triggerMatch?.query]);

    const paletteOpen = Boolean(triggerMatch && paletteItems.length > 0);

    // Allow pressing Esc anywhere in MasterChat (when no modal/drawer/popover/palette/other input
    // takes precedence) to cancel the active Master turn and restore the just-sent prompt.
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

    const safePaletteIdx =
      paletteItems.length > 0
        ? Math.min(paletteIdx, paletteItems.length - 1)
        : 0;

    useEffect(() => {
      if (!triggerMatch || paletteItems.length === 0) return;
      const listEl = paletteListRef.current;
      if (!listEl) return;
      const activeEl = listEl.querySelector<HTMLElement>(
        '[data-palette-active="true"]'
      );
      activeEl?.scrollIntoView({ block: "nearest" });
    }, [safePaletteIdx, triggerMatch?.mode, triggerMatch?.query, paletteItems.length]);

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
      async (val?: string, explicitSkillId?: string | null) => {
        const rawText = (val ?? inputRef.current).trim();
        const activeMentions = val === undefined ? mentionsRef.current : [];
        const activeSkill =
          explicitSkillId !== undefined
            ? skills.find((s) => s.id === explicitSkillId) ?? null
            : selectedSkillRef.current;

        // Direct action interception when user manually typed exact `/config` or `/guide`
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
        skills,
      ]
    );

    const handlePickImages = async () => {
      setUploadingImage(true);
      setAttachError(null);
      try {
        const { added, error } = await pickAndUploadImages(attachments.length);
        if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
        if (error) setAttachError(error);
      } finally {
        setUploadingImage(false);
      }
    };

    const handlePasteFiles = async (files: FileList) => {
      setUploadingImage(true);
      setAttachError(null);
      try {
        const { added, error } = await uploadImageFiles(
          files,
          attachments.length
        );
        if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
        if (error) setAttachError(error);
      } finally {
        setUploadingImage(false);
      }
    };

    // Unified Finder drop: folders auto-register via AI, images attach as screenshots!
    const handleDropPaths = useCallback(
      async (paths: string[]) => {
        setAttachError(null);
        try {
          const classified = await api.classifyDroppedPaths(paths);
          if (classified.directories.length > 0) {
            const dirList = classified.directories
              .map((d) => `\`${d}\``)
              .join(locale === "en-US" ? ", " : "、");
            const msg =
              locale === "en-US"
                ? `Connect the dropped local directories ${dirList} to my project list.`
                : `请把拖入的本地目录 ${dirList} 接入项目列表。`;
            if (!inputRef.current.trim() && !isWorking) {
              void handleSubmit(msg);
            } else {
              setInput((prev) => (prev ? `${prev}\n${msg}` : msg));
              focusComposer();
            }
          }
          const droppedAttachments = [
            ...classified.images,
            ...(classified.files ?? []),
          ];
          if (droppedAttachments.length > 0) {
            setUploadingImage(true);
            try {
              const { added, error } = await uploadImagePaths(
                droppedAttachments,
                attachments.length
              );
              if (added.length > 0) {
                setAttachments((prev) => [...prev, ...added]);
              }
              if (error) setAttachError(error);
            } finally {
              setUploadingImage(false);
            }
          }
          if (
            classified.directories.length === 0 &&
            droppedAttachments.length === 0
          ) {
            setAttachError(t("masterChat.dropUnsupported"));
          }
        } catch (e) {
          setAttachError(String(e));
        }
      },
      [attachments.length, focusComposer, handleSubmit, isWorking, locale, t]
    );

    useNativeImageDrop(nativeDropEnabled, handleDropPaths, onDragOverChange, true);

    const hasMentionTargets =
      projects.length > 0 || activeTeams.length > 0 || activeTasks.length > 0;

    const applyPaletteItem = (item: PaletteItem) => {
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
        // Attach Skill Pill and seamlessly chain `@` target picker if required and no mention yet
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
        setInput((prev) =>
          !prev || /\s$/.test(prev) ? `${prev}@` : `${prev} @`
        );
      }
      focusComposer();
    };

    const canSend = Boolean(
      input.trim() ||
        attachments.length > 0 ||
        (selectedSkill && (!selectedSkill.requiresTarget || mentions.length > 0))
    );

    const renderSlashSkillRow = (skill: SkillDef, idx: number) => {
      const active = idx === paletteIdx;
      const wsLabel = skill.projectName
        ? `${t("composer.skillSourceWorkspace")} · ${skill.projectName}`
        : t("composer.skillSourceWorkspace");

      return (
        <button
          key={skill.id}
          type="button"
          data-palette-active={active ? "true" : undefined}
          onMouseEnter={() => setPaletteIdx(idx)}
          onMouseDown={(e) => {
            e.preventDefault();
            applyPaletteItem({
              kind: "slash",
              key: skill.id,
              skill,
            });
          }}
          className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
            active
              ? "bg-indigo-500/20 text-slate-100"
              : "text-slate-300 hover:bg-tint"
          }`}
        >
          <div className="flex items-center gap-2.5 min-w-0">
            <SkillIcon icon={skill.icon} />
            <span className="font-mono text-[12px] font-semibold text-indigo-300 shrink-0">
              {skill.cmd}
            </span>
            <span className="text-[12.5px] font-medium truncate">
              {skill.label}
            </span>
          </div>
          <div className="flex items-center gap-2 min-w-0 max-w-[52%] justify-end">
            <span className="text-[11px] text-slate-400 truncate">
              {skill.desc}
            </span>
            {skill.source === "user" && (
              <span className="px-1.5 py-0.5 rounded text-[10px] font-medium bg-violet-500/12 text-violet-300/90 border border-violet-400/20 shrink-0 leading-none">
                {t("composer.skillSourceUser")}
              </span>
            )}
            {skill.source === "workspace" && (
              <span
                title={wsLabel}
                className="px-1.5 py-0.5 rounded text-[10px] font-medium bg-emerald-500/12 text-emerald-300/90 border border-emerald-400/20 shrink-0 max-w-[140px] truncate leading-none"
              >
                {wsLabel}
              </span>
            )}
          </div>
        </button>
      );
    };

    return (
      <div className="px-4 pt-2.5 pb-3.5 border-t border-line-subtle bg-field shrink-0">
        <div className="max-w-[960px] xl:max-w-[1120px] 2xl:max-w-[1280px] mx-auto w-full relative space-y-1.5">
          {/* Floating @ / Slash Palette */}
          {paletteItems.length > 0 && triggerMatch && (
            <div className="absolute bottom-full left-0 right-0 mb-2 z-20 rounded-xl bg-card-header border border-indigo-400/30 shadow-[0_14px_40px_rgba(0,0,0,0.65)] overflow-hidden">
              <div className="px-3 py-1.5 border-b border-line-subtle flex items-center justify-between gap-2 text-[11px] text-slate-400">
                <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                  <span>
                    {triggerMatch.mode === "slash"
                      ? t("composer.paletteSlashHeader")
                      : t("composer.paletteMentionHeader")}
                  </span>
                  {triggerMatch.mode === "mention" &&
                    allMentionGroups.length >= 2 && (
                      <div className="inline-flex items-center gap-1 ml-1">
                        {(
                          [
                            {
                              id: "all" as const,
                              label: t("composer.mentionFilterAll"),
                              count: allMentionGroups.reduce(
                                (sum, g) => sum + g.totalCount,
                                0
                              ),
                            },
                            ...allMentionGroups.map((g) => ({
                              id: g.kind as MentionCategoryFilter,
                              label:
                                g.kind === "team"
                                  ? t("composer.badgeTeam")
                                  : g.kind === "task"
                                  ? t("composer.badgeTask")
                                  : t("composer.badgeProject"),
                              count: g.totalCount,
                            })),
                          ] as Array<{
                            id: MentionCategoryFilter;
                            label: string;
                            count: number;
                          }>
                        ).map((tab) => {
                          const activeTab = mentionFilter === tab.id;
                          return (
                            <button
                              key={tab.id}
                              type="button"
                              onMouseDown={(e) => {
                                e.preventDefault();
                                setMentionFilter(tab.id);
                              }}
                              className={`px-1.5 py-0.5 rounded text-[10px] leading-none transition-colors cursor-pointer ${
                                activeTab
                                  ? "bg-indigo-500/25 text-indigo-200 border border-indigo-400/40"
                                  : "text-slate-400 hover:text-slate-200 hover:bg-tint border border-transparent"
                              }`}
                            >
                              {tab.label}
                              <span className="ml-0.5 opacity-70">
                                {tab.count}
                              </span>
                            </button>
                          );
                        })}
                      </div>
                    )}
                </div>
                <span className="font-mono text-[10px] text-slate-500 shrink-0">
                  {triggerMatch.mode === "mention"
                    ? t("composer.paletteMentionKeyHint")
                    : t("composer.paletteKeyHint")}
                </span>
              </div>
              <div ref={paletteListRef} className="max-h-80 overflow-y-auto p-1">
                {triggerMatch.mode === "slash" ? (
                  showSkillCategories ? (
                    (() => {
                      let flatIdx = 0;
                      return groupedSlashSkills.map((group) => (
                        <div key={group.category} className="mb-1 last:mb-0">
                          <div className="px-2.5 pt-1.5 pb-1 text-[10.5px] font-medium tracking-wide text-slate-500 select-none">
                            {group.label}
                          </div>
                          {group.items.map((skill) =>
                            renderSlashSkillRow(skill, flatIdx++)
                          )}
                        </div>
                      ));
                    })()
                  ) : (
                    filteredSlashSkills.map((skill, idx) =>
                      renderSlashSkillRow(skill, idx)
                    )
                  )
                ) : (
                  <MentionPalette
                    groups={mentionGroups}
                    activeIdx={safePaletteIdx}
                    onHoverIdx={setPaletteIdx}
                    onSelect={applyPaletteItem}
                    onExpandGroup={(kind: MentionEntityKind) =>
                      setMentionFilter(kind)
                    }
                  />
                )}
              </div>
            </div>
          )}

          {attachError && (
            <p className="text-[11.5px] text-rose-300 px-1">{attachError}</p>
          )}

          {/* Contextual Next-Action Suggestions derived from Master's latest reply */}
          {!isWorking &&
            !input.trim() &&
            mentions.length === 0 &&
            nextActions.length > 0 && (
            <div className="flex items-center gap-1.5 flex-wrap pb-1">
              <span className="inline-flex items-center gap-1 text-[11px] text-slate-500 mr-0.5 select-none">
                <Sparkles className="w-3 h-3 text-indigo-400/80" />
                {t("masterChat.nextActionsLabel")}
              </span>
              {nextActions.map((chip, idx) => (
                <button
                  key={`${chip.label}-${idx}`}
                  type="button"
                  title={
                    chip.send
                      ? t("masterChat.nextActionSendHint", {
                          prompt: chip.prompt,
                        })
                      : t("masterChat.nextActionFillHint", {
                          prompt: chip.prompt,
                        })
                  }
                  onClick={(e) => {
                    if (chip.send && !e.shiftKey) {
                      void handleSubmit(chip.prompt);
                    } else {
                      setInput(chip.prompt);
                      focusComposer();
                    }
                  }}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] text-indigo-200/95 bg-indigo-500/[0.09] hover:bg-indigo-500/[0.2] border border-indigo-400/25 hover:border-indigo-400/45 transition-colors cursor-pointer"
                >
                  <span>{chip.label}</span>
                  {chip.send && (
                    <ArrowUp className="w-3 h-3 opacity-60 rotate-45" />
                  )}
                </button>
              ))}
            </div>
          )}

          {/* Sleek Single-Entry Native Composer */}
          <div
            data-onboarding-target={ONBOARDING_TARGETS.COMPOSER_INPUT}
            className="rounded-2xl bg-card border border-line focus-within:border-indigo-500/55 focus-within:shadow-[0_0_0_3px_rgba(99,102,241,0.14)] transition-all overflow-hidden"
          >
            {quote && (
              <div className="px-3 pt-2.5">
                <div
                  role={onJumpToMessage ? "button" : undefined}
                  tabIndex={onJumpToMessage ? 0 : undefined}
                  onClick={
                    onJumpToMessage
                      ? () => onJumpToMessage(quote.messageId)
                      : undefined
                  }
                  onKeyDown={
                    onJumpToMessage
                      ? (e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            onJumpToMessage(quote.messageId);
                          }
                        }
                      : undefined
                  }
                  title={
                    onJumpToMessage
                      ? t("masterChat.jumpToQuotedMessage")
                      : undefined
                  }
                  className={`group/quote-bar relative flex items-start justify-between gap-2 pl-3.5 pr-2 py-1.5 rounded-xl bg-indigo-500/[0.08] border border-indigo-400/20 overflow-hidden ${
                    onJumpToMessage
                      ? "cursor-pointer hover:bg-indigo-500/[0.12] transition-colors"
                      : ""
                  }`}
                >
                  <span
                    aria-hidden="true"
                    className="absolute left-0 top-0 bottom-0 w-[3px] bg-indigo-400/85"
                  />
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-1.5 text-[10.5px] font-medium text-indigo-300 mb-0.5">
                      <CornerUpLeft className="w-3 h-3 shrink-0" />
                      <span className="truncate">
                        {t("masterChat.quoteReplyStripLabel", {
                          source: quote.sourceLabel,
                        })}
                      </span>
                      {onJumpToMessage && (
                        <ArrowUpRight className="w-3 h-3 shrink-0 opacity-60 group-hover/quote-bar:opacity-100 transition-opacity" />
                      )}
                    </div>
                    <MarkdownBlock
                      content={quote.excerpt}
                      density="quote"
                      className="text-[11.5px] leading-[1.55] text-slate-300 line-clamp-2"
                    />
                  </div>
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      setQuote(null);
                      focusComposer();
                    }}
                    title={t("masterChat.clearQuoteTitle")}
                    className="p-0.5 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint transition-colors cursor-pointer shrink-0 mt-0.5"
                  >
                    <X className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>
            )}

            {attachments.length > 0 && (
              <div className="px-3 pt-2.5">
                <PendingAttachmentBar
                  items={attachments}
                  onRemove={(id) =>
                    setAttachments((prev) =>
                      prev.filter((x) => x.meta.id !== id)
                    )
                  }
                  onAddClick={handlePickImages}
                  uploading={uploadingImage}
                />
              </div>
            )}

            {selectedSkill && (
              <div className="px-3 pt-2.5 flex items-center gap-2 flex-wrap">
                <span className="inline-flex items-center gap-1.5 pl-2 pr-1.5 py-0.5 rounded-lg text-[11.5px] bg-indigo-500/16 border border-indigo-400/35 text-indigo-100">
                  <SkillIcon icon={selectedSkill.icon} className="w-3 h-3" />
                  <span className="font-mono font-semibold text-indigo-300">
                    {selectedSkill.cmd}
                  </span>
                  <span className="text-slate-200">{selectedSkill.label}</span>
                  {selectedSkill.source !== "builtin" && (
                    <span className="px-1.5 py-0.5 rounded text-[10px] bg-tint-strong text-indigo-200/85 leading-none max-w-[120px] truncate">
                      {selectedSkill.source === "user"
                        ? t("composer.skillSourceUser")
                        : selectedSkill.projectName ||
                          t("composer.skillSourceWorkspace")}
                    </span>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      setSelectedSkillId(null);
                      focusComposer();
                    }}
                    title={t("common.actions.cancel")}
                    className="ml-0.5 p-0.5 rounded hover:bg-white/10 text-indigo-200/80 hover:text-slate-100 transition-colors cursor-pointer"
                  >
                    <X className="w-3 h-3" />
                  </button>
                </span>
                <span className="text-[11px] text-slate-500 truncate">
                  {selectedSkill.desc}
                </span>
              </div>
            )}

            {liveMentions.length > 0 && (
              <div
                className={`px-3 ${
                  selectedSkill ? "pt-1.5" : "pt-2.5"
                }`}
              >
                <MentionChipBar
                  mentions={liveMentions}
                  surface="composer"
                  onRemove={handleRemoveMention}
                />
              </div>
            )}

            <textarea
              ref={textareaRef}
              rows={2}
              value={input}
              onChange={(e) => {
                const v = e.target.value;
                setInput(v);
                if (paletteDismissedFor !== null && v !== paletteDismissedFor) {
                  setPaletteDismissedFor(null);
                }
              }}
              onKeyDown={handleKeyDown}
              onPaste={handlePaste}
              placeholder={
                selectedSkill?.placeholder || t("composer.placeholder")
              }
              className={`w-full resize-none bg-transparent px-3.5 ${
                quote || selectedSkill || mentions.length > 0 ? "pt-2" : "pt-3"
              } pb-1.5 text-[13.5px] leading-[1.6] text-slate-100 placeholder:text-slate-500 focus:outline-none`}
            />

            <div className="px-2.5 pb-2 pt-1 flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                {onChangeDefaultWorkerProvider && (
                  <EngineConfigPopover
                    role="worker"
                    providerId={defaultWorkerProvider}
                    modelValue={workerModel}
                    modeValue={defaultWorkerMode}
                    autonomyValue={defaultAutonomyLevel}
                    providers={providers}
                    agyModels={models}
                    onChangeProvider={onChangeDefaultWorkerProvider}
                    onChangeModel={onChangeWorkerModel ?? (() => {})}
                    onChangeMode={onChangeWorkerMode}
                    onChangeAutonomyLevel={onChangeAutonomyLevel}
                  />
                )}

                {onChangeAutonomyLevel && (
                  <AutonomyLevelPopover
                    value={defaultAutonomyLevel}
                    onChange={onChangeAutonomyLevel}
                  />
                )}

                <button
                  type="button"
                  onClick={() => insertTrigger("@")}
                  disabled={isWorking || !hasMentionTargets}
                  title={t("composer.mentionProjectTitle")}
                  className="group inline-flex items-center gap-1.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-tint transition-colors cursor-pointer disabled:opacity-35"
                >
                  <kbd className="inline-flex items-center justify-center w-4 h-4 rounded bg-tint border border-line group-hover:border-indigo-400/40 group-hover:text-indigo-200 font-mono text-[10.5px] leading-none text-slate-300 transition-colors">
                    @
                  </kbd>
                  <span className="hidden sm:inline">
                    {t("composer.mentionProject")}
                  </span>
                </button>

                <button
                  type="button"
                  onClick={() => insertTrigger("/")}
                  disabled={isWorking}
                  title={t("composer.slashMenuTitle")}
                  className="group inline-flex items-center gap-1.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-tint transition-colors cursor-pointer disabled:opacity-35"
                >
                  <kbd className="inline-flex items-center justify-center w-4 h-4 rounded bg-tint border border-line group-hover:border-indigo-400/40 group-hover:text-indigo-200 font-mono text-[10.5px] leading-none text-slate-300 transition-colors">
                    /
                  </kbd>
                  <span className="hidden sm:inline">
                    {t("composer.slashMenu")}
                  </span>
                </button>

                <button
                  type="button"
                  onClick={handlePickImages}
                  disabled={uploadingImage || isWorking}
                  title={t("composer.attachImageTitle")}
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-tint transition-colors cursor-pointer disabled:opacity-35"
                >
                  <Paperclip className="w-3.5 h-3.5" />
                </button>

                {hasMessages && (
                  <ConfirmPopover
                    title={t("common.confirm.resetMasterTitle")}
                    description={t("common.confirm.resetMasterDesc")}
                    okText={t("common.confirm.resetMasterOk")}
                    cancelText={t("common.actions.cancel")}
                    onConfirm={handleResetSession}
                    disabled={isWorking}
                  >
                    <button
                      type="button"
                      disabled={isWorking}
                      title={t("composer.newSessionTitle")}
                      className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11.5px] text-slate-500 hover:text-slate-200 hover:bg-tint transition-colors cursor-pointer disabled:opacity-35"
                    >
                      <RotateCcw className="w-3 h-3" />
                      <span className="hidden sm:inline">
                        {t("composer.newSession")}
                      </span>
                    </button>
                  </ConfirmPopover>
                )}
              </div>

              <div className="flex items-center gap-2 shrink-0">
                {!hasMessages && (
                  <span className="hidden md:inline text-[10.5px] text-slate-500 font-mono">
                    {t("composer.shortcutHint")}
                  </span>
                )}
                {isWorking ? (
                  <button
                    type="button"
                    onClick={handleCancelMaster}
                    title={t("composer.stopTurnTitle")}
                    className="w-8 h-8 rounded-full flex items-center justify-center bg-rose-500/20 text-rose-300 border border-rose-400/35 hover:bg-rose-500/30 transition-colors cursor-pointer"
                  >
                    <Square className="w-3 h-3 fill-current" />
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={() => void handleSubmit()}
                    disabled={!canSend}
                    title={t("composer.sendTitle")}
                    className="w-8 h-8 rounded-full flex items-center justify-center bg-indigo-500 hover:bg-indigo-400 text-white disabled:bg-tint-strong disabled:text-slate-400 disabled:hover:bg-tint-strong disabled:cursor-not-allowed transition-colors cursor-pointer"
                  >
                    <ArrowUp className="w-4 h-4" />
                  </button>
                )}
              </div>
            </div>
          </div>
        </div>
      </div>
    );
  }
);

