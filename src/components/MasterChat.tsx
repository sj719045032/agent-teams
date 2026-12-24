import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DarkSelect } from "./DarkSelect";
import { ConfirmPopover } from "./ConfirmPopover";
import {
  Sparkles,
  RotateCcw,
  Bell,
  FolderPlus,
  FolderGit2,
  User,
  Zap,
  Compass,
  ListChecks,
  Cpu,
  ArrowDown,
  ArrowUp,
  Square,
  ImagePlus,
  AtSign,
  Slash,
  CheckCircle2,
  Loader2,
  XCircle,
  GitMerge,
  SearchCode,
  Wrench,
  History,
  SlidersHorizontal,
  Trash2,
} from "lucide-react";
import type {
  MasterBusyEvent,
  MasterMessage,
  MasterStreamEvent,
  MasterTraceEvent,
  ModelInfo,
  Project,
  Task,
} from "../types";
import { api } from "../lib/api";
import { formatRelativeTime } from "../lib/format";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
import { InlineTaskCard } from "./InlineTaskCard";
import type { ArtifactTab } from "./TaskArtifactDrawer";
import {
  AttachmentGallery,
  PendingAttachmentBar,
  pickAndUploadImages,
  uploadImageFiles,
  uploadImagePaths,
  useNativeImageDrop,
  type PendingAttachment,
} from "./AttachmentStrip";

interface MasterChatProps {
  messages: MasterMessage[];
  tasks: Task[];
  projects: Project[];
  busy: MasterBusyEvent;
  stream: MasterStreamEvent;
  trace: MasterTraceEvent;
  models: ModelInfo[];
  masterModel: string;
  nativeDropEnabled?: boolean;
  onChangeMasterModel: (model: string) => void;
  onSend: (text: string, attachmentIds: string[]) => Promise<void>;
  onCancelMaster: () => void;
  onReset: () => Promise<void>;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
  prefillInput?: string;
  onClearPrefill?: () => void;
}

interface SlashCommandDef {
  cmd: string;
  label: string;
  desc: string;
  icon: React.ReactNode;
  template: string;
  autoSend?: boolean;
}

const INITIAL_VISIBLE_MESSAGES = 24;
const LOAD_MORE_STEP = 30;

const SLASH_COMMANDS: SlashCommandDef[] = [
  {
    cmd: "/add",
    label: "扫描或接入本地项目",
    desc: "自动扫描本地 git 仓库或按路径接入项目",
    icon: <FolderPlus className="w-3.5 h-3.5 text-indigo-400" />,
    template: "请扫描本地目录 ~/work 和 ~/learn 下的 git 仓库，列出可接入的项目。",
    autoSend: true,
  },
  {
    cmd: "/config",
    label: "查看与调整全局配置",
    desc: "列出默认权限、模型、IDE、通知与超时设置",
    icon: <SlidersHorizontal className="w-3.5 h-3.5 text-sky-300" />,
    template:
      "请列出当前全局偏好配置（默认权限模式、总控与工作模型、IDE 命令、桌面通知、超时提醒），方便我直接对话调整。",
    autoSend: true,
  },
  {
    cmd: "/status",
    label: "全局进度巡检",
    desc: "汇总所有项目与活跃任务状态",
    icon: <ListChecks className="w-3.5 h-3.5 text-emerald-400" />,
    template:
      "汇总当前所有已接入项目与活跃任务的最新进度，指出需要我决策或验收的事项。",
    autoSend: true,
  },
  {
    cmd: "/fix",
    label: "Turbo 修复并验证",
    desc: "自动修改代码并运行测试验证",
    icon: <Wrench className="w-3.5 h-3.5 text-amber-400" />,
    template: "使用 turbo 模式派发任务修复以下问题，完成后自动跑通构建与测试：",
  },
  {
    cmd: "/plan",
    label: "只读分析方案",
    desc: "只读调研并输出方案，严禁修改代码",
    icon: <Compass className="w-3.5 h-3.5 text-sky-400" />,
    template: "做只读代码分析并输出优化方案（严禁修改任何代码）：",
  },
  {
    cmd: "/review",
    label: "深度 Code Review",
    desc: "按 P0/P1/P2 输出只读评审清单",
    icon: <SearchCode className="w-3.5 h-3.5 text-violet-400" />,
    template:
      "对以下分支或 PR 做深度只读 Code Review（不改代码），按 P0/P1/P2 输出问题清单：",
  },
  {
    cmd: "/merge",
    label: "合并 Worktree",
    desc: "检查已完成的 Worktree 分支并合回主分支",
    icon: <GitMerge className="w-3.5 h-3.5 text-emerald-300" />,
    template: "检查当前所有已完成的 Worktree 任务，列出 Diff 概况并帮我合回主分支。",
  },
  {
    cmd: "/clean",
    label: "归档与清理工作区",
    desc: "一键归档已完成任务，检查可清理的 Worktree",
    icon: <Trash2 className="w-3.5 h-3.5 text-slate-400" />,
    template:
      "帮我把所有已完成的任务归档，并检查有哪些可清理的旧 Worktree 分支。",
    autoSend: true,
  },
];

