import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowUpRight,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Compass,
  FileDiff,
  FolderGit2,
  FolderInput,
  FolderPlus,
  LayoutList,
  Loader2,
  PenLine,
  Search,
  Settings,
  Shield,
  Sparkles,
  X,
  Zap,
} from "lucide-react";
import type {
  AppSettings,
  HealthStatus,
  MasterMessage,
  Project,
  Task,
  WorkerMode,
} from "../../types";
import type { OnboardingProgress } from "./onboardingState";
import { useAppStore } from "../../store/appStore";

export interface OnboardingQuickstartProps {
  projects: Project[];
  tasks: Task[];
  health: HealthStatus | null;
  messages: MasterMessage[];
  settings: AppSettings;
  progress: OnboardingProgress;
  collapsed?: boolean;
  busy?: boolean;
  onToggleCollapse?: () => void;
  onDismiss: () => void;
  onStartTour: () => void;
  onSendPrompt: (prompt: string) => void | Promise<void>;
  onFillPrompt: (prompt: string) => void;
  onPickFolder: () => void | Promise<void>;
  onUpdateSettings: (patch: Partial<AppSettings>) => void | Promise<void>;
  onOpenSettings?: () => void;
  onMarkFirstCommandSent?: () => void;
  className?: string;
}

interface PromptTemplate {
  id: string;
  badge: string;
  badgeClass: string;
  icon: React.ReactNode;
  title: string;
  subtitle: string;
  prompt: string;
  requiresProject: boolean;
}

const SCAN_REPOS_PROMPT =
  "请扫描以下目录中的 Git 仓库并列出可接入项目：~/";

