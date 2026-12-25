import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ConfirmPopover } from "./ConfirmPopover";
import {
  ArrowUp,
  AtSign,
  Compass,
  Cpu,
  FileDiff,
  FolderGit2,
  FolderPlus,
  GitMerge,
  HelpCircle,
  History,
  ImagePlus,
  ListChecks,
  Loader2,
  RotateCcw,
  SearchCode,
  Slash,
  SlidersHorizontal,
  Sparkles,
  Square,
  Terminal,
  Trash2,
  Users,
  Wrench,
  Zap,
} from "lucide-react";
import type {
  ModelInfo,
  Project,
  ProviderBinaryStatus,
  Task,
} from "../types";
import { EngineConfigPopover } from "./EngineConfigPopover";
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

interface SlashCommandDef {
  cmd: string;
  label: string;
  desc: string;
  icon: React.ReactNode;
  template: string;
  autoSend?: boolean;
  action?: "open_onboarding";
}

type PaletteItem =
  | { kind: "slash"; key: string; cmd: SlashCommandDef }
  | { kind: "project"; key: string; project: Project }
  | { kind: "task"; key: string; task: Task };

/* ============================================================================
 * Island 3: Zero-lag Native Composer (Supports Folder & Image Drop + @ + /)
 * ============================================================================ */
interface MasterComposerProps {
  projects: Project[];
  activeTasks: Task[];
  models: ModelInfo[];
  masterProvider?: string;
  masterModel: string;
  providers: ProviderBinaryStatus[];
  defaultWorkerProvider: string;
  workerModel?: string;
  defaultWorkerMode?: string;
  hasMessages: boolean;
  isWorking: boolean;
  nativeDropEnabled: boolean;
  nextActions: NextActionChip[];
  prefillInput?: string;
  onClearPrefill?: () => void;
  onChangeMasterProvider?: (provider: string) => void;
  onChangeMasterModel: (model: string) => void;
  onChangeDefaultWorkerProvider?: (provider: string) => void;
  onChangeWorkerModel?: (model: string) => void;
  onChangeWorkerMode?: (mode: string) => void;
  onSend: (text: string, attachmentIds: string[]) => Promise<void>;
  onCancelMaster: () => void;
  onReset: () => Promise<void>;
  onSendingChange: (sending: boolean) => void;
  onBeforeSendScroll: () => void;
  onDragOverChange: (over: boolean) => void;
  onOpenOnboarding?: () => void;
}