interface NextActionChip {
  label: string;
  prompt: string;
  send: boolean;
}

/** Strips <next_actions>...</next_actions> (including partial streaming tail) and extracts action chips. */
function parseNextActions(raw: string): {
  cleanText: string;
  actions: NextActionChip[];
} {
  const fullRe = /<next_actions>\s*([\s\S]*?)\s*<\/next_actions>/gi;
  let actions: NextActionChip[] = [];
  let match: RegExpExecArray | null;
  while ((match = fullRe.exec(raw)) !== null) {
    try {
      const parsed = JSON.parse(match[1].trim());
      if (Array.isArray(parsed)) {
        actions = parsed
          .filter(
            (x) =>
              x &&
              typeof x.label === "string" &&
              typeof x.prompt === "string" &&
              x.label.trim() &&
              x.prompt.trim()
          )
          .slice(0, 3)
          .map((x) => ({
            label: x.label.trim().slice(0, 20),
            prompt: x.prompt.trim(),
            send: x.send !== false,
          }));
      }
    } catch {
      // ignore malformed JSON
    }
  }
  let cleanText = raw.replace(fullRe, "");
  // Hide incomplete trailing <next_actions... (or any partial prefix like `<`, `<n`, `<next_`) while streaming
  const partialIdx = cleanText.lastIndexOf("<next_actions");
  if (partialIdx !== -1) {
    cleanText = cleanText.slice(0, partialIdx);
  } else {
    const tagPrefix = "<next_actions";
    const lastLt = cleanText.lastIndexOf("<");
    if (lastLt !== -1 && cleanText.length - lastLt < tagPrefix.length) {
      const tail = cleanText.slice(lastLt).toLowerCase();
      if (tagPrefix.startsWith(tail)) {
        cleanText = cleanText.slice(0, lastLt);
      }
    }
  }
  return { cleanText: cleanText.trimEnd(), actions };
}

/** Zero-latency fallback suggestions for older messages or when Master omits <next_actions>. */
function inferFallbackActions(
  msg: MasterMessage,
  taskMap: Map<string, Task>
): NextActionChip[] {
  if (msg.role === "user") return [];
  const chips: NextActionChip[] = [];
  const related = msg.relatedTaskIds
    .map((id) => taskMap.get(id))
    .filter((t): t is Task => Boolean(t));
  const text = msg.content;

  const waiting = related.find((t) => t.status === "waiting_input");
  const errored = related.find((t) => t.status === "error");
  const doneWorktree = related.find(
    (t) => t.status === "done" && t.isolationType === "worktree"
  );
  const doneReadOnly = related.find(
    (t) =>
      t.status === "done" &&
      t.diffFilesCount === 0 &&
      t.diffAdditions === 0 &&
      t.diffDeletions === 0
  );
  const doneAny = related.find((t) => t.status === "done");

  if (waiting) {
    chips.push({
      label: "放行并继续执行",
      prompt: `批准 [${waiting.projectName}] 任务「${waiting.title}」(${waiting.id.slice(0, 8)}) 的权限请求并切 Turbo 继续完成。`,
      send: true,
    });
  }
  if (errored) {
    chips.push({
      label: "重试该任务",
      prompt: `请重试 [${errored.projectName}] 任务「${errored.title}」(${errored.id.slice(0, 8)})。`,
      send: true,
    });
  }
  if (doneWorktree) {
    chips.push({
      label: "检查 Diff 并合回主分支",
      prompt: `检查 [${doneWorktree.projectName}] 任务「${doneWorktree.title}」(${doneWorktree.id.slice(0, 8)}) 的 Diff，没问题就直接合回主分支。`,
      send: true,
    });
  }
  if (doneReadOnly && /P0|P1|优化|修复|清单|问题/.test(text)) {
    chips.push({
      label: "按清单派发优化任务",
      prompt: `基于 [${doneReadOnly.projectName}] 任务「${doneReadOnly.title}」(${doneReadOnly.id.slice(0, 8)}) 的结论，按优先级派发代码修复与优化任务并验证测试。`,
      send: true,
    });
  }
  if (doneAny) {
    chips.push({
      label: "归档已完成任务",
      prompt:
        related.filter((t) => t.status === "done").length > 1
          ? "帮我把这几个已完成的任务归档。"
          : `帮我归档任务「${doneAny.title}」(${doneAny.id.slice(0, 8)})。`,
      send: true,
    });
  }

  if (chips.length === 0) {
    if (/扫描|git 仓库|可接入/.test(text)) {
      chips.push({
        label: "接入上述新仓库",
        prompt: "帮我把上面未接入的仓库添加到项目列表：",
        send: false,
      });
    } else if (/全局配置|偏好|权限模式|IDE/.test(text)) {
      chips.push({
        label: "修改 IDE 为 Cursor",
        prompt: "把外部 IDE 命令改成 cursor",
        send: true,
      });
      chips.push({
        label: "调整模型或偏好",
        prompt: "帮我调整配置：",
        send: false,
      });
    } else if (/建议下一步/.test(text)) {
      chips.push({
        label: "按建议执行下一步",
        prompt: "按你刚才建议的下一步继续执行。",
        send: true,
      });
    }
  }

  return chips.slice(0, 3);
}

