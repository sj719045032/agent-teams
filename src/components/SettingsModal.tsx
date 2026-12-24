import React, { useEffect, useState } from "react";
import {
  X,
  Settings,
  Bell,
  Clock,
  Terminal,
  Code2,
  RotateCcw,
  Zap,
  Cpu,
  RefreshCw,
} from "lucide-react";
import type { AppSettings, ModelInfo } from "../types";
import { api } from "../lib/api";

interface SettingsModalProps {
  settings: AppSettings;
  models: ModelInfo[];
  logFile?: string;
  onRefreshModels: () => Promise<void>;
  onClose: () => void;
  onSaved: (s: AppSettings) => void;
  onResetMaster: () => Promise<void>;
}

export const SettingsModal: React.FC<SettingsModalProps> = ({
  settings,
  models,
  logFile,
  onRefreshModels,
  onClose,
  onSaved,
  onResetMaster,
}) => {
  const [form, setForm] = useState<AppSettings>({ ...settings });
  const [applyModeToProjects, setApplyModeToProjects] = useState(true);
  const [saving, setSaving] = useState(false);
  const [refreshingModels, setRefreshingModels] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    try {
      const updated = await api.saveSettings(form);
      if (applyModeToProjects && form.defaultWorkerMode !== settings.defaultWorkerMode) {
        await api.setDefaultWorkerMode(form.defaultWorkerMode, true);
      }
      onSaved(updated);
      onClose();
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
        className="w-full max-w-lg rounded-2xl bg-[#101420] border border-white/[0.1] shadow-2xl overflow-hidden max-h-[88vh] flex flex-col"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="px-5 py-4 border-b border-white/[0.07] flex items-center justify-between shrink-0">
          <div className="flex items-center gap-2">
            <Settings className="w-4 h-4 text-indigo-400" />
            <h3 className="text-[14.5px] font-semibold text-white">全局设置</h3>
          </div>
          <button
            onClick={onClose}
            className="p-1 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <form onSubmit={handleSave} className="p-5 space-y-4 overflow-y-auto">
          {/* Default Worker Permission Mode */}
          <div className="p-3.5 rounded-xl bg-amber-500/[0.05] border border-amber-400/20 space-y-2.5">
            <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-amber-200">
              <Zap className="w-3.5 h-3.5 text-amber-400" />
              工作 Agent 默认权限模式
            </label>
            <select
              value={form.defaultWorkerMode}
              onChange={(e) =>
                setForm({ ...form, defaultWorkerMode: e.target.value })
              }
              className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-amber-400/50"
            >
              <option value="turbo">⚡ Turbo（默认：全自动放行，不卡权限弹窗）</option>
              <option value="auto">Auto（标准自动，受安全策略约束）</option>
              <option value="accept-edits">Accept-Edits（自动改文件，高危命令询问）</option>
              <option value="plan">Plan（仅规划方案，不动代码）</option>
            </select>
            <label className="flex items-center gap-2 text-[11.5px] text-slate-400 cursor-pointer">
              <input
                type="checkbox"
                checked={applyModeToProjects}
                onChange={(e) => setApplyModeToProjects(e.target.checked)}
                className="accent-amber-500 cursor-pointer"
              />
              修改时同步更新所有已注册项目的默认权限模式
            </label>
          </div>

          {/* Model Selection for Speed */}
          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <span className="text-[11.5px] text-slate-400">模型配置</span>
              <button
                type="button"
                disabled={refreshingModels}
                onClick={async () => {
                  setRefreshingModels(true);
                  try {
                    await onRefreshModels();
                  } finally {
                    setRefreshingModels(false);
                  }
                }}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-300 hover:bg-indigo-500/15 cursor-pointer disabled:opacity-40"
              >
                <RefreshCw
                  className={`w-3 h-3 ${refreshingModels ? "animate-spin" : ""}`}
                />
                刷新可用模型
              </button>
            </div>
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div>
              <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-300 mb-1.5">
                <Cpu className="w-3.5 h-3.5 text-indigo-400" />
                总控大管家模型（影响响应速度）
              </label>
              <select
                value={form.masterModel}
                onChange={(e) => setForm({ ...form, masterModel: e.target.value })}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12px] px-2.5 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              >
                <option value="">使用 agy 默认模型</option>
                {models.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.label}
                  </option>
                ))}
              </select>
            </div>

            <div>
              <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-300 mb-1.5">
                <Cpu className="w-3.5 h-3.5 text-emerald-400" />
                工作 Agent 默认模型
              </label>
              <select
                value={form.workerModel}
                onChange={(e) => setForm({ ...form, workerModel: e.target.value })}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12px] px-2.5 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              >
                <option value="">跟随 agy 全局默认模型</option>
                {models.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.label}
                  </option>
                ))}
              </select>
            </div>
          </div>
          </div>

          {/* Native Notifications */}
          <label className="flex items-center justify-between p-3 rounded-xl bg-white/[0.03] border border-white/[0.06] cursor-pointer">
            <div className="flex items-center gap-2.5">
              <Bell className="w-4 h-4 text-indigo-400" />
              <div>
                <p className="text-[13px] font-medium text-slate-200">
                  macOS 原生通知
                </p>
                <p className="text-[11px] text-slate-500">
                  任务完成、报错、待拍板或超时卡住时弹出系统提醒
                </p>
              </div>
            </div>
            <input
              type="checkbox"
              checked={form.notificationsEnabled}
              onChange={(e) =>
                setForm({ ...form, notificationsEnabled: e.target.checked })
              }
              className="w-4 h-4 accent-indigo-500 cursor-pointer"
            />
          </label>

          {/* Stall timeout + IDE command */}
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div>
              <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-300 mb-1.5">
                <Clock className="w-3.5 h-3.5 text-amber-400" />
                静默超时提醒（分钟）
              </label>
              <input
                type="number"
                min={1}
                max={120}
                value={form.stallTimeoutMinutes}
                onChange={(e) =>
                  setForm({
                    ...form,
                    stallTimeoutMinutes: Math.max(1, Number(e.target.value) || 8),
                  })
                }
                className="w-full bg-[#0a0d14] text-slate-100 text-[13px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              />
            </div>

            <div>
              <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-300 mb-1.5">
                <Code2 className="w-3.5 h-3.5 text-sky-400" />
                外部 IDE 打开命令
              </label>
              <input
                type="text"
                value={form.ideCommand}
                onChange={(e) => setForm({ ...form, ideCommand: e.target.value })}
                placeholder="code 或 cursor"
                className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] font-mono px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              />
            </div>
          </div>

          {/* agy binary path */}
          <div>
            <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-300 mb-1.5">
              <Terminal className="w-3.5 h-3.5 text-violet-400" />
              agy CLI 路径
            </label>
            <input
              type="text"
              value={form.agyPath}
              onChange={(e) => setForm({ ...form, agyPath: e.target.value })}
              className="w-full bg-[#0a0d14] text-slate-100 text-[12px] font-mono px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
            />
            {logFile && (
              <p className="text-[11px] text-slate-500 font-mono mt-1.5 truncate" title={logFile}>
                诊断日志：{logFile}
              </p>
            )}
          </div>

          {/* Footer */}
          <div className="pt-2 border-t border-white/[0.06] flex items-center justify-between">
            <button
              type="button"
              onClick={async () => {
                await onResetMaster();
                onClose();
              }}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] text-amber-300 bg-amber-500/10 hover:bg-amber-500/20 border border-amber-500/20 cursor-pointer"
            >
              <RotateCcw className="w-3.5 h-3.5" />
              清空总控上下文
            </button>

            <div className="flex gap-2">
              <button
                type="button"
                onClick={onClose}
                className="px-3.5 py-2 rounded-xl text-[12.5px] text-slate-300 hover:bg-white/[0.06] cursor-pointer"
              >
                取消
              </button>
              <button
                type="submit"
                disabled={saving}
                className="px-4 py-2 rounded-xl text-[12.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 cursor-pointer"
              >
                {saving ? "保存中..." : "保存"}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
};