export const MasterComposer = React.memo<MasterComposerProps>(
  ({
    projects,
    activeTasks,
    models,
    masterProvider = "agy",
    masterModel,
    providers,
    defaultWorkerProvider,
    workerModel = "",
    defaultWorkerMode = "turbo",
    hasMessages,
    isWorking,
    nativeDropEnabled,
    nextActions,
    prefillInput,
    onClearPrefill,
    onChangeMasterProvider,
    onChangeMasterModel,
    onChangeDefaultWorkerProvider,
    onChangeWorkerModel,
    onChangeWorkerMode,
    onSend,
    onCancelMaster,
    onReset,
    onSendingChange,
    onBeforeSendScroll,
    onDragOverChange,
    onOpenOnboarding,
  }) => {
    const { t, locale } = useI18n();
    const [input, setInput] = useState("");
    const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
    const [uploadingImage, setUploadingImage] = useState(false);
    const [attachError, setAttachError] = useState<string | null>(null);
    const [paletteIdx, setPaletteIdx] = useState(0);
    const [paletteDismissedFor, setPaletteDismissedFor] = useState<string | null>(
      null
    );
    const textareaRef = useRef<HTMLTextAreaElement>(null);
    const inputRef = useRef(input);
    inputRef.current = input;

    const slashCommands = useMemo<SlashCommandDef[]>(
      () => [
        {
          cmd: "/add",
          label: t("composer.slash.add.label"),
          desc: t("composer.slash.add.desc"),
          icon: <FolderPlus className="w-3.5 h-3.5 text-indigo-400" />,
          template: t("composer.slash.add.template"),
        },
        {
          cmd: "/config",
          label: t("composer.slash.config.label"),
          desc: t("composer.slash.config.desc"),
          icon: <SlidersHorizontal className="w-3.5 h-3.5 text-sky-300" />,
          template: t("composer.slash.config.template"),
          autoSend: true,
        },
        {
          cmd: "/status",
          label: t("composer.slash.status.label"),
          desc: t("composer.slash.status.desc"),
          icon: <ListChecks className="w-3.5 h-3.5 text-emerald-400" />,
          template: t("composer.slash.status.template"),
          autoSend: true,
        },
        {
          cmd: "/diff",
          label: locale === "en-US" ? "Open Latest Project Diff" : "直出项目最新 Diff",
          desc:
            locale === "en-US"
              ? "Instantly open working tree or latest commit side-by-side diff"
              : "毫秒级打开工作区改动或最新提交双栏 Diff",
          icon: <FileDiff className="w-3.5 h-3.5 text-indigo-300" />,
          template:
            locale === "en-US"
              ? "Open the latest code diff for project: "
              : "直接打开以下项目的最新代码 Diff：",
        },
        {
          cmd: "/guide",
          label: locale === "en-US" ? "Open Quickstart Guide" : "打开新手指引",
          desc:
            locale === "en-US"
              ? "Open the 60-second quickstart checklist & interactive tour"
              : "打开 60 秒交互式快速上手指南与界面导览",
          icon: <HelpCircle className="w-3.5 h-3.5 text-cyan-400" />,
          template: "",
          action: "open_onboarding",
        },
        {
          cmd: "/team",
          label:
            locale === "en-US"
              ? "Cross-CLI Agent Team"
              : "跨引擎协作小队",
          desc:
            locale === "en-US"
              ? "Auto-team up models to code, review, or coordinate across repos"
              : "自动组队协作（如开发 + 异构审查、或前后端跨仓联动）",
          icon: <Users className="w-3.5 h-3.5 text-emerald-400" />,
          template:
            locale === "en-US"
              ? "Form a team to implement and review @"
              : "拉一个协作小队（开发 + 审查）完成以下任务：@",
        },
        {
          cmd: "/swarm",
          label:
            locale === "en-US"
              ? "Native Multi-Agent Swarm"
              : "深度多 Agent 攻坚",
          desc:
            locale === "en-US"
              ? "Run engine-native multi-agent mode for complex single-repo work"
              : "开启当前引擎原生多 Agent 深度拆解攻坚（Swarm / Batch）",
          icon: <Zap className="w-3.5 h-3.5 text-violet-400" />,
          template:
            locale === "en-US"
              ? "Use deep multi-agent swarm mode to tackle @"
              : "用深度多 Agent 攻坚模式处理 @",
        },
        {
          cmd: "/fix",
          label: t("composer.slash.fix.label"),
          desc: t("composer.slash.fix.desc"),
          icon: <Wrench className="w-3.5 h-3.5 text-amber-400" />,
          template: t("composer.slash.fix.template"),
        },
        {
          cmd: "/plan",
          label: t("composer.slash.plan.label"),
          desc: t("composer.slash.plan.desc"),
          icon: <Compass className="w-3.5 h-3.5 text-sky-400" />,
          template: t("composer.slash.plan.template"),
        },
        {
          cmd: "/review",
          label: t("composer.slash.review.label"),
          desc: t("composer.slash.review.desc"),
          icon: <SearchCode className="w-3.5 h-3.5 text-violet-400" />,
          template: t("composer.slash.review.template"),
        },
        {
          cmd: "/merge",
          label: t("composer.slash.merge.label"),
          desc: t("composer.slash.merge.desc"),
          icon: <GitMerge className="w-3.5 h-3.5 text-emerald-300" />,
          template: t("composer.slash.merge.template"),
        },
        {
          cmd: "/clean",
          label: t("composer.slash.clean.label"),
          desc: t("composer.slash.clean.desc"),
          icon: <Trash2 className="w-3.5 h-3.5 text-slate-400" />,
          template: t("composer.slash.clean.template"),
          autoSend: true,
        },
      ],
      [t, locale]
    );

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
      if (prefillInput) {
        setInput(prefillInput);
        focusComposer();
        onClearPrefill?.();
      }
    }, [prefillInput, onClearPrefill, focusComposer]);

    const triggerMatch = useMemo(() => {
      if (paletteDismissedFor === input) return null;
      const slashMatch = input.match(/^\/([a-zA-Z0-9_-]*)$/);
      if (slashMatch) {
        return {
          mode: "slash" as const,
          query: slashMatch[1].toLowerCase(),
          start: 0,
        };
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
    }, [input, paletteDismissedFor]);

    const paletteItems = useMemo<PaletteItem[]>(() => {
      if (!triggerMatch) return [];
      const q = triggerMatch.query;
      if (triggerMatch.mode === "slash") {
        return slashCommands.filter(
          (c) =>
            !q ||
            c.cmd.slice(1).includes(q) ||
            c.label.toLowerCase().includes(q) ||
            c.desc.toLowerCase().includes(q)
        ).map((cmd) => ({ kind: "slash", key: cmd.cmd, cmd }));
      }
      const items: PaletteItem[] = [];
      for (const p of projects) {
        if (
          !q ||
          p.name.toLowerCase().includes(q) ||
          p.description.toLowerCase().includes(q)
        ) {
          items.push({ kind: "project", key: `p:${p.id}`, project: p });
        }
      }
      for (const t of activeTasks.slice(0, 6)) {
        if (
          !q ||
          t.title.toLowerCase().includes(q) ||
          t.projectName.toLowerCase().includes(q)
        ) {
          items.push({ kind: "task", key: `t:${t.id}`, task: t });
        }
      }
      return items.slice(0, 10);
    }, [triggerMatch, slashCommands, projects, activeTasks]);

    useEffect(() => {
      setPaletteIdx(0);
    }, [triggerMatch?.mode, triggerMatch?.query]);

    const handleSubmit = useCallback(
      async (val?: string) => {
        const text = (val ?? inputRef.current).trim();
        if (text === "/guide" && onOpenOnboarding) {
          setInput("");
          setPaletteDismissedFor(null);
          onOpenOnboarding();
          return;
        }
        const attIds = attachments.map((a) => a.meta.id);
        if ((!text && attIds.length === 0) || isWorking) return;
        setInput("");
        setAttachments([]);
        setAttachError(null);
        setPaletteDismissedFor(null);
        onBeforeSendScroll();
        onSendingChange(true);
        try {
          await onSend(text, attIds);
        } finally {
          onSendingChange(false);
        }
      },
      [
        attachments,
        isWorking,
        onBeforeSendScroll,
        onSendingChange,
        onSend,
        onOpenOnboarding,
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
          if (classified.images.length > 0) {
            setUploadingImage(true);
            try {
              const { added, error } = await uploadImagePaths(
                classified.images,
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
            classified.images.length === 0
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

    const applyPaletteItem = (item: PaletteItem) => {
      if (!triggerMatch) return;
      if (item.kind === "slash") {
        if (item.cmd.action === "open_onboarding") {
          setInput("");
          setPaletteDismissedFor(null);
          onOpenOnboarding?.();
          return;
        }
        if (item.cmd.autoSend) {
          setInput("");
          void handleSubmit(item.cmd.template);
        } else {
          setInput(item.cmd.template);
          focusComposer();
        }
        return;
      }
      const prefix = input.slice(0, triggerMatch.start);
      if (item.kind === "project") {
        setInput(`${prefix}@${item.project.name} `);
      } else {
        const hasDuplicateTitle =
          activeTasks.filter((t) => t.title === item.task.title).length > 1;
        const mention =
          locale === "en-US"
            ? hasDuplicateTitle
              ? `"${item.task.title}" (${item.task.projectName})`
              : `"${item.task.title}"`
            : hasDuplicateTitle
            ? `「${item.task.title}」(${item.task.projectName})`
            : `「${item.task.title}」`;
        setInput(`${prefix}${mention} `);
      }
      focusComposer();
    };

    const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      if (e.nativeEvent.isComposing) return;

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
          applyPaletteItem(paletteItems[paletteIdx] ?? paletteItems[0]);
          return;
        }
        if (e.key === "Escape") {
          e.preventDefault();
          setPaletteDismissedFor(input);
          return;
        }
      }

      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        void handleSubmit();
      }
    };

    const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
      if (e.clipboardData?.files && e.clipboardData.files.length > 0) {
        const hasImg = Array.from(e.clipboardData.files).some((f) =>
          f.type.startsWith("image/")
        );
        if (hasImg) {
          e.preventDefault();
          void handlePasteFiles(e.clipboardData.files);
        }
      }
    };

    const insertTrigger = (char: "@" | "/") => {
      setPaletteDismissedFor(null);
      if (char === "/") {
        setInput("/");
      } else {
        setInput((prev) =>
          !prev || /\s$/.test(prev) ? `${prev}@` : `${prev} @`
        );
      }
      focusComposer();
    };

    const canSend = Boolean(input.trim() || attachments.length > 0);

    return (
      <div className="px-4 pt-2.5 pb-3.5 border-t border-white/[0.06] bg-[#0a0d14] shrink-0">
        <div className="max-w-[880px] xl:max-w-[960px] 2xl:max-w-[1040px] mx-auto w-full relative space-y-1.5">
          {/* Floating @ / Slash Palette */}
          {paletteItems.length > 0 && triggerMatch && (
            <div className="absolute bottom-full left-0 right-0 mb-2 z-20 rounded-xl bg-[#131826] border border-indigo-400/30 shadow-[0_14px_40px_rgba(0,0,0,0.65)] overflow-hidden">
              <div className="px-3 py-1.5 border-b border-white/[0.06] flex items-center justify-between text-[11px] text-slate-400">
                <span>
                  {triggerMatch.mode === "slash"
                    ? t("composer.paletteSlashHeader")
                    : t("composer.paletteMentionHeader")}
                </span>
                <span className="font-mono text-[10px] text-slate-500">
                  {t("composer.paletteKeyHint")}
                </span>
              </div>
              <div className="max-h-64 overflow-y-auto p-1">
                {paletteItems.map((item, idx) => {
                  const active = idx === paletteIdx;
                  if (item.kind === "slash") {
                    return (
                      <button
                        key={item.key}
                        type="button"
                        onMouseEnter={() => setPaletteIdx(idx)}
                        onMouseDown={(e) => {
                          e.preventDefault();
                          applyPaletteItem(item);
                        }}
                        className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
                          active
                            ? "bg-indigo-500/20 text-white"
                            : "text-slate-300 hover:bg-white/[0.05]"
                        }`}
                      >
                        <div className="flex items-center gap-2.5 min-w-0">
                          {item.cmd.icon}
                          <span className="font-mono text-[12px] font-semibold text-indigo-300 shrink-0">
                            {item.cmd.cmd}
                          </span>
                          <span className="text-[12.5px] font-medium truncate">
                            {item.cmd.label}
                          </span>
                        </div>
                        <span className="text-[11px] text-slate-400 truncate max-w-[46%]">
                          {item.cmd.desc}
                        </span>
                      </button>
                    );
                  }
                  if (item.kind === "project") {
                    return (
                      <button
                        key={item.key}
                        type="button"
                        onMouseEnter={() => setPaletteIdx(idx)}
                        onMouseDown={(e) => {
                          e.preventDefault();
                          applyPaletteItem(item);
                        }}
                        className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
                          active
                            ? "bg-indigo-500/20 text-white"
                            : "text-slate-300 hover:bg-white/[0.05]"
                        }`}
                      >
                        <div className="flex items-center gap-2 min-w-0">
                          <FolderGit2 className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
                          <span className="text-[12.5px] font-medium text-slate-100 shrink-0">
                            @{item.project.name}
                          </span>
                          {item.project.description && (
                            <span className="text-[11px] text-slate-400 truncate">
                              {item.project.description}
                            </span>
                          )}
                        </div>
                        <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-white/[0.06] text-slate-400 shrink-0">
                          {t("composer.badgeProject")}
                        </span>
                      </button>
                    );
                  }
                  return (
                    <button
                      key={item.key}
                      type="button"
                      onMouseEnter={() => setPaletteIdx(idx)}
                      onMouseDown={(e) => {
                        e.preventDefault();
                        applyPaletteItem(item);
                      }}
                      className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
                        active
                          ? "bg-indigo-500/20 text-white"
                          : "text-slate-300 hover:bg-white/[0.05]"
                      }`}
                    >
                      <div className="flex items-center gap-2 min-w-0">
                        <span
                          className={`w-2 h-2 rounded-full shrink-0 ${
                            item.task.status === "running"
                              ? "bg-sky-400"
                              : item.task.status === "waiting_input"
                              ? "bg-amber-400"
                              : item.task.status === "error"
                              ? "bg-rose-400"
                              : "bg-emerald-400"
                          }`}
                        />
                        <span className="text-[11px] text-indigo-300 shrink-0">
                          [{item.task.projectName}]
                        </span>
                        <span className="text-[12.5px] text-slate-200 truncate">
                          {item.task.title}
                        </span>
                      </div>
                      <span className="text-[10.5px] font-mono text-slate-500 shrink-0">
                        {t("composer.badgeTask")}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {attachError && (
            <p className="text-[11.5px] text-rose-300 px-1">{attachError}</p>
          )}

          {/* Contextual Next-Action Suggestions derived from Master's latest reply */}
          {!isWorking && !input.trim() && nextActions.length > 0 && (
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
            className="rounded-2xl bg-[#131722] border border-white/[0.09] focus-within:border-indigo-500/55 focus-within:shadow-[0_0_0_3px_rgba(99,102,241,0.14)] transition-all overflow-hidden"
          >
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
              placeholder={t("composer.placeholder")}
              className="w-full resize-none bg-transparent px-3.5 pt-3 pb-1.5 text-[13.5px] leading-[1.6] text-slate-100 placeholder:text-slate-500 focus:outline-none"
            />

            <div className="px-2.5 pb-2 pt-1 flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                <EngineConfigPopover
                  role="master"
                  providerId={masterProvider}
                  modelValue={masterModel}
                  providers={providers}
                  agyModels={models}
                  disabled={isWorking}
                  onChangeProvider={onChangeMasterProvider ?? (() => {})}
                  onChangeModel={onChangeMasterModel}
                />

                {onChangeDefaultWorkerProvider && (
                  <EngineConfigPopover
                    role="worker"
                    providerId={defaultWorkerProvider}
                    modelValue={workerModel}
                    modeValue={defaultWorkerMode}
                    providers={providers}
                    agyModels={models}
                    onChangeProvider={onChangeDefaultWorkerProvider}
                    onChangeModel={onChangeWorkerModel ?? (() => {})}
                    onChangeMode={onChangeWorkerMode}
                  />
                )}

                <button
                  type="button"
                  onClick={() => insertTrigger("@")}
                  disabled={isWorking || projects.length === 0}
                  title={t("composer.mentionProjectTitle")}
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                >
                  <AtSign className="w-3.5 h-3.5" />
                  <span className="hidden sm:inline">
                    {t("composer.mentionProject")}
                  </span>
                </button>

                <button
                  type="button"
                  onClick={() => insertTrigger("/")}
                  disabled={isWorking}
                  title={t("composer.slashMenuTitle")}
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                >
                  <Slash className="w-3.5 h-3.5" />
                  <span className="hidden sm:inline">
                    {t("composer.slashMenu")}
                  </span>
                </button>

                <button
                  type="button"
                  onClick={handlePickImages}
                  disabled={uploadingImage || isWorking}
                  title={t("composer.attachImageTitle")}
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                >
                  <ImagePlus className="w-3.5 h-3.5" />
                </button>

                {hasMessages && (
                  <ConfirmPopover
                    title={t("common.confirm.resetMasterTitle")}
                    description={t("common.confirm.resetMasterDesc")}
                    okText={t("common.confirm.resetMasterOk")}
                    cancelText={t("common.actions.cancel")}
                    onConfirm={onReset}
                    disabled={isWorking}
                  >
                    <button
                      type="button"
                      disabled={isWorking}
                      title={t("composer.newSessionTitle")}
                      className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11.5px] text-slate-500 hover:text-slate-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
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
                <span className="hidden md:inline text-[10.5px] text-slate-500 font-mono">
                  {t("composer.shortcutHint")}
                </span>
                {isWorking ? (
                  <button
                    type="button"
                    onClick={onCancelMaster}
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
                    className="w-8 h-8 rounded-full flex items-center justify-center bg-indigo-500 hover:bg-indigo-400 text-white disabled:opacity-30 disabled:hover:bg-indigo-500 transition-colors cursor-pointer"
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