type PaletteItem =
  | { kind: "slash"; key: string; cmd: SlashCommandDef }
  | { kind: "project"; key: string; project: Project }
  | { kind: "task"; key: string; task: Task };

/* ============================================================================
 * Island 1: Pure Tailwind Memoized Message Row
 * ============================================================================ */
interface MessageRowProps {
  msg: MasterMessage;
  taskMap: Map<string, Task>;
  onInspectTask: (taskId: string, tab?: ArtifactTab) => void;
  onStopTask: (taskId: string) => void;
  onResumeTask: (task: Task) => void;
  onQuickApprove: (taskId: string) => void;
  onQuickMerge: (taskId: string) => void;
  onArchiveTask: (taskId: string) => void;
  onQuoteTaskToMaster: (task: Task) => void;
}

const MasterMessageRow = React.memo<MessageRowProps>(
  ({
    msg,
    taskMap,
    onInspectTask,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onQuickMerge,
    onArchiveTask,
    onQuoteTaskToMaster,
  }) => {
    const relatedTasks = useMemo(() => {
      if (!msg.relatedTaskIds.length) return [];
      return msg.relatedTaskIds
        .map((tid) => taskMap.get(tid))
        .filter((t): t is Task => Boolean(t));
    }, [msg.relatedTaskIds, taskMap]);

    if (msg.role === "user") {
      return (
        <div className="cv-auto flex items-start justify-end gap-2.5">
          <div className="flex flex-col items-end max-w-[82%] min-w-0">
            <div className="rounded-2xl rounded-tr-sm px-4 py-2.5 text-[13.5px] leading-[1.65] text-white border border-indigo-300/20 bg-gradient-to-br from-indigo-600/92 to-violet-600/86 break-words">
              <div className="whitespace-pre-wrap break-words">{msg.content}</div>
              <AttachmentGallery attachments={msg.attachments} />
            </div>
            <div className="mt-1 flex items-center gap-2 pr-0.5">
              <span className="text-[10.5px] text-slate-500">
                {formatRelativeTime(msg.createdAt)}
              </span>
              <CopyButton text={msg.content} />
            </div>
          </div>
          <div className="w-7 h-7 rounded-full bg-indigo-500/25 border border-indigo-400/35 flex items-center justify-center shrink-0 mt-0.5">
            <User className="w-3.5 h-3.5 text-indigo-200" />
          </div>
        </div>
      );
    }

    const { cleanText } = useMemo(
      () => parseNextActions(msg.content),
      [msg.content]
    );

    const isSystem = msg.role === "system_event";

    return (
      <div className="cv-auto flex items-start gap-2.5">
        <div
          className={`w-7 h-7 rounded-full flex items-center justify-center shrink-0 mt-0.5 border ${
            isSystem
              ? "bg-emerald-500/18 border-emerald-400/30"
              : "bg-indigo-500/18 border-indigo-400/30"
          }`}
        >
          {isSystem ? (
            <Bell className="w-3.5 h-3.5 text-emerald-300" />
          ) : (
            <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
          )}
        </div>

        <div className="flex-1 min-w-0">
          <div className="flex items-center gap-2 mb-1 text-[11.5px]">
            <span
              className={`font-medium ${
                isSystem ? "text-emerald-300" : "text-indigo-300"
              }`}
            >
              {isSystem ? "后台任务自动汇报" : "总控大管家"}
            </span>
            <span className="text-[10.5px] text-slate-500">
              {formatRelativeTime(msg.createdAt)}
            </span>
          </div>

          <div
            className={`rounded-2xl px-4 py-3 border ${
              isSystem
                ? "border-emerald-400/25 bg-gradient-to-br from-emerald-500/[0.07] to-[#121623]"
                : "rounded-tl-sm border-white/[0.07] bg-[#131724]"
            }`}
          >
            <MarkdownBlock content={cleanText} />

            {relatedTasks.length > 0 && (
              <div className="mt-2.5 space-y-1.5">
                {relatedTasks.map((t) => (
                  <InlineTaskCard
                    key={t.id}
                    task={t}
                    onInspectTask={onInspectTask}
                    onStopTask={onStopTask}
                    onResumeTask={onResumeTask}
                    onQuickApprove={onQuickApprove}
                    onQuickMerge={onQuickMerge}
                    onArchiveTask={onArchiveTask}
                    onQuoteTaskToMaster={onQuoteTaskToMaster}
                  />
                ))}
              </div>
            )}
          </div>

          <div className="mt-1 flex items-center gap-2 pl-0.5">
            <CopyButton text={cleanText} />
          </div>
        </div>
      </div>
    );
  },
  (prev, next) => {
    if (prev.msg !== next.msg) return false;
    if (prev.msg.relatedTaskIds.length === 0) return true;
    return prev.msg.relatedTaskIds.every(
      (id) => prev.taskMap.get(id) === next.taskMap.get(id)
    );
  }
);

