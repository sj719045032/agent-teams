import React, { useEffect, useState } from "react";
import { X, Play, ImagePlus } from "lucide-react";
import type { ModelInfo, Project } from "../types";
import { api } from "../lib/api";
import {
  PendingAttachmentBar,
  pickAndUploadImages,
  uploadImageFiles,
  type PendingAttachment,
} from "./AttachmentStrip";

interface QuickDispatchModalProps {
  projects: Project[];
  models: ModelInfo[];
  defaultModel?: string;
  defaultProjectId?: string;
  onClose: () => void;
}

export const QuickDispatchModal: React.FC<QuickDispatchModalProps> = ({
  projects,
  models,
  defaultModel = "",
  defaultProjectId,
  onClose,
}) => {
  const initialProj =
    projects.find((p) => p.id === defaultProjectId) ?? projects[0];
  const [projectId, setProjectId] = useState(initialProj?.id ?? "");
  const [title, setTitle] = useState("");
  const [prompt, setPrompt] = useState("");
  const [isolation, setIsolation] = useState<"auto" | "worktree" | "direct">("auto");
  const [mode, setMode] = useState(initialProj?.defaultMode ?? "turbo");
  const [model, setModel] = useState(defaultModel);
  const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
  const [uploadingImage, setUploadingImage] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const handlePickImages = async () => {
    setUploadingImage(true);
    setError(null);
    try {
      const { added, error: err } = await pickAndUploadImages(attachments.length);
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (err) setError(err);
    } finally {
      setUploadingImage(false);
    }
  };

  const handlePaste = async (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const files = e.clipboardData?.files;
    if (files && files.length > 0) {
      const imgs = Array.from(files).filter((f) => f.type.startsWith("image/"));
      if (imgs.length > 0) {
        e.preventDefault();
        setUploadingImage(true);
        setError(null);
        try {
          const { added, error: err } = await uploadImageFiles(imgs, attachments.length);
          if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
          if (err) setError(err);
        } finally {
          setUploadingImage(false);
        }
      }
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!projectId || !title.trim() || (!prompt.trim() && attachments.length === 0)) {
      setError("请填写项目、任务标题和具体指令");
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await api.dispatchTask({
        projectId,
        title: title.trim(),
        prompt: prompt.trim() || "请查看附带的图片并完成任务。",
        isolation,
        mode,
        model: model || undefined,
        attachmentIds: attachments.map((a) => a.meta.id),
      });
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-sm p-4"
      onClick={onClose}
    >
      <div
        className="w-full max-w-lg rounded-2xl bg-[#101420] border border-white/[0.1] shadow-2xl overflow-hidden"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="px-5 py-4 border-b border-white/[0.07] flex items-center justify-between">
          <div className="flex items-center gap-2">
            <Play className="w-4 h-4 text-indigo-400" />
            <h3 className="text-[14.5px] font-semibold text-white">直接派发子 Agent 任务</h3>
          </div>
          <button
            onClick={onClose}
            className="p-1 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="p-5 space-y-4">
          {error && (
            <div className="px-3 py-2 rounded-lg text-[12px] bg-rose-500/15 text-rose-200 border border-rose-500/25">
              {error}
            </div>
          )}

          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div>
              <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
                目标项目
              </label>
              <select
                value={projectId}
                onChange={(e) => {
                  const pid = e.target.value;
                  setProjectId(pid);
                  const found = projects.find((p) => p.id === pid);
                  if (found) setMode(found.defaultMode);
                }}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              >
                {projects.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </div>

            <div>
              <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
                目录隔离
              </label>
              <select
                value={isolation}
                onChange={(e) => setIsolation(e.target.value as "auto" | "worktree" | "direct")}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              >
                <option value="auto">自动判断（并发/有改动建 worktree）</option>
                <option value="worktree">强制新建独立 Worktree</option>
                <option value="direct">直接在主目录执行</option>
              </select>
            </div>
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
            <div className="sm:col-span-2">
              <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
                任务标题
              </label>
              <input
                type="text"
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                placeholder="例如：登录接口改用 JWT 鉴权"
                className="w-full bg-[#0a0d14] text-slate-100 text-[13px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              />
            </div>

            <div>
              <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
                权限模式
              </label>
              <select
                value={mode}
                onChange={(e) => setMode(e.target.value)}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              >
                <option value="turbo">⚡ Turbo 全自动</option>
                <option value="auto">Auto 标准自动</option>
                <option value="accept-edits">Accept-Edits</option>
                <option value="plan">Plan 仅方案</option>
              </select>
            </div>
          </div>

          <div>
            <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
              使用模型
            </label>
            <select
              value={model}
              onChange={(e) => setModel(e.target.value)}
              className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
            >
              <option value="">跟随全局默认模型</option>
              {models.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.label}
                </option>
              ))}
            </select>
          </div>

          <div>
            <div className="flex items-center justify-between mb-1.5">
              <label className="block text-[12px] font-medium text-slate-300">
                具体指令与验收标准（支持粘贴/附带截图）
              </label>
              <button
                type="button"
                onClick={handlePickImages}
                disabled={uploadingImage}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-300 hover:bg-indigo-500/15 cursor-pointer"
              >
                <ImagePlus className="w-3.5 h-3.5" />
                附带图片
              </button>
            </div>
            <div className="rounded-xl border border-white/[0.09] overflow-hidden bg-[#0a0d14] focus-within:border-indigo-500/60">
              <PendingAttachmentBar
                items={attachments}
                onRemove={(id) =>
                  setAttachments((prev) => prev.filter((x) => x.meta.id !== id))
                }
                uploading={uploadingImage}
              />
              <textarea
                rows={4}
                value={prompt}
                onChange={(e) => setPrompt(e.target.value)}
                onPaste={handlePaste}
                placeholder="描述目标、约束以及完成后要跑的测试，或直接 Cmd+V 粘贴截图..."
                className="w-full bg-transparent text-slate-100 text-[13px] px-3 py-2.5 focus:outline-none resize-none"
              />
            </div>
          </div>

          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={onClose}
              className="px-4 py-2 rounded-xl text-[12.5px] text-slate-300 hover:bg-white/[0.06] cursor-pointer"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={submitting}
              className="inline-flex items-center gap-1.5 px-4 py-2 rounded-xl text-[12.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 cursor-pointer"
            >
              <Play className="w-3.5 h-3.5" />
              {submitting ? "启动中..." : "立即启动"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
