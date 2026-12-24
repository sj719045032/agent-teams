import React from "react";
import {
  FolderPlus,
  Minimize2,
  Maximize2,
  Settings,
  AlertTriangle,
  Sparkles,
} from "lucide-react";

interface TopBarProps {
  runningCount: number;
  attentionCount: number;
  compact: boolean;
  onToggleCompact: () => void;
  onAddProject: () => void;
  onOpenSettings: () => void;
}

export const TopBar: React.FC<TopBarProps> = ({
  runningCount,
  attentionCount,
  compact,
  onToggleCompact,
  onAddProject,
  onOpenSettings,
}) => {
  return (
    <header
      data-tauri-drag-region
      className="h-11 shrink-0 flex items-center justify-between pl-[80px] pr-3.5 border-b border-white/[0.06] bg-[#0b0e15]/95 backdrop-blur-xl select-none"
    >
      {/* Left: Minimal Brand + Subtle Live Indicator Only */}
      <div data-tauri-drag-region className="flex items-center gap-2.5 min-w-0">
        <div className="w-5 h-5 rounded-md bg-gradient-to-br from-indigo-500 via-violet-500 to-sky-400 flex items-center justify-center shadow-[0_0_12px_rgba(99,102,241,0.4)] shrink-0">
          <Sparkles className="w-3 h-3 text-white" />
        </div>
        <span className="text-[13px] font-semibold tracking-tight text-white">
          Agent Teams
        </span>

        {runningCount > 0 && (
          <span className="inline-flex items-center gap-1.5 text-[11px] text-sky-300/90 ml-1 tabular-nums min-w-[66px]">
            <span className="w-1.5 h-1.5 rounded-full bg-sky-400 status-pulse shrink-0" />
            {runningCount} 运行中
          </span>
        )}

        {attentionCount > 0 && (
          <span className="inline-flex items-center gap-1 text-[11px] text-amber-300 ml-1 tabular-nums min-w-[64px]">
            <AlertTriangle className="w-3 h-3 shrink-0" />
            {attentionCount} 待处理
          </span>
        )}
      </div>

      {/* Right: Clean Utility Actions */}
      <div className="flex items-center gap-1.5 shrink-0">
        {!compact && (
          <button
            onClick={onAddProject}
            className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[12px] font-medium text-slate-200 bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.08] transition-colors cursor-pointer"
          >
            <FolderPlus className="w-3.5 h-3.5 text-indigo-400" />
            添加项目
          </button>
        )}

        <button
          onClick={onToggleCompact}
          title={compact ? "展开完整双栏视图" : "切换迷你侧停模式（置顶窄条）"}
          className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[12px] font-medium border transition-colors cursor-pointer ${
            compact
              ? "bg-indigo-500/20 text-indigo-200 border-indigo-400/35 hover:bg-indigo-500/30"
              : "text-slate-300 bg-white/[0.04] hover:bg-white/[0.09] border-white/[0.07]"
          }`}
        >
          {compact ? (
            <>
              <Maximize2 className="w-3.5 h-3.5" />
              展开
            </>
          ) : (
            <>
              <Minimize2 className="w-3.5 h-3.5" />
              迷你
            </>
          )}
        </button>

        <button
          onClick={onOpenSettings}
          title="全局设置"
          className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] border border-transparent hover:border-white/[0.07] transition-colors cursor-pointer"
        >
          <Settings className="w-4 h-4" />
        </button>
      </div>
    </header>
  );
};