/* ============================================================================
 * Island 2: Live Streaming + Trace + Loading Section
 * ============================================================================ */
const MasterLiveSection = React.memo<{
  isWorking: boolean;
  busy: MasterBusyEvent;
  stream: MasterStreamEvent;
  trace: MasterTraceEvent;
}>(({ isWorking, busy, stream, trace }) => {
  if (!isWorking && !stream.active && !trace.active) return null;

  return (
    <div className="space-y-3">
      {trace.active && trace.steps.length > 0 && (
        <div className="pl-9">
          <div className="inline-flex flex-wrap items-center gap-1.5 px-3 py-1.5 rounded-xl bg-indigo-500/[0.07] border border-indigo-400/20 text-[11.5px]">
            {trace.steps.map((step, i) => (
              <React.Fragment key={step.id}>
                {i > 0 && <span className="text-slate-600">→</span>}
                <span
                  className={`inline-flex items-center gap-1 ${
                    step.status === "error"
                      ? "text-rose-300"
                      : step.status === "running"
                      ? "text-indigo-200 font-medium"
                      : "text-emerald-300/90"
                  }`}
                >
                  {step.status === "running" && (
                    <Loader2 className="w-3 h-3 animate-spin text-indigo-300" />
                  )}
                  {step.status === "done" && (
                    <CheckCircle2 className="w-3 h-3 text-emerald-400" />
                  )}
                  {step.status === "error" && (
                    <XCircle className="w-3 h-3 text-rose-400" />
                  )}
                  <span>{step.title}</span>
                </span>
              </React.Fragment>
            ))}
          </div>
        </div>
      )}

      {stream.active && stream.text ? (
        <div className="flex items-start gap-2.5">
          <div className="w-7 h-7 rounded-full bg-indigo-500/18 border border-indigo-400/30 flex items-center justify-center shrink-0 mt-0.5">
            <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2 mb-1 text-[11.5px]">
              <span className="font-medium text-indigo-300">
                {stream.role === "system_event" ? "后台任务自动汇报" : "总控大管家"}
              </span>
              <span className="text-[10.5px] text-slate-500">输出中…</span>
            </div>
            <div className="rounded-2xl rounded-tl-sm px-4 py-3 border border-indigo-400/25 bg-[#131724]">
              <MarkdownBlock
                content={parseNextActions(stream.text).cleanText}
                isStreaming
              />
            </div>
            <div className="mt-1 h-[22px]" />
          </div>
        </div>
      ) : isWorking ? (
        <div className="flex items-start gap-2.5">
          <div className="w-7 h-7 rounded-full bg-indigo-500/18 border border-indigo-400/30 flex items-center justify-center shrink-0 mt-0.5">
            <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2 mb-1 text-[11.5px] text-indigo-300">
              <span>{busy.statusText || "总控正在思考并调度..."}</span>
            </div>
            <div className="inline-flex items-center gap-1.5 rounded-2xl rounded-tl-sm px-4 py-3 border border-white/[0.07] bg-[#131724]">
              <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-400" />
              <span className="text-[12.5px] text-slate-400">正在处理中…</span>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
});

/* ============================================================================
 * Island 3: Zero-lag Native Composer (Supports Folder & Image Drop + @ + /)
 * ============================================================================ */
interface MasterComposerProps {
  projects: Project[];
  activeTasks: Task[];
  models: ModelInfo[];
  masterModel: string;
  hasMessages: boolean;
  isWorking: boolean;
  nativeDropEnabled: boolean;
  nextActions: NextActionChip[];
  prefillInput?: string;
  onClearPrefill?: () => void;
  onChangeMasterModel: (model: string) => void;
  onSend: (text: string, attachmentIds: string[]) => Promise<void>;
  onCancelMaster: () => void;
  onReset: () => Promise<void>;
  onSendingChange: (sending: boolean) => void;
  onBeforeSendScroll: () => void;
  onDragOverChange: (over: boolean) => void;
}

const MasterComposer = React.memo<MasterComposerProps>(
  ({
    projects,
    activeTasks,
    models,
    masterModel,
    hasMessages,
    isWorking,
    nativeDropEnabled,
    nextActions,
    prefillInput,
    onClearPrefill,
    onChangeMasterModel,
    onSend,
    onCancelMaster,
    onReset,
    onSendingChange,
    onBeforeSendScroll,
    onDragOverChange,
  }) => {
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

    const focusComposer = useCallback(() => {
      requestAnimationFrame(() => {
        textareaRef.current?.focus();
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
        return SLASH_COMMANDS.filter(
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
    }, [triggerMatch, projects, activeTasks]);

    useEffect(() => {
      setPaletteIdx(0);
    }, [triggerMatch?.mode, triggerMatch?.query]);

    const handleSubmit = useCallback(
      async (val?: string) => {
        const text = (val ?? inputRef.current).trim();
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
      [attachments, isWorking, onBeforeSendScroll, onSendingChange, onSend]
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
              .join("、");
            const msg = `请把拖入的本地目录 ${dirList} 接入项目列表。`;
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
            setAttachError("仅支持拖入项目文件夹或 PNG / JPEG / WebP / GIF 图片");
          }
        } catch (e) {
          setAttachError(String(e));
        }
      },
      [attachments.length, focusComposer, handleSubmit, isWorking]
    );

    useNativeImageDrop(nativeDropEnabled, handleDropPaths, onDragOverChange, true);

    const applyPaletteItem = (item: PaletteItem) => {
      if (!triggerMatch) return;
      if (item.kind === "slash") {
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
        setInput(
          `${prefix}[${item.task.projectName}] 任务「${item.task.title}」(${item.task.id.slice(0, 8)}) `
        );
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

    const modelOptions = useMemo(
      () => [
        { value: "", label: "agy 默认模型" },
        ...models.map((m) => ({ value: m.id, label: m.label })),
      ],
      [models]
    );

    const canSend = Boolean(input.trim() || attachments.length > 0);

    return (
      <div className="px-4 pt-2.5 pb-3.5 border-t border-white/[0.06] bg-[#0a0d14] shrink-0">
        <div className="max-w-[880px] mx-auto w-full relative space-y-1.5">
          {/* Floating @ / Slash Palette */}
          {paletteItems.length > 0 && triggerMatch && (
            <div className="absolute bottom-full left-0 right-0 mb-2 z-20 rounded-xl bg-[#131826] border border-indigo-400/30 shadow-[0_14px_40px_rgba(0,0,0,0.65)] overflow-hidden">
              <div className="px-3 py-1.5 border-b border-white/[0.06] flex items-center justify-between text-[11px] text-slate-400">
                <span>
                  {triggerMatch.mode === "slash"
                    ? "总控能力菜单 (/)"
                    : "提及项目或活跃任务 (@)"}
                </span>
                <span className="font-mono text-[10px] text-slate-500">
                  ↑↓ 选择 · Enter 确认 · Esc 关闭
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
                          项目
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
                        任务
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
                下一步
              </span>
              {nextActions.map((chip, idx) => (
                <button
                  key={`${chip.label}-${idx}`}
                  type="button"
                  title={
                    chip.send
                      ? `${chip.prompt}\n（点击直接发送 · Shift+点击填入编辑）`
                      : `${chip.prompt}\n（点击填入输入框继续补充）`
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
          <div className="rounded-2xl bg-[#131722] border border-white/[0.09] focus-within:border-indigo-500/55 focus-within:shadow-[0_0_0_3px_rgba(99,102,241,0.14)] transition-all overflow-hidden">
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
              placeholder="一切从这里开始：派发任务、管理项目、调整配置 · 输入 / 看全部能力 · 拖入文件夹接入项目"
              className="w-full resize-none bg-transparent px-3.5 pt-3 pb-1.5 text-[13.5px] leading-[1.6] text-slate-100 placeholder:text-slate-500 focus:outline-none"
            />

            <div className="px-2.5 pb-2 pt-1 flex items-center justify-between gap-2">
              <div className="flex items-center gap-1 min-w-0 flex-wrap">
                <DarkSelect
                  searchable
                  searchPlaceholder="搜索模型..."
                  value={masterModel}
                  onChange={onChangeMasterModel}
                  disabled={isWorking}
                  options={modelOptions}
                  dropdownWidth={250}
                  placement="top"
                  prefix={<Cpu className="w-3 h-3 text-indigo-400" />}
                  className="min-w-[155px] max-w-[210px]"
                  variant="filled"
                />

                <button
                  type="button"
                  onClick={() => insertTrigger("@")}
                  disabled={isWorking || projects.length === 0}
                  title="提及项目或任务 (@)"
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                >
                  <AtSign className="w-3.5 h-3.5" />
                  <span className="hidden sm:inline">项目</span>
                </button>

                <button
                  type="button"
                  onClick={() => insertTrigger("/")}
                  disabled={isWorking}
                  title="查看总控全部能力菜单 (/)"
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                >
                  <Slash className="w-3.5 h-3.5" />
                  <span className="hidden sm:inline">能力</span>
                </button>

                <button
                  type="button"
                  onClick={handlePickImages}
                  disabled={uploadingImage || isWorking}
                  title="添加图片附件（或直接 Cmd+V 粘贴截图 / 拖入图片）"
                  className="inline-flex items-center gap-0.5 px-2 py-1 rounded-md text-[11.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                >
                  <ImagePlus className="w-3.5 h-3.5" />
                </button>

                {hasMessages && (
                  <ConfirmPopover
                    title="重置总控对话上下文？"
                    description="仅清空对话记录，所有项目与子 Agent 任务进度均完整保留。"
                    okText="确认重置"
                    cancelText="取消"
                    onConfirm={onReset}
                    disabled={isWorking}
                  >
                    <button
                      type="button"
                      disabled={isWorking}
                      title="重置总控上下文"
                      className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11.5px] text-slate-500 hover:text-slate-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-35"
                    >
                      <RotateCcw className="w-3 h-3" />
                      <span className="hidden sm:inline">新会话</span>
                    </button>
                  </ConfirmPopover>
                )}
              </div>

              <div className="flex items-center gap-2 shrink-0">
                <span className="hidden md:inline text-[10.5px] text-slate-500 font-mono">
                  ⌘K 聚焦 · 拖文件夹接入
                </span>
                {isWorking ? (
                  <button
                    type="button"
                    onClick={onCancelMaster}
                    title="中止当前总控轮次"
                    className="w-8 h-8 rounded-full flex items-center justify-center bg-rose-500/20 text-rose-300 border border-rose-400/35 hover:bg-rose-500/30 transition-colors cursor-pointer"
                  >
                    <Square className="w-3 h-3 fill-current" />
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={() => void handleSubmit()}
                    disabled={!canSend}
                    title="发送 (Enter)"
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

/* ============================================================================
 * Main Single-Canvas MasterChat Shell
 * ============================================================================ */
export const MasterChat: React.FC<MasterChatProps> = React.memo(
  ({
    messages,
    tasks,
    projects,
    busy,
    stream,
    trace,
    models,
    masterModel,
    nativeDropEnabled = true,
    onChangeMasterModel,
    onSend,
    onCancelMaster,
    onReset,
    onInspectTask,
    onStopTask,
    onResumeTask,
    onQuickApprove,
    onQuickMerge,
    onArchiveTask,
    onQuoteTaskToMaster,
    prefillInput,
    onClearPrefill,
  }) => {
    const [dragOver, setDragOver] = useState(false);
    const [sending, setSending] = useState(false);
    const [showScrollBottom, setShowScrollBottom] = useState(false);
    const [visibleCount, setVisibleCount] = useState(INITIAL_VISIBLE_MESSAGES);
    const [localPrefill, setLocalPrefill] = useState<string | undefined>(
      undefined
    );

    const scrollRef = useRef<HTMLDivElement>(null);
    const stickToBottomRef = useRef(true);

    const activeTasks = useMemo(
      () => tasks.filter((t) => t.status !== "archived"),
      [tasks]
    );
    const taskMap = useMemo(() => {
      const m = new Map<string, Task>();
      tasks.forEach((t) => m.set(t.id, t));
      return m;
    }, [tasks]);

    const nextActions = useMemo<NextActionChip[]>(() => {
      if (messages.length === 0) return [];
      const last = messages[messages.length - 1];
      if (last.role === "user") return [];
      const { actions } = parseNextActions(last.content);
      if (actions.length > 0) return actions;
      return inferFallbackActions(last, taskMap);
    }, [messages, taskMap]);

    const hiddenCount = Math.max(0, messages.length - visibleCount);
    const visibleMessages = useMemo(
      () => (hiddenCount > 0 ? messages.slice(hiddenCount) : messages),
      [messages, hiddenCount]
    );

    const handleScroll = useCallback(() => {
      const el = scrollRef.current;
      if (!el) return;
      const dist = el.scrollHeight - el.scrollTop - el.clientHeight;
      const nearBottom = dist < 90;
      stickToBottomRef.current = nearBottom;
      setShowScrollBottom(
        !nearBottom && el.scrollHeight > el.clientHeight + 120
      );
    }, []);

    useEffect(() => {
      const el = scrollRef.current;
      if (!el || !stickToBottomRef.current) return;
      const raf = requestAnimationFrame(() => {
        el.scrollTop = el.scrollHeight;
      });
      return () => cancelAnimationFrame(raf);
    }, [messages.length, busy.busy, stream.text, trace.steps.length]);

    const scrollToBottom = useCallback(() => {
      const el = scrollRef.current;
      if (!el) return;
      stickToBottomRef.current = true;
      el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
      setShowScrollBottom(false);
    }, []);

    const handleBeforeSendScroll = useCallback(() => {
      stickToBottomRef.current = true;
    }, []);

    const handleQuickSend = useCallback(
      async (text: string) => {
        if (sending || busy.busy) return;
        stickToBottomRef.current = true;
        setSending(true);
        try {
          await onSend(text, []);
        } finally {
          setSending(false);
        }
      },
      [sending, busy.busy, onSend]
    );

    const handlePickFolderAndRegister = async () => {
      const dir = await api.pickDirectory();
      if (!dir) return;
      void handleQuickSend(`请把本地目录 \`${dir}\` 接入项目列表。`);
    };

    const starterPrompts = useMemo(() => {
      if (projects.length === 0) return [];
      const p0 = projects[0].name;
      const p1 = projects[1]?.name;
      return [
        {
          key: "p1",
          icon: <Compass className="w-4 h-4 text-sky-400" />,
          label: `只读体检 ${p0}`,
          description: `帮我看下 @${p0} 当前有哪些待优化的地方（只读分析出方案，不改代码）`,
          autoSend: false,
        },
        {
          key: "p2",
          icon: <Zap className="w-4 h-4 text-amber-400" />,
          label: p1 ? `并发巡检 ${p0} & ${p1}` : `给 ${p0} 梳理核心架构`,
          description: p1
            ? `同时在 @${p0} 和 @${p1} 各开一个任务检查最新测试状态`
            : `在 @${p0} 里梳理一份核心架构与目录说明`,
          autoSend: false,
        },
        {
          key: "p3",
          icon: <SlidersHorizontal className="w-4 h-4 text-emerald-400" />,
          label: "查看全部配置与状态",
          description: "请列出当前全部全局配置、已接入项目和活跃任务状态。",
          autoSend: true,
        },
      ];
    }, [projects]);

    const isWorking = sending || busy.busy;
    const effectivePrefill = localPrefill ?? prefillInput;
    const clearEffectivePrefill = useCallback(() => {
      setLocalPrefill(undefined);
      onClearPrefill?.();
    }, [onClearPrefill]);

    return (
      <section
        onDragOver={(e) => {
          if (e.dataTransfer?.types?.includes("Files")) {
            e.preventDefault();
            setDragOver(true);
          }
        }}
        onDragLeave={(e) => {
          if (e.currentTarget === e.target) setDragOver(false);
        }}
        onDrop={(e) => {
          e.preventDefault();
          setDragOver(false);
        }}
        className="flex flex-col h-full min-h-0 bg-[#0b0e15] relative"
      >
        {dragOver && (
          <div className="absolute inset-0 z-30 bg-indigo-950/88 border-2 border-dashed border-indigo-400/70 flex flex-col items-center justify-center pointer-events-none gap-2">
            <div className="w-12 h-12 rounded-2xl bg-indigo-500/20 border border-indigo-400/40 flex items-center justify-center">
              <FolderPlus className="w-6 h-6 text-indigo-300" />
            </div>
            <p className="text-[14.5px] font-medium text-indigo-100">
              松手接入项目文件夹，或附带截图给总控
            </p>
            <p className="text-[12px] text-indigo-300/80">
              拖入代码目录会自动交由总控识别并接入；拖入图片会自动作为附件发送
            </p>
          </div>
        )}

        {/* Centered Single-Canvas Message Stream */}
        <div
          ref={scrollRef}
          onScroll={handleScroll}
          className="flex-1 overflow-y-auto px-5 py-6 min-h-0 scroll-stable no-scroll-anchor"
        >
          <div className="max-w-[880px] mx-auto w-full space-y-5">
            {messages.length === 0 ? (
              <div className="min-h-[64vh] flex flex-col justify-center max-w-xl mx-auto space-y-6 py-8">
                <div className="flex items-start gap-3.5">
                  <div className="w-11 h-11 rounded-2xl bg-gradient-to-br from-indigo-500 via-violet-500 to-sky-400 flex items-center justify-center shadow-[0_0_28px_rgba(99,102,241,0.35)] shrink-0">
                    <Sparkles className="w-5 h-5 text-white" />
                  </div>
                  <div>
                    <h2 className="text-[18px] font-semibold text-white">
                      一切从总控台开始
                    </h2>
                    <p className="text-[13px] text-slate-400 mt-1 leading-relaxed">
                      不再切换十几个会话标签页。无论是接入本地项目、调整模型与偏好，还是并发派活、审 Diff、合并分支——一句话交给总控就行。
                    </p>
                  </div>
                </div>

                {projects.length === 0 ? (
                  <div className="flex flex-wrap items-center gap-2.5">
                    <button
                      onClick={() =>
                        void handleQuickSend(
                          "请帮我扫描本地常用目录（如 ~/work 和 ~/learn）下的 git 仓库，列出可接入的项目。"
                        )
                      }
                      className="inline-flex items-center gap-2 px-4 py-2.5 rounded-xl text-[13px] font-medium text-white bg-gradient-to-r from-indigo-500 to-violet-500 hover:from-indigo-400 hover:to-violet-400 shadow-[0_6px_24px_rgba(99,102,241,0.35)] transition-all cursor-pointer"
                    >
                      <Sparkles className="w-4 h-4" />
                      让总控扫描本地仓库
                    </button>
                    <button
                      onClick={() => void handlePickFolderAndRegister()}
                      className="inline-flex items-center gap-2 px-4 py-2.5 rounded-xl text-[13px] font-medium text-slate-200 bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.09] transition-colors cursor-pointer"
                    >
                      <FolderPlus className="w-4 h-4 text-indigo-400" />
                      选文件夹接入
                    </button>
                  </div>
                ) : (
                  <div className="space-y-2">
                    <p className="text-[11.5px] font-medium text-slate-500 px-1">
                      快速开始（输入 / 查看全部总控能力）
                    </p>
                    {starterPrompts.map((p) => (
                      <button
                        key={p.key}
                        type="button"
                        onClick={() =>
                          p.autoSend
                            ? void handleQuickSend(p.description)
                            : setLocalPrefill(p.description)
                        }
                        className="w-full text-left flex items-start gap-3 p-3 rounded-xl bg-white/[0.03] hover:bg-white/[0.06] border border-white/[0.06] hover:border-indigo-400/30 transition-colors cursor-pointer"
                      >
                        <div className="mt-0.5 shrink-0">{p.icon}</div>
                        <div className="min-w-0">
                          <div className="text-[13px] font-medium text-slate-100">
                            {p.label}
                          </div>
                          <div className="text-[12px] text-slate-400 mt-0.5 line-clamp-1">
                            {p.description}
                          </div>
                        </div>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            ) : (
              <>
                {hiddenCount > 0 && (
                  <div className="flex justify-center pb-1">
                    <button
                      type="button"
                      onClick={() =>
                        setVisibleCount((c) => c + LOAD_MORE_STEP)
                      }
                      className="inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-[11.5px] text-slate-400 hover:text-indigo-200 bg-white/[0.04] hover:bg-indigo-500/15 border border-white/[0.07] transition-colors cursor-pointer"
                    >
                      <History className="w-3 h-3" />
                      加载更早的对话（还有 {hiddenCount} 条）
                    </button>
                  </div>
                )}

                {visibleMessages.map((msg) => (
                  <MasterMessageRow
                    key={msg.id}
                    msg={msg}
                    taskMap={taskMap}
                    onInspectTask={onInspectTask}
                    onStopTask={onStopTask}
                    onResumeTask={onResumeTask}
                    onQuickApprove={onQuickApprove}
                    onQuickMerge={onQuickMerge}
                    onArchiveTask={onArchiveTask}
                    onQuoteTaskToMaster={onQuoteTaskToMaster}
                  />
                ))}
              </>
            )}

            <MasterLiveSection
              isWorking={isWorking}
              busy={busy}
              stream={stream}
              trace={trace}
            />
          </div>
        </div>

        {/* Floating Scroll-to-Bottom Pill */}
        {showScrollBottom && (
          <button
            type="button"
            onClick={scrollToBottom}
            className="absolute bottom-[132px] right-6 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-[#181e30] text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-white transition-colors cursor-pointer"
          >
            <ArrowDown className="w-3 h-3" />
            最新消息
          </button>
        )}

        {/* Isolated Zero-Lag Single-Entry Composer */}
        <MasterComposer
          projects={projects}
          activeTasks={activeTasks}
          models={models}
          masterModel={masterModel}
          hasMessages={messages.length > 0}
          isWorking={isWorking}
          nativeDropEnabled={nativeDropEnabled}
          nextActions={nextActions}
          prefillInput={effectivePrefill}
          onClearPrefill={clearEffectivePrefill}
          onChangeMasterModel={onChangeMasterModel}
          onSend={onSend}
          onCancelMaster={onCancelMaster}
          onReset={onReset}
          onSendingChange={setSending}
          onBeforeSendScroll={handleBeforeSendScroll}
          onDragOverChange={setDragOver}
        />
      </section>
    );
  }
);
