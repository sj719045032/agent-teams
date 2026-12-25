import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowUpRight,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Compass,
  FolderGit2,
  FolderInput,
  FolderPlus,
  LayoutList,
  Loader2,
  PenLine,
  Search,
  Settings,
  Shield,
  ShieldCheck,
  Sparkles,
  Users,
  X,
} from "lucide-react";
import type {
  AppSettings,
  HealthStatus,
  MasterMessage,
  Project,
  ProviderBinaryStatus,
  Task,
  WorkerMode,
} from "../../types";
import type { OnboardingProgress } from "./onboardingState";
import { useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";

export interface OnboardingQuickstartProps {
  projects: Project[];
  tasks: Task[];
  health: HealthStatus | null;
  providers?: ProviderBinaryStatus[];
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

export const OnboardingQuickstart: React.FC<OnboardingQuickstartProps> =
  React.memo(
    ({
      projects,
      health,
      providers = [],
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
      const { t } = useI18n();
      const storeMasterBusy = useAppStore((s) => s.masterBusy);
      const busy = busyProp ?? storeMasterBusy;
      const [pickingFolder, setPickingFolder] = useState(false);
      const [switchingMode, setSwitchingMode] = useState(false);

      const hasProject = projects.length > 0;
      const primaryProject = projects[0] ?? null;
      const currentMode: WorkerMode = settings.defaultWorkerMode || "auto";
      const isAuto = currentMode === "auto";
      const isAcceptEdits = currentMode === "accept-edits";

      const installedProviders = useMemo(
        () => providers.filter((p) => p.installed),
        [providers]
      );
      const detectingCli = providers.length === 0 && health === null;
      const anyCliReady =
        installedProviders.length > 0 || Boolean(health?.agyFound);
      const readyCount =
        installedProviders.length > 0
          ? installedProviders.length
          : health?.agyFound
          ? 1
          : 0;

      const templates = useMemo<PromptTemplate[]>(() => {
        const projectName = primaryProject?.name ?? "";
        return [
          {
            id: "audit",
            badge: t("onboarding.quickstart.tplAuditBadge"),
            badgeClass: "bg-sky-500/15 text-sky-300 border-sky-400/25",
            icon: <Search className="w-3.5 h-3.5 text-sky-400" />,
            title: t("onboarding.quickstart.tplAuditTitle"),
            subtitle: primaryProject
              ? t("onboarding.quickstart.tplAuditSubWithProject", {
                  project: projectName,
                })
              : t("onboarding.quickstart.tplAuditSubNoProject"),
            prompt: primaryProject
              ? t("onboarding.quickstart.tplAuditPrompt", {
                  project: projectName,
                })
              : "",
            requiresProject: true,
          },
          {
            id: "team",
            badge: t("onboarding.quickstart.tplTeamBadge"),
            badgeClass: "bg-indigo-500/15 text-indigo-300 border-indigo-400/25",
            icon: <Users className="w-3.5 h-3.5 text-indigo-400" />,
            title: t("onboarding.quickstart.tplTeamTitle"),
            subtitle: primaryProject
              ? t("onboarding.quickstart.tplTeamSubWithProject", {
                  project: projectName,
                })
              : t("onboarding.quickstart.tplTeamSubNoProject"),
            prompt: primaryProject
              ? t("onboarding.quickstart.tplTeamPrompt", {
                  project: projectName,
                })
              : "",
            requiresProject: true,
          },
          {
            id: "status",
            badge: t("onboarding.quickstart.tplStatusBadge"),
            badgeClass:
              "bg-emerald-500/15 text-emerald-300 border-emerald-400/25",
            icon: <LayoutList className="w-3.5 h-3.5 text-emerald-400" />,
            title: t("onboarding.quickstart.tplStatusTitle"),
            subtitle: t("onboarding.quickstart.tplStatusSub"),
            prompt: t("onboarding.quickstart.tplStatusPrompt"),
            requiresProject: false,
          },
        ];
      }, [primaryProject, t]);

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

      const handleSwitchMode = async (mode: "auto" | "accept-edits") => {
        if (switchingMode || currentMode === mode) return;
        setSwitchingMode(true);
        try {
          await onUpdateSettings({ defaultWorkerMode: mode });
        } finally {
          setSwitchingMode(false);
        }
      };

      const nextStepHint = !progress.steps.project.completed
        ? t("onboarding.quickstart.nextHintProject")
        : !progress.steps.environment.completed
        ? t("onboarding.quickstart.nextHintEnv")
        : !progress.steps.firstCommand.completed
        ? t("onboarding.quickstart.nextHintCommand")
        : t("onboarding.quickstart.nextHintReady");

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
          aria-label={t("onboarding.quickstart.ariaLabel")}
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
                    {t("onboarding.quickstart.title")}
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
                    {t("onboarding.quickstart.completedBadge", {
                      completed: progress.completedCount,
                      total: progress.totalSteps,
                    })}
                  </span>
                </div>
                <p className="text-[11.5px] text-slate-400 truncate mt-0.5">
                  {collapsed
                    ? nextStepHint
                    : t("onboarding.quickstart.subtitle")}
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
                {t("onboarding.quickstart.tourBtn")}
              </button>

              {onToggleCollapse && (
                <button
                  type="button"
                  onClick={onToggleCollapse}
                  title={
                    collapsed
                      ? t("onboarding.quickstart.expandTitle")
                      : t("onboarding.quickstart.collapseTitle")
                  }
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-100 hover:bg-white/[0.07] transition-colors cursor-pointer"
                >
                  {collapsed ? (
                    <>
                      <span>{t("onboarding.quickstart.expandBtn")}</span>
                      <ChevronDown className="w-3.5 h-3.5" />
                    </>
                  ) : (
                    <>
                      <span>{t("onboarding.quickstart.collapseBtn")}</span>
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
                  {progress.allCompleted
                    ? t("onboarding.quickstart.doneCloseBtn")
                    : t("onboarding.quickstart.dismissBtn")}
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
                          {t("onboarding.quickstart.step1Title")}
                        </span>
                        {hasProject && (
                          <span className="inline-flex items-center gap-1 text-[10.5px] px-1.5 py-0.5 rounded-md bg-emerald-500/15 text-emerald-300 border border-emerald-400/25">
                            <FolderGit2 className="w-3 h-3" />
                            {t("onboarding.quickstart.step1ConnectedCount", {
                              count: projects.length,
                            })}
                            {primaryProject ? ` (@${primaryProject.name})` : ""}
                          </span>
                        )}
                      </div>
                      <p className="text-[11.5px] text-slate-400 mt-0.5">
                        {t("onboarding.quickstart.step1DescPrefix")}
                        <span className="font-mono text-indigo-300">
                          {t("onboarding.quickstart.step1DescToken")}
                        </span>
                        {t("onboarding.quickstart.step1DescSuffix")}
                      </p>
                    </div>
                  </div>
                </div>

                <div className="mt-2.5 pl-7 flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() =>
                      onFillPrompt(t("onboarding.quickstart.scanReposPrompt"))
                    }
                    className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium transition-all cursor-pointer disabled:opacity-45 ${
                      hasProject
                        ? "text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/30"
                        : "text-white bg-gradient-to-r from-indigo-500 to-violet-500 hover:from-indigo-400 hover:to-violet-400 shadow-[0_4px_16px_rgba(99,102,241,0.32)]"
                    }`}
                  >
                    <Sparkles className="w-3.5 h-3.5" />
                    {t("onboarding.quickstart.scanReposBtn")}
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
                    {t("onboarding.quickstart.pickFolderBtn")}
                  </button>

                  <span className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px] text-slate-400 bg-white/[0.03] border border-dashed border-white/[0.12]">
                    <FolderInput className="w-3 h-3 text-indigo-300/80 shrink-0" />
                    {t("onboarding.quickstart.dragDropHint")}
                  </span>
                </div>
              </div>

              {/* Step 2: Multi-CLI Engine Detection & Default Permission Mode */}
              <div
                className={`rounded-xl p-3 border transition-colors ${
                  progress.steps.environment.completed
                    ? "bg-emerald-500/[0.04] border-emerald-400/20"
                    : !detectingCli && !anyCliReady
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
                      !detectingCli && !anyCliReady
                    )}
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5 flex-wrap">
                        <span className="text-[12.5px] font-medium text-slate-100">
                          {t("onboarding.quickstart.step2Title")}
                        </span>

                        {detectingCli ? (
                          <span className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[10.5px] bg-white/[0.05] text-slate-400 border border-white/[0.08]">
                            <Loader2 className="w-2.5 h-2.5 animate-spin" />
                            {t("onboarding.quickstart.detectingCli")}
                          </span>
                        ) : providers.length > 0 ? (
                          <div className="inline-flex items-center gap-1 flex-wrap">
                            {providers.map((p) => (
                              <span
                                key={p.providerId}
                                title={p.resolvedPath || p.displayName}
                                className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10.5px] border ${
                                  p.installed
                                    ? "bg-emerald-500/15 text-emerald-300 border-emerald-400/30"
                                    : "bg-white/[0.03] text-slate-500 border-white/[0.07]"
                                }`}
                              >
                                <span
                                  className={`w-1.5 h-1.5 rounded-full ${
                                    p.installed
                                      ? "bg-emerald-400"
                                      : "bg-slate-600"
                                  }`}
                                />
                                {p.displayName}
                              </span>
                            ))}
                          </div>
                        ) : anyCliReady ? (
                          <span className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[10.5px] bg-emerald-500/15 text-emerald-300 border border-emerald-400/30">
                            <span className="w-1.5 h-1.5 rounded-full bg-emerald-400" />
                            {t("onboarding.quickstart.cliReadyCount", {
                              count: readyCount,
                            })}
                          </span>
                        ) : (
                          <span className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[10.5px] bg-amber-500/15 text-amber-200 border border-amber-400/35">
                            <span className="w-1.5 h-1.5 rounded-full bg-amber-400 status-pulse" />
                            {t("onboarding.quickstart.cliNotFound")}
                          </span>
                        )}
                      </div>

                      {!detectingCli && !anyCliReady ? (
                        <div className="mt-1.5 flex items-center gap-2 flex-wrap text-[11.5px] text-amber-200/90">
                          <span>{t("onboarding.quickstart.cliMissingHint")}</span>
                          {onOpenSettings && (
                            <button
                              type="button"
                              onClick={onOpenSettings}
                              className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-amber-500/20 hover:bg-amber-500/30 text-amber-100 text-[11px] font-medium cursor-pointer"
                            >
                              <Settings className="w-3 h-3" />
                              {t("onboarding.quickstart.openSettingsBtn")}
                            </button>
                          )}
                        </div>
                      ) : (
                        <p className="text-[11.5px] text-slate-400 mt-0.5">
                          {isAuto
                            ? t("onboarding.quickstart.modeAutoDesc")
                            : isAcceptEdits
                            ? t("onboarding.quickstart.modeAcceptEditsDesc")
                            : t("onboarding.quickstart.modeOtherDesc", {
                                mode: currentMode,
                              })}
                        </p>
                      )}
                    </div>
                  </div>

                  {/* 1-Click Auto / Accept-Edits Mode Switch */}
                  <div className="pl-7 sm:pl-0 flex items-center gap-1 p-0.5 rounded-xl bg-[#0a0d14] border border-white/[0.08] shrink-0 self-start">
                    <button
                      type="button"
                      disabled={switchingMode}
                      onClick={() => void handleSwitchMode("auto")}
                      className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium transition-colors cursor-pointer disabled:opacity-50 ${
                        isAuto
                          ? "bg-indigo-500/22 text-indigo-200 border border-indigo-400/35 shadow-[0_0_12px_rgba(99,102,241,0.16)]"
                          : "text-slate-400 hover:text-slate-200 border border-transparent"
                      }`}
                    >
                      <ShieldCheck className="w-3 h-3 text-indigo-300" />
                      {t("onboarding.quickstart.modeAutoBtn")}
                    </button>
                    <button
                      type="button"
                      disabled={switchingMode}
                      onClick={() => void handleSwitchMode("accept-edits")}
                      className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium transition-colors cursor-pointer disabled:opacity-50 ${
                        isAcceptEdits
                          ? "bg-emerald-500/20 text-emerald-200 border border-emerald-400/35"
                          : "text-slate-400 hover:text-slate-200 border border-transparent"
                      }`}
                    >
                      <Shield className="w-3 h-3 text-emerald-300" />
                      {t("onboarding.quickstart.modeAcceptEditsBtn")}
                    </button>
                  </div>
                </div>
              </div>

              {/* Step 3: Send First Command (Ready-to-Use Skill Templates) */}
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
                        {t("onboarding.quickstart.step3Title")}
                      </span>
                      <span className="text-[11px] text-slate-500">
                        {t("onboarding.quickstart.step3ActionHint")}
                      </span>
                    </div>
                    <p className="text-[11.5px] text-slate-400 mt-0.5">
                      {hasProject && primaryProject
                        ? t("onboarding.quickstart.step3DescWithProject", {
                            project: primaryProject.name,
                          })
                        : t("onboarding.quickstart.step3DescNoProject")}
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
                              ? t("onboarding.quickstart.tplLockedTitle")
                              : t("onboarding.quickstart.tplSendTitle", {
                                  prompt: tpl.prompt,
                                })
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
                                {t("onboarding.quickstart.tplLockedHint")}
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
                              title={t("onboarding.quickstart.tplFillTitle")}
                              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] text-slate-400 hover:text-indigo-200 hover:bg-white/[0.07] transition-colors cursor-pointer disabled:opacity-40"
                            >
                              <PenLine className="w-2.5 h-2.5" />
                              {t("onboarding.quickstart.tplFillBtn")}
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
                    <span>{t("onboarding.quickstart.cheatMention")}</span>
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <kbd className="px-1.5 py-0.5 rounded bg-white/[0.06] border border-white/[0.08] font-mono text-[10px] text-indigo-300">
                      /
                    </kbd>
                    <span>{t("onboarding.quickstart.cheatSkills")}</span>
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <kbd className="px-1.5 py-0.5 rounded bg-white/[0.06] border border-white/[0.08] font-mono text-[10px] text-slate-300">
                      ⌘K
                    </kbd>
                    <span>{t("onboarding.quickstart.cheatFocus")}</span>
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <kbd className="px-1.5 py-0.5 rounded bg-white/[0.06] border border-white/[0.08] font-mono text-[10px] text-slate-300">
                      ⌘M
                    </kbd>
                    <span>{t("onboarding.quickstart.cheatCompact")}</span>
                  </span>
                </div>

                <span className="text-[10.5px] text-slate-500">
                  {t("onboarding.quickstart.reopenHint")}
                </span>
              </div>
            </div>
          )}
        </section>
      );
    }
  );

OnboardingQuickstart.displayName = "OnboardingQuickstart";
