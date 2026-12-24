import React, { useEffect, useMemo, useRef, useState } from "react";
import { Popconfirm, Select } from "antd";
import { Bubble, Prompts, Sender, Welcome } from "@ant-design/x";
import {
  Sparkles,
  RotateCcw,
  Bell,
  AlertTriangle,
  ArrowUpRight,
  FolderPlus,
  User,
  Zap,
  Compass,
  ListChecks,
  Cpu,
  ArrowDown,
  ImagePlus,
  Eye,
} from "lucide-react";
import type {
  MasterBusyEvent,
  MasterMessage,
  MasterStreamEvent,
  ModelInfo,
  Project,
  Task,
} from "../types";
import { formatRelativeTime } from "../lib/format";
import { MarkdownBlock } from "./MarkdownBlock";
import { CopyButton } from "./CopyButton";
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
  models: ModelInfo[];
  masterModel: string;
  compact: boolean;
  nativeDropEnabled?: boolean;
  onChangeMasterModel: (model: string) => void;
  onSend: (text: string, attachmentIds: string[]) => Promise<void>;
  onCancelMaster: () => void;
  onReset: () => Promise<void>;
  onSelectTask: (taskId: string) => void;
  onQuickPreviewTask: (taskId: string) => void;
  onAddProject: () => void;
  prefillInput?: string;
  onClearPrefill?: () => void;
}