export const OnboardingQuickstart: React.FC<OnboardingQuickstartProps> =
  React.memo(
    ({
      projects,
      health,
      settings,
      progress,
      collapsed = false,
      busy: busyProp,
      onToggleCollapse,
      onDismiss,
      onStartTour,
      onSendPrompt,
      onFillPrompt,
      onPickFolder,
      onUpdateSettings,
      onOpenSettings,
      onMarkFirstCommandSent,
      className = "",
    }) => {
      const storeMasterBusy = useAppStore((s) => s.masterBusy);
      const busy = busyProp ?? storeMasterBusy;
      const [pickingFolder, setPickingFolder] = useState(false);
      const [switchingMode, setSwitchingMode] = useState(false);

      const hasProject = projects.length > 0;
      const primaryProject = projects[0] ?? null;
      const currentMode: WorkerMode = settings.defaultWorkerMode || "turbo";
      const isTurbo = currentMode === "turbo";
      const isAuto = currentMode === "auto";

      const templates = useMemo<PromptTemplate[]>(() => {
        const targetLabel = primaryProject ? `@${primaryProject.name}` : "@你的项目";
        return [
          {
            id: "audit",
            badge: "只读零风险",
            badgeClass:
              "bg-sky-500/15 text-sky-300 border-sky-400/25",
            icon: <Search className="w-3.5 h-3.5 text-sky-400" />,
            title: "🔍 盘点项目结构与待优化点",
            subtitle: primaryProject
              ? `只读分析 ${targetLabel} 架构与优化清单，不改代码`
              : `示例：分析 ${targetLabel} 核心架构（先完成第 1 步）`,
            prompt: primaryProject
              ? `帮我盘点 @${primaryProject.name} 的核心项目结构与当前最值得处理的待优化点（只读分析出方案，严禁修改任何代码）。`
              : "",
            requiresProject: true,
          },
          {
            id: "diff",
            badge: "直出双栏 Diff",
            badgeClass:
              "bg-indigo-500/15 text-indigo-300 border-indigo-400/25",
            icon: <FileDiff className="w-3.5 h-3.5 text-indigo-400" />,
            title: "⚡ 查看项目最新代码 Diff",
            subtitle: primaryProject
              ? `检查 ${targetLabel} 工作区与近期改动，秒看 Diff`
              : `示例：查看 ${targetLabel} 代码 Diff（先完成第 1 步）`,
            prompt: primaryProject
              ? `帮我检查 @${primaryProject.name} 当前工作区和最近一次提交的代码 Diff 概况，总结核心改动。`
              : "",
            requiresProject: true,
          },
          {
            id: "capabilities",
            badge: "/ 斜杠能力",
            badgeClass:
              "bg-emerald-500/15 text-emerald-300 border-emerald-400/25",
            icon: <LayoutList className="w-3.5 h-3.5 text-emerald-400" />,
            title: "📋 查看当前工作台全部能力",
            subtitle: "一键了解 / 指令、@ 提及与并发任务闭环",
            prompt:
              "请用简洁清单介绍 Agent Teams 当前工作台的核心能力、常用 / 斜杠指令与 @ 项目提及玩法，并汇总当前工作台状态。",
            requiresProject: false,
          },
        ];
      }, [primaryProject]);

      const handleTriggerSend = async (prompt: string) => {
        if (!prompt || busy) return;
        onMarkFirstCommandSent?.();
        await onSendPrompt(prompt);
      };

      const handlePick = async () => {
        if (pickingFolder || busy) return;
        setPickingFolder(true);
        try {
          await onPickFolder();
        } finally {
          setPickingFolder(false);
        }
      };

      const handleSwitchMode = async (mode: "turbo" | "auto") => {
        if (switchingMode || currentMode === mode) return;
        setSwitchingMode(true);
        try {
          await onUpdateSettings({ defaultWorkerMode: mode });
        } finally {
          setSwitchingMode(false);
        }
      };

      const nextStepHint = !progress.steps.project.completed
        ? "下一步：接入第一个本地项目"
        : !progress.steps.environment.completed
        ? "下一步：确认 agy CLI 环境就绪"
        : !progress.steps.firstCommand.completed
        ? "下一步：点击模板发出首条指挥"
        : "全部就绪，随时用总控并发派活";

      const renderStepBadge = (
        stepNum: 1 | 2 | 3,
        completed: boolean,
        warning = false
      ) => {
        if (completed) {
          return (
            <span className="w-5 h-5 rounded-full bg-emerald-500/20 border border-emerald-400/40 flex items-center justify-center shrink-0">
              <Check className="w-3 h-3 text-emerald-300" />
            </span>
          );
        }
        if (warning) {
          return (
            <span className="w-5 h-5 rounded-full bg-amber-500/20 border border-amber-400/45 flex items-center justify-center shrink-0">
              <AlertTriangle className="w-3 h-3 text-amber-300" />
            </span>
          );
        }
        const isActive = progress.activeStep === stepNum;
        return (
          <span
            className={`w-5 h-5 rounded-full text-[11px] font-semibold tabular-nums flex items-center justify-center shrink-0 border ${
              isActive
                ? "bg-indigo-500/25 text-indigo-200 border-indigo-400/50 shadow-[0_0_12px_rgba(99,102,241,0.3)]"
                : "bg-white/[0.04] text-slate-400 border-white/[0.1]"
            }`}
          >
            {stepNum}
          </span>
        );
      };

      return (
        <section
          aria-label="新手指引：3 步极速上手"
          className={`rounded-2xl border border-indigo-400/22 bg-gradient-to-b from-[#151a2a]/92 via-[#121625]/92 to-[#0f1320]/95 backdrop-blur-md shadow-[0_14px_44px_rgba(0,0,0,0.45),inset_0_1px_0_rgba(255,255,255,0.05)] overflow-hidden transition-all ${className}`}
        >
          {/* Header Bar */}
          <div className="px-4 py-3 flex items-center justify-between gap-3 flex-wrap border-b border-white/[0.06] bg-white/[0.015]">
            <div className="flex items-center gap-2.5 min-w-0">
              <div className="w-8 h-8 rounded-xl bg-gradient-to-br from-indigo-500 via-violet-500 to-sky-400 flex items-center justify-center shadow-[0_0_20px_rgba(99,102,241,0.38)] shrink-0">
                <Sparkles className="w-4 h-4 text-white" />
              </div>

              <div className="min-w-0">
                <div className="flex items-center gap-2 flex-wrap">
                  <h2 className="text-[13.5px] font-semibold text-white tracking-tight">
                    3 步极速上手 Agent Teams
                  </h2>
                  <span
                    className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10.5px] font-medium tabular-nums border ${
                      progress.allCompleted
                        ? "bg-emerald-500/15 text-emerald-300 border-emerald-400/30"
                        : "bg-indigo-500/15 text-indigo-200 border-indigo-400/30"
                    }`}
                  >
                    {progress.allCompleted && (
                      <CheckCircle2 className="w-3 h-3 text-emerald-400" />
                    )}
                    {progress.completedCount}/{progress.totalSteps} 已完成
                  </span>
                </div>
                <p className="text-[11.5px] text-slate-400 truncate mt-0.5">
                  {collapsed
                    ? nextStepHint
                    : "单画布总控工作台：接项目、派并发、看 Diff 一句话搞定"}
                </p>
              </div>
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                onClick={onStartTour}
                className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/30 transition-colors cursor-pointer"
              >
                <Compass className="w-3.5 h-3.5 text-indigo-300" />
                30 秒功能导览
              </button>

              {onToggleCollapse && (
                <button
                  type="button"
                  onClick={onToggleCollapse}
                  title={collapsed ? "展开新手指引" : "折叠新手指引"}
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.07] transition-colors cursor-pointer"
                >
                  {collapsed ? (
                    <>
                      <span>展开</span>
                      <ChevronDown className="w-3.5 h-3.5" />
                    </>
                  ) : (
                    <>
                      <span>收起</span>
                      <ChevronUp className="w-3.5 h-3.5" />
                    </>
                  )}
                </button>
              )}

              <button
                type="button"
                onClick={onDismiss}
                className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.07] transition-colors cursor-pointer"
              >
                <span>
                  {progress.allCompleted ? "完成并关闭" : "暂不需要，直接开始"}
                </span>
                <X className="w-3.5 h-3.5" />
              </button>
            </div>
          </div>

          {/* Slim Progress Bar */}
          <div className="h-[2.5px] w-full bg-white/[0.05] overflow-hidden">
            <div
              className={`h-full transition-all duration-500 ease-out ${
                progress.allCompleted
                  ? "bg-gradient-to-r from-emerald-400 to-teal-300"
                  : "bg-gradient-to-r from-indigo-500 via-violet-500 to-sky-400"
              }`}
              style={{ width: `${Math.max(progress.percent, 6)}%` }}
            />
          </div>

          {/* Collapsible 3-Step Interactive Content */}
          {!collapsed && (
            <div className="p-3.5 space-y-2.5">
              {/* Step 1: Connect First Project */}
              <div
                className={`rounded-xl p-3 border transition-colors ${
                  progress.steps.project.completed
                    ? "bg-emerald-500/[0.04] border-emerald-400/20"
                    : progress.activeStep === 1
                    ? "bg-indigo-500/[0.06] border-indigo-400/30"
                    : "bg-white/[0.02] border-white/[0.06]"
                }`}
              >
                <div className="flex items-start justify-between gap-2 flex-wrap">
                  <div className="flex items-start gap-2.5 min-w-0">
                    {renderStepBadge(1, progress.steps.project.completed)}
                    <div className="min-w-0">
                      <div className="flex items-center gap-2 flex-wrap">
                        <span className="text-[12.5px] font-medium text-slate-100">
                          接入第一个本地项目
                        </span>
                        {hasProject && (
                          <span className="inline-flex items-center gap-1 text-[10.5px] px-1.5 py-0.5 rounded-md bg-emerald-500/15 text-emerald-300 border border-emerald-400/25">
                            <FolderGit2 className="w-3 h-3" />
                            已接入 {projects.length} 个
                            {primaryProject ? `（@${primaryProject.name}）` : ""}
                          </span>
                        )}
                      </div>
                      <p className="text-[11.5px] text-slate-400 mt-0.5">
                        接入代码目录后，就能用{" "}
                        <span className="font-mono text-indigo-300">@项目名</span>{" "}
                        并发派发子 Agent 任务。
                      </p>
                    </div>
                  </div>
                </div>

                <div className="mt-2.5 pl-7 flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => onFillPrompt(SCAN_REPOS_PROMPT)}
                    className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium transition-all cursor-pointer disabled:opacity-45 ${
                      hasProject
                        ? "text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/30"
                        : "text-white bg-gradient-to-r from-indigo-500 to-violet-500 hover:from-indigo-400 hover:to-violet-400 shadow-[0_4px_16px_rgba(99,102,241,0.32)]"
                    }`}
                  >
                    <Sparkles className="w-3.5 h-3.5" />
                    AI 扫描本地仓库
                  </button>

                  <button
                    type="button"
                    disabled={pickingFolder || busy}
                    onClick={() => void handlePick()}
                    className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-slate-200 bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.09] transition-colors cursor-pointer disabled:opacity-45"
                  >
                    {pickingFolder ? (
                      <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-300" />
                    ) : (
                      <FolderPlus className="w-3.5 h-3.5 text-indigo-400" />
                    )}
                    选择本地文件夹
                  </button>

                  <span className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px] text-slate-400 bg-white/[0.03] border border-dashed border-white/[0.12]">
                    <FolderInput className="w-3 h-3 text-indigo-300/80 shrink-0" />
                    支持直接从 Finder 拖入项目文件夹到窗口
                  </span>
                </div>
              </div>

              {/* Step 2: CLI Health & Execution Mode */}
              <div
                className={`rounded-xl p-3 border transition-colors ${
                  progress.steps.environment.completed
                    ? "bg-emerald-500/[0.04] border-emerald-400/20"
                    : health && !health.agyFound
                    ? "bg-amber-500/[0.06] border-amber-400/30"
                    : progress.activeStep === 2
                    ? "bg-indigo-500/[0.06] border-indigo-400/30"
                    : "bg-white/[0.02] border-white/[0.06]"
                }`}
              >
                <div className="flex items-start justify-between gap-3 flex-wrap">
                  <div className="flex items-start gap-2.5 min-w-0 flex-1">
                    {renderStepBadge(
                      2,
                      progress.steps.environment.completed,
                      Boolean(health && !health.agyFound)
                    )}
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2 flex-wrap">
                        <span className="text-[12.5px] font-medium text-slate-100">
                          确认 CLI 与执行模式就绪
                        </span>

                        {/* Live agy CLI Health Lamp */}
                        {health === null ? (
                          <span className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[10.5px] bg-white/[0.05] text-slate-400 border border-white/[0.08]">
                            <Loader2 className="w-2.5 h-2.5 animate-spin" />
                            检测 agy CLI…
                          </span>
                        ) : health.agyFound ? (
                          <span
                            title={health.agyPath}
                            className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[10.5px] bg-emerald-500/15 text-emerald-300 border border-emerald-400/30"
                          >
                            <span className="w-1.5 h-1.5 rounded-full bg-emerald-400" />
                            agy CLI 就绪
                          </span>
                        ) : (
                          <span className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[10.5px] bg-amber-500/15 text-amber-200 border border-amber-400/35">
                            <span className="w-1.5 h-1.5 rounded-full bg-amber-400 status-pulse" />
                            未找到 agy CLI
                          </span>
                        )}
                      </div>

                      {health && !health.agyFound ? (
                        <div className="mt-1.5 flex items-center gap-2 flex-wrap text-[11.5px] text-amber-200/90">
                          <span>
                            请先安装 <code className="font-mono text-amber-100">agy</code>{" "}
                            或在全局设置中填写可执行路径（当前：
                            <code className="font-mono text-amber-100">
                              {settings.agyPath || "agy"}
                            </code>
                            ）。
                          </span>
                          {onOpenSettings && (
                            <button
                              type="button"
                              onClick={onOpenSettings}
                              className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-amber-500/20 hover:bg-amber-500/30 text-amber-100 text-[11px] font-medium cursor-pointer"
                            >
                              <Settings className="w-3 h-3" />
                              去设置路径
                            </button>
                          )}
                        </div>
                      ) : (
                        <p className="text-[11.5px] text-slate-400 mt-0.5">
                          {isTurbo
                            ? "推荐 Turbo 全自动：子 Agent 改文件与跑测试不卡权限弹窗，真正放手并发。"
                            : isAuto
                            ? "当前为 Auto 标准模式：遇到敏感命令会暂停等你确认；想全自动不中断可一键切到 Turbo。"
                            : `当前为 ${currentMode} 模式；日常并发推荐一键切到 Turbo 全自动，改文件跑测试不卡权限弹窗。`}
                        </p>
                      )}
                    </div>
                  </div>

                  {/* 1-Click Turbo / Auto Mode Switch */}
                  <div className="pl-7 sm:pl-0 flex items-center gap-1 p-0.5 rounded-xl bg-[#0a0d14] border border-white/[0.08] shrink-0 self-start">
                    <button
                      type="button"
                      disabled={switchingMode}
                      onClick={() => void handleSwitchMode("turbo")}
                      className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium transition-colors cursor-pointer disabled:opacity-50 ${
                        isTurbo
                          ? "bg-amber-500/22 text-amber-200 border border-amber-400/35 shadow-[0_0_12px_rgba(245,158,11,0.16)]"
                          : "text-slate-400 hover:text-slate-200 border border-transparent"
                      }`}
                    >
                      <Zap className="w-3 h-3 text-amber-400" />
                      Turbo 全自动
                    </button>
                    <button
                      type="button"
                      disabled={switchingMode}
                      onClick={() => void handleSwitchMode("auto")}
                      className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium transition-colors cursor-pointer disabled:opacity-50 ${
                        isAuto
                          ? "bg-indigo-500/22 text-indigo-200 border border-indigo-400/35"
                          : "text-slate-400 hover:text-slate-200 border border-transparent"
                      }`}
                    >
                      <Shield className="w-3 h-3 text-indigo-300" />
                      Auto 标准
                    </button>
                  </div>
                </div>
              </div>

              {/* Step 3: Send First Command (Ready-to-Use Templates) */}
              <div
                className={`rounded-xl p-3 border transition-colors ${
                  progress.steps.firstCommand.completed
                    ? "bg-emerald-500/[0.04] border-emerald-400/20"
                    : progress.activeStep === 3
                    ? "bg-indigo-500/[0.06] border-indigo-400/30"
                    : "bg-white/[0.02] border-white/[0.06]"
                }`}
              >
                <div className="flex items-start gap-2.5">
                  {renderStepBadge(3, progress.steps.firstCommand.completed)}
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center justify-between gap-2 flex-wrap">
                      <span className="text-[12.5px] font-medium text-slate-100">
                        向总控发出第一条指挥
                      </span>
                      <span className="text-[11px] text-slate-500">
                        点击直接派发 · 点右侧铅笔填入微调
                      </span>
                    </div>
                    <p className="text-[11.5px] text-slate-400 mt-0.5">
                      {hasProject
                        ? `已自动带入 @${primaryProject?.name}，点一下即可跑通 Agent Teams 完整闭环：`
                        : "接入项目后自动带入真实项目名；现在也可以先点击第 3 张卡片探索工作台能力："}
                    </p>
                  </div>
                </div>

                <div className="mt-2.5 pl-7 grid grid-cols-1 md:grid-cols-3 gap-2">
                  {templates.map((tpl) => {
                    const locked = tpl.requiresProject && !hasProject;
                    return (
                      <div
                        key={tpl.id}
                        className={`group relative rounded-xl border transition-all flex flex-col justify-between ${
                          locked
                            ? "bg-white/[0.015] border-white/[0.05] opacity-60"
                            : "bg-[#111522]/85 border-white/[0.07] hover:border-indigo-400/40 hover:bg-[#161c2e]"
                        }`}
                      >
                        <button
                          type="button"
                          disabled={locked || busy}
                          onClick={() => void handleTriggerSend(tpl.prompt)}
                          title={
                            locked
                              ? "请先完成第 1 步接入本地项目"
                              : `点击立即发送：${tpl.prompt}`
                          }
                          className="w-full text-left p-2.5 pb-2 cursor-pointer disabled:cursor-not-allowed"
                        >
                          <div className="flex items-center justify-between gap-1.5 mb-1.5">
                            <span
                              className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10px] font-medium border ${tpl.badgeClass}`}
                            >
                              {tpl.icon}
                              {tpl.badge}
                            </span>
                            {locked ? (
                              <span className="text-[10px] text-slate-500">
                                需先接入项目
                              </span>
                            ) : (
                              <ArrowUpRight className="w-3.5 h-3.5 text-slate-500 group-hover:text-indigo-300 transition-colors" />
                            )}
                          </div>
                          <div className="text-[12px] font-medium text-slate-100 leading-snug">
                            {tpl.title}
                          </div>
                          <p className="text-[11px] text-slate-400 mt-1 line-clamp-2 leading-relaxed">
                            {tpl.subtitle}
                          </p>
                        </button>

                        {!locked && (
                          <div className="px-2.5 pb-2 pt-0.5 flex items-center justify-end border-t border-white/[0.04]">
                            <button
                              type="button"
                              disabled={busy}
                              onClick={(e) => {
                                e.stopPropagation();
                                onFillPrompt(tpl.prompt);
                              }}
                              title="填入输入框继续编辑"
                              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-40"
                            >
                              <PenLine className="w-2.5 h-2.5" />
                              填入编辑
                            </button>
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              </div>

              {/* Compact Power-User Cheatsheet Strip */}
              <div className="pt-0.5 px-1 flex items-center justify-between gap-2 flex-wrap text-[11px] text-slate-500">
                <div className="flex items-center gap-3 flex-wrap">
                  <span className="inline-flex items-center gap-1">
                    <kbd className="px-1.5 py-0.5 rounded bg-white/[0.06] border border-white/[0.08] font-mono text-[10px] text-indigo-300">
                      @
                    </kbd>
                    <span>指定项目或任务</span>
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <kbd className="px-1.5 py-0.5 rounded bg-white/[0.06] border border-white/[0.08] font-mono text-[10px] text-indigo-300">
                      /
                    </kbd>
                    <span>展开能力菜单</span>
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <kbd className="px-1.5 py-0.5 rounded bg-white/[0.06] border border-white/[0.08] font-mono text-[10px] text-slate-300">
                      ⌘K
                    </kbd>
                    <span>聚焦输入</span>
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <kbd className="px-1.5 py-0.5 rounded bg-white/[0.06] border border-white/[0.08] font-mono text-[10px] text-slate-300">
                      ⌘M
                    </kbd>
                    <span>迷你置顶浮窗</span>
                  </span>
                </div>

                <span className="text-[10.5px] text-slate-500">
                  随时可通过顶栏 <span className="font-mono text-slate-300">?</span> 或{" "}
                  <span className="font-mono text-indigo-300">/guide</span> 重新打开指引
                </span>
              </div>
            </div>
          )}
        </section>
      );
    }
  );

OnboardingQuickstart.displayName = "OnboardingQuickstart";
