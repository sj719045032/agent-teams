import React, { useEffect, useState } from "react";
import { X, FolderOpen, FolderGit2 } from "lucide-react";
import type { Project } from "../types";
import { api } from "../lib/api";

interface ProjectModalProps {
  initial?: Project | null;
  onClose: () => void;
  onSaved: () => void;
}

export const ProjectModal: React.FC<ProjectModalProps> = ({
  initial,
  onClose,
  onSaved,
}) => {
  const [name, setName] = useState(initial?.name ?? "");
  const [path, setPath] = useState(initial?.path ?? "");
  const [description, setDescription] = useState(initial?.description ?? "");
  const [defaultMode, setDefaultMode] = useState(initial?.defaultMode ?? "turbo");
  const [initScript, setInitScript] = useState(initial?.initScript ?? "");
  const [defaultInstructions, setDefaultInstructions] = useState(
    initial?.defaultInstructions ?? ""
  );
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const handleBrowse = async () => {
    try {
      const picked = await api.pickDirectory();
      if (picked) {
        setPath(picked);
        if (!name.trim()) {
          const base = picked.split("/").filter(Boolean).pop() || "";
          setName(base);
        }
      }
    } catch (e) {
      setError(String(e));
    }
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !path.trim()) {
      setError("请填写项目名称和本地路径");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await api.saveProject({
        id: initial?.id ?? null,
        name: name.trim(),
        path: path.trim(),
        description: description.trim(),
        defaultMode,
        initScript: initScript.trim() || null,
        defaultInstructions: defaultInstructions.trim(),
      });
      onSaved();
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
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
            <FolderGit2 className="w-4 h-4 text-indigo-400" />
            <h3 className="text-[14.5px] font-semibold text-white">
              {initial ? "编辑项目配置" : "添加本地项目"}
            </h3>
          </div>
          <button
            onClick={onClose}
            className="p-1 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <form onSubmit={handleSave} className="p-5 space-y-4">
          {error && (
            <div className="px-3 py-2 rounded-lg text-[12px] bg-rose-500/15 text-rose-200 border border-rose-500/25">
              {error}
            </div>
          )}

          <div>
            <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
              本地目录路径
            </label>
            <div className="flex gap-2">
              <input
                type="text"
                value={path}
                onChange={(e) => setPath(e.target.value)}
                placeholder="/Users/you/projects/my-repo"
                className="flex-1 bg-[#0a0d14] text-slate-100 text-[12.5px] font-mono px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              />
              <button
                type="button"
                onClick={handleBrowse}
                className="inline-flex items-center gap-1.5 px-3 py-2 rounded-xl text-[12px] font-medium text-slate-200 bg-white/[0.06] hover:bg-white/[0.12] border border-white/[0.08] cursor-pointer"
              >
                <FolderOpen className="w-3.5 h-3.5 text-indigo-400" />
                浏览
              </button>
            </div>
          </div>

          <div>
            <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
              项目简称（供总控对话识别）
            </label>
            <input
              type="text"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="例如：backend / web-admin / ios-app"
              className="w-full bg-[#0a0d14] text-slate-100 text-[13px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
            />
          </div>

          <div>
            <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
              简短说明（可选，帮总控精准区分多个项目）
            </label>
            <input
              type="text"
              value={description}
              onChange={(e) => setDescription(e.target.value)}
              placeholder="例如：Go 订单与支付后端服务，PostgreSQL + Redis"
              className="w-full bg-[#0a0d14] text-slate-100 text-[13px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
            />
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div>
              <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
                子 Agent 默认权限模式
              </label>
              <select
                value={defaultMode}
                onChange={(e) => setDefaultMode(e.target.value)}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              >
                <option value="turbo">⚡ Turbo（默认：全自动无权限阻断）</option>
                <option value="auto">Auto（标准自动）</option>
                <option value="accept-edits">Accept-Edits（高危命令暂停确认）</option>
                <option value="plan">Plan（先出方案等你拍板）</option>
              </select>
            </div>
          </div>

          <div>
            <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
              Worktree 初始化脚本（可选）
            </label>
            <input
              type="text"
              value={initScript}
              onChange={(e) => setInitScript(e.target.value)}
              placeholder='例如：ln -sf "$REPO_ROOT/.env" .env'
              className="w-full bg-[#0a0d14] text-slate-100 text-[12px] font-mono px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
            />
            <p className="text-[11px] text-slate-500 mt-1">
              新建隔离 worktree 后自动在 worktree 目录下执行，可用 <code className="text-slate-400">$REPO_ROOT</code> 引用主仓库路径。
            </p>
          </div>

          <div>
            <label className="block text-[12px] font-medium text-slate-300 mb-1.5">
              默认执行约束（可选，派发到该项目时自动注入给子 Agent）
            </label>
            <textarea
              rows={2}
              value={defaultInstructions}
              onChange={(e) => setDefaultInstructions(e.target.value)}
              placeholder="例如：修改代码后必须运行 pnpm test；禁止改动 migrations 目录下的历史文件"
              className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60 resize-none"
            />
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={onClose}
              className="px-4 py-2 rounded-xl text-[12.5px] text-slate-300 hover:bg-white/[0.06] cursor-pointer"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={saving}
              className="px-4 py-2 rounded-xl text-[12.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 cursor-pointer"
            >
              {saving ? "保存中..." : "保存项目"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