export const MasterChat: React.FC<MasterChatProps> = ({
  messages,
  tasks,
  projects,
  busy,
  stream,
  models,
  masterModel,
  compact,
  nativeDropEnabled = true,
  onChangeMasterModel,
  onSend,
  onCancelMaster,
  onReset,
  onSelectTask,
  onQuickPreviewTask,
  onAddProject,
  prefillInput,
  onClearPrefill,
}) => {
  const [input, setInput] = useState("");
  const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
  const [uploadingImage, setUploadingImage] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [attachError, setAttachError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const [showScrollBottom, setShowScrollBottom] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);
  const composerWrapRef = useRef<HTMLDivElement>(null);
  const stickToBottomRef = useRef(true);

  const attentionTasks = tasks.filter(
    (t) => t.status === "waiting_input" || t.status === "error"
  );

  // Global Cmd+K focuses Master input
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        const ta = composerWrapRef.current?.querySelector("textarea");
        ta?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    if (prefillInput) {
      setInput(prefillInput);
      const ta = composerWrapRef.current?.querySelector("textarea");
      ta?.focus();
      onClearPrefill?.();
    }
  }, [prefillInput, onClearPrefill]);

  const handleScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    const dist = el.scrollHeight - el.scrollTop - el.clientHeight;
    const nearBottom = dist < 90;
    stickToBottomRef.current = nearBottom;
    setShowScrollBottom(!nearBottom && el.scrollHeight > el.clientHeight + 120);
  };

  // Smooth rAF auto-scroll: avoids synchronous layout thrash & jitter during high-frequency streaming
  useEffect(() => {
    const el = scrollRef.current;
    if (!el || !stickToBottomRef.current) return;
    const raf = requestAnimationFrame(() => {
      el.scrollTop = el.scrollHeight;
    });
    return () => cancelAnimationFrame(raf);
  }, [messages.length, busy.busy, stream.text]);

  const scrollToBottom = () => {
    const el = scrollRef.current;
    if (!el) return;
    stickToBottomRef.current = true;
    el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
    setShowScrollBottom(false);
  };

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
      const { added, error } = await uploadImageFiles(files, attachments.length);
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (error) setAttachError(error);
    } finally {
      setUploadingImage(false);
    }
  };

  const handleDropPaths = async (paths: string[]) => {
    setUploadingImage(true);
    setAttachError(null);
    try {
      const { added, error } = await uploadImagePaths(paths, attachments.length);
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (error) setAttachError(error);
    } finally {
      setUploadingImage(false);
    }
  };

  useNativeImageDrop(nativeDropEnabled, handleDropPaths, setDragOver);

  const handleDrop = async (e: React.DragEvent) => {
    e.preventDefault();
    setDragOver(false);
    if (e.dataTransfer?.files && e.dataTransfer.files.length > 0) {
      await handlePasteFiles(e.dataTransfer.files);
    }
  };

  const handleSubmit = async (val?: string) => {
    const text = (val ?? input).trim();
    const attIds = attachments.map((a) => a.meta.id);
    if ((!text && attIds.length === 0) || sending || busy.busy) return;
    setInput("");
    setAttachments([]);
    setAttachError(null);
    stickToBottomRef.current = true;
    setSending(true);
    try {
      await onSend(text, attIds);
    } finally {
      setSending(false);
    }
  };

  const taskMap = useMemo(() => {
    const m = new Map<string, Task>();
    tasks.forEach((t) => m.set(t.id, t));
    return m;
  }, [tasks]);

  const modelOptions = useMemo(
    () => [
      { value: "", label: "agy 默认模型" },
      ...models.map((m) => ({ value: m.id, label: m.label })),
    ],
    [models]
  );

  const starterPrompts = useMemo(() => {
    if (projects.length === 0) return [];
    const p0 = projects[0].name;
    const p1 = projects[1]?.name;
    return [
      {
        key: "p1",
        icon: <Compass className="w-4 h-4 text-sky-400" />,
        label: `体检 ${p0}`,
        description: `帮我看下 ${p0} 当前有哪些待优化的地方（只读分析出方案，不改代码）`,
      },
      {
        key: "p2",
        icon: <Zap className="w-4 h-4 text-amber-400" />,
        label: p1 ? `并发派发 ${p0} & ${p1}` : `给 ${p0} 补模块文档`,
        description: p1
          ? `同时在 ${p0} 和 ${p1} 各开一个任务检查最新测试状态`
          : `在 ${p0} 里梳理一份核心架构与目录说明`,
      },
      {
        key: "p3",
        icon: <ListChecks className="w-4 h-4 text-emerald-400" />,
        label: "全局状态巡检",
        description: "汇总当前所有已注册项目与活跃任务进度",
      },
    ];
  }, [projects]);

  const isWorking = sending || busy.busy;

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
      onDrop={handleDrop}
      className="flex flex-col h-full min-h-0 bg-[#0c0f17] relative"
    >
      {dragOver && (
        <div className="absolute inset-0 z-30 bg-indigo-950/75 border-2 border-dashed border-indigo-400/70 backdrop-blur-sm flex flex-col items-center justify-center pointer-events-none">
          <ImagePlus className="w-8 h-8 text-indigo-300 mb-2" />
          <p className="text-[14px] font-medium text-indigo-100">
            松手即可将图片附带给总控大管家
          </p>
        </div>
      )}
      {/* Subheader */}
      <div className="h-11 px-3.5 flex items-center justify-between gap-2 border-b border-white/[0.06] shrink-0 bg-[#0d1019]">
        <div className="flex items-center gap-2 min-w-0">
          <span className="w-2 h-2 rounded-full bg-indigo-400 shadow-[0_0_8px_rgba(129,140,248,0.85)] shrink-0" />
          <span className="text-[12.5px] font-semibold text-slate-100 shrink-0">
            总控大管家
          </span>

          <Select
            size="small"
            showSearch
            optionFilterProp="label"
            value={masterModel}
            onChange={onChangeMasterModel}
            disabled={isWorking}
            options={modelOptions}
            popupMatchSelectWidth={240}
            prefix={<Cpu className="w-3 h-3 text-indigo-400 mr-0.5" />}
            className="min-w-[168px] max-w-[220px]"
            variant="filled"
          />
        </div>

        <Popconfirm
          title="重置总控上下文？"
          description="仅清空左侧对话记录，所有项目与子 Agent 任务进度均保留。"
          okText="确认重置"
          cancelText="取消"
          onConfirm={onReset}
          disabled={isWorking || messages.length === 0}
        >
          <button
            disabled={isWorking || messages.length === 0}
            title="重置总控上下文"
            className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] text-slate-400 hover:text-slate-200 hover:bg-white/[0.06] transition-colors disabled:opacity-35 cursor-pointer shrink-0"
          >
            <RotateCcw className="w-3 h-3" />
            重置
          </button>
        </Popconfirm>
      </div>

      {/* Pinned Needs Attention Strip — ONLY shown in Compact Mode to avoid duplicating right TaskBoard */}
      {compact && attentionTasks.length > 0 && (
        <div className="px-3 py-2 border-b border-amber-500/20 bg-amber-500/[0.06] shrink-0 space-y-1.5">
          <div className="flex items-center gap-1.5 text-[11px] font-medium text-amber-300">
            <AlertTriangle className="w-3.5 h-3.5" />
            <span>待你处理 ({attentionTasks.length})</span>
          </div>
          <div className="space-y-1 max-h-28 overflow-y-auto pr-1">
            {attentionTasks.map((t) => (
              <div
                key={t.id}
                className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-[#131722]/90 border border-amber-400/20 text-[12px]"
              >
                <div className="min-w-0 flex-1">
                  <span className="text-amber-300 font-medium mr-1.5">
                    [{t.projectName}]
                  </span>
                  <span className="text-slate-200 truncate">{t.title}</span>
                </div>
                <div className="flex items-center gap-1 shrink-0">
                  <button
                    onClick={() =>
                      setInput(`针对 [${t.projectName}] 任务「${t.title}」：`)
                    }
                    className="px-2 py-0.5 rounded-md text-[11px] font-medium bg-amber-500/20 text-amber-200 hover:bg-amber-500/30 cursor-pointer"
                  >
                    回复
                  </button>
                  <button
                    onClick={() => onSelectTask(t.id)}
                    className="p-1 rounded-md text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
                    title="打开详情"
                  >
                    <ArrowUpRight className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Message Stream */}
      <div
        ref={scrollRef}
        onScroll={handleScroll}
        className="flex-1 overflow-y-auto px-4 py-4 space-y-4 min-h-0 scroll-stable no-scroll-anchor"
      >
        {messages.length === 0 ? (
          <div className="h-full flex flex-col justify-center max-w-md mx-auto space-y-5 py-6">
            <Welcome
              variant="borderless"
              icon={
                <div className="w-11 h-11 rounded-2xl bg-gradient-to-br from-indigo-500 via-violet-500 to-sky-400 flex items-center justify-center shadow-[0_0_28px_rgba(99,102,241,0.35)]">
                  <Sparkles className="w-5 h-5 text-white" />
                </div>
              }
              title="一个对话，统筹所有项目与 Agent"
              description="用自然语言告诉我你想在哪些项目做什么。我会自动管理 Worktree 隔离、派发 Turbo 子 Agent，并在完成或异常时主动汇总。"
            />

            {projects.length === 0 ? (
              <div className="flex justify-center">
                <button
                  onClick={onAddProject}
                  className="inline-flex items-center gap-2 px-4 py-2.5 rounded-xl text-[13px] font-medium text-white bg-gradient-to-r from-indigo-500 to-violet-500 hover:from-indigo-400 hover:to-violet-400 shadow-[0_6px_24px_rgba(99,102,241,0.35)] transition-all cursor-pointer"
                >
                  <FolderPlus className="w-4 h-4" />
                  先添加你的第一个本地项目
                </button>
              </div>
            ) : (
              <Prompts
                title="快速开始"
                vertical
                items={starterPrompts}
                onItemClick={(info) => {
                  const desc =
                    typeof info.data.description === "string"
                      ? info.data.description
                      : "";
                  if (desc) setInput(desc);
                }}
              />
            )}
          </div>
        ) : (
          messages.map((msg) => {
            if (msg.role === "user") {
              return (
                <Bubble
                  key={msg.id}
                  placement="end"
                  variant="filled"
                  shape="corner"
                  avatar={
                    <div className="w-7 h-7 rounded-full bg-indigo-500/25 border border-indigo-400/35 flex items-center justify-center">
                      <User className="w-3.5 h-3.5 text-indigo-200" />
                    </div>
                  }
                  styles={{
                    content: {
                      background:
                        "linear-gradient(135deg, rgba(79,70,229,0.92), rgba(124,58,237,0.86))",
                      color: "#fff",
                      border: "1px solid rgba(165,180,252,0.22)",
                      maxWidth: "86%",
                    },
                  }}
                  footer={
                    <div className="flex items-center gap-2">
                      <span className="text-[10.5px] text-slate-500">
                        {formatRelativeTime(msg.createdAt)}
                      </span>
                      <CopyButton text={msg.content} />
                    </div>
                  }
                  content={msg.content}
                  contentRender={(c) => (
                    <div>
                      <div className="whitespace-pre-wrap break-words">{String(c)}</div>
                      <AttachmentGallery attachments={msg.attachments} />
                    </div>
                  )}
                />
              );
            }

            if (msg.role === "system_event") {
              return (
                <Bubble
                  key={msg.id}
                  placement="start"
                  variant="outlined"
                  shape="default"
                  avatar={
                    <div className="w-7 h-7 rounded-full bg-emerald-500/18 border border-emerald-400/30 flex items-center justify-center">
                      <Bell className="w-3.5 h-3.5 text-emerald-300" />
                    </div>
                  }
                  header={
                    <div className="flex items-center gap-2 text-[11.5px]">
                      <span className="font-medium text-emerald-300">
                        总控进度汇报
                      </span>
                      <span className="text-[10.5px] text-slate-500">
                        {formatRelativeTime(msg.createdAt)}
                      </span>
                    </div>
                  }
                  styles={{
                    content: {
                      background:
                        "linear-gradient(135deg, rgba(16,185,129,0.08), rgba(18,22,35,0.96))",
                      borderColor: "rgba(52,211,153,0.24)",
                      width: "100%",
                    },
                  }}
                  content={msg.content}
                  contentRender={(c) => <MarkdownBlock content={String(c)} />}
                  footer={
                    <div className="flex flex-wrap items-center gap-1.5 pt-1">
                      <CopyButton text={msg.content} />
                      {msg.relatedTaskIds.map((tid) => {
                        const t = taskMap.get(tid);
                        if (!t) return null;
                        return (
                          <div
                            key={tid}
                            className="inline-flex items-center rounded-md text-[11px] bg-white/[0.06] text-slate-200 border border-white/[0.08] overflow-hidden"
                          >
                            <button
                              onClick={() => onQuickPreviewTask(tid)}
                              title="快捷预览该子 Agent 完整输出与实时日志"
                              className="inline-flex items-center gap-1 px-2 py-0.5 hover:bg-indigo-500/25 transition-colors cursor-pointer"
                            >
                              <Eye className="w-3 h-3 text-indigo-300 shrink-0" />
                              <span className="text-indigo-300">
                                {t.projectName}
                              </span>
                              <span>·</span>
                              <span className="max-w-[130px] truncate">
                                {t.title}
                              </span>
                            </button>
                            <button
                              onClick={() => onSelectTask(tid)}
                              title="打开完整验收视图（含 Diff）"
                              className="px-1.5 py-0.5 border-l border-white/[0.08] text-slate-400 hover:text-white hover:bg-white/[0.1] transition-colors cursor-pointer"
                            >
                              <ArrowUpRight className="w-3 h-3" />
                            </button>
                          </div>
                        );
                      })}
                    </div>
                  }
                />
              );
            }

            return (
              <Bubble
                key={msg.id}
                placement="start"
                variant="outlined"
                shape="corner"
                avatar={
                  <div className="w-7 h-7 rounded-full bg-indigo-500/18 border border-indigo-400/30 flex items-center justify-center">
                    <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
                  </div>
                }
                header={
                  <div className="flex items-center gap-2 text-[11.5px]">
                    <span className="font-medium text-indigo-300">
                      总控大管家
                    </span>
                    <span className="text-[10.5px] text-slate-500">
                      {formatRelativeTime(msg.createdAt)}
                    </span>
                  </div>
                }
                styles={{
                  body: { flex: 1, minWidth: 0 },
                  content: {
                    background: "#131724",
                    borderColor: "rgba(255,255,255,0.07)",
                    width: "100%",
                  },
                }}
                content={msg.content}
                contentRender={(c) => <MarkdownBlock content={String(c)} />}
                footer={
                  <div className="pt-0.5">
                    <CopyButton text={msg.content} />
                  </div>
                }
              />
            );
          })
        )}

        {/* Live Streaming Bubble — exact same width/shape/footer height as final Bubble to guarantee ZERO layout jump! */}
        {stream.active && stream.text && (
          <Bubble
            placement="start"
            variant="outlined"
            shape="corner"
            avatar={
              <div className="w-7 h-7 rounded-full bg-indigo-500/18 border border-indigo-400/30 flex items-center justify-center">
                <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
              </div>
            }
            header={
              <div className="flex items-center gap-2 text-[11.5px]">
                <span className="font-medium text-indigo-300">
                  {stream.role === "system_event"
                    ? "总控进度汇报"
                    : "总控大管家"}
                </span>
                <span className="text-[10.5px] text-slate-500">输出中…</span>
              </div>
            }
            styles={{
              body: { flex: 1, minWidth: 0 },
              content: {
                background: "#131724",
                borderColor: "rgba(129,140,248,0.22)",
                width: "100%",
              },
            }}
            content={stream.text}
            contentRender={(c) => (
              <MarkdownBlock content={String(c)} isStreaming />
            )}
            footer={<div className="h-[22px] pt-0.5" />}
          />
        )}

        {/* Loading Bubble */}
        {isWorking && !stream.text && (
          <Bubble
            placement="start"
            loading
            avatar={
              <div className="w-7 h-7 rounded-full bg-indigo-500/18 border border-indigo-400/30 flex items-center justify-center">
                <Sparkles className="w-3.5 h-3.5 text-indigo-300" />
              </div>
            }
            header={
              <span className="text-[11.5px] text-indigo-300">
                {busy.statusText || "总控正在思考并调度..."}
              </span>
            }
            content=""
          />
        )}
      </div>

      {/* Floating Scroll-to-Bottom Pill */}
      {showScrollBottom && (
        <button
          type="button"
          onClick={scrollToBottom}
          className="absolute bottom-[94px] right-5 z-10 inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-[#181e30]/95 text-indigo-200 border border-indigo-400/35 shadow-lg hover:bg-indigo-600/80 hover:text-white transition-all cursor-pointer backdrop-blur-md"
        >
          <ArrowDown className="w-3 h-3" />
          最新消息
        </button>
      )}

      {/* Composer */}
      <div
        ref={composerWrapRef}
        className="p-3 border-t border-white/[0.06] bg-[#0b0e15] shrink-0 space-y-1.5"
      >
        {attachError && (
          <p className="text-[11.5px] text-rose-300 px-1">{attachError}</p>
        )}
        <Sender
          value={input}
          onChange={setInput}
          onSubmit={(val) => handleSubmit(val)}
          onCancel={onCancelMaster}
          onPasteFile={handlePasteFiles}
          loading={isWorking}
          placeholder="一句话派活、追问进度或直接粘贴/拖入截图… (⌘K 聚焦 · Enter 发送)"
          autoSize={{ minRows: 2, maxRows: 5 }}
          header={
            <PendingAttachmentBar
              items={attachments}
              onRemove={(id) =>
                setAttachments((prev) => prev.filter((x) => x.meta.id !== id))
              }
              onAddClick={handlePickImages}
              uploading={uploadingImage}
            />
          }
          prefix={
            <button
              type="button"
              onClick={handlePickImages}
              disabled={uploadingImage || isWorking}
              title="添加图片附件（或直接 Cmd+V 粘贴截图 / 拖入图片）"
              className="p-1.5 rounded-lg text-slate-400 hover:text-indigo-300 hover:bg-white/[0.08] transition-colors cursor-pointer disabled:opacity-40"
            >
              <ImagePlus className="w-4 h-4" />
            </button>
          }
        />
      </div>
    </section>
  );
};
