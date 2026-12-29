import React, { useMemo, useState } from "react";
import {
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Compass,
  LayoutList,
  Search,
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
import {
  QuickstartSteps,
  type QuickstartPromptTemplate,
} from "./QuickstartSteps";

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

      const primaryProject = projects[0] ?? null;
      const currentMode: WorkerMode = settings.defaultWorkerMode || "auto";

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

      const templates = useMemo<QuickstartPromptTemplate[]>(() => {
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

      const handleSwitchMode = async (mode: "auto" | "turbo") => {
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

      return (
        <section
          aria-label={t("onboarding.quickstart.ariaLabel")}
          className={`rounded-2xl border border-indigo-400/22 bg-gradient-to-b from-elevated/92 via-card/92 to-panel/95 backdrop-blur-md shadow-[0_14px_44px_rgba(0,0,0,0.45),inset_0_1px_0_rgba(255,255,255,0.05)] overflow-hidden transition-all ${className}`}
        >
          {/* Header Bar */}
          <div className="px-4 py-3 flex items-center justify-between gap-3 flex-wrap border-b border-line-subtle bg-tint-subtle">
            <div className="flex items-center gap-2.5 min-w-0">
              <div className="w-8 h-8 rounded-xl bg-gradient-to-br from-indigo-500 via-violet-500 to-sky-400 flex items-center justify-center shadow-[0_0_20px_rgba(99,102,241,0.38)] shrink-0">
                <Sparkles className="w-4 h-4 text-white" />
              </div>

              <div className="min-w-0">
                <div className="flex items-center gap-2 flex-wrap">
                  <h2 className="text-[13.5px] font-semibold text-slate-100 tracking-tight">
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
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-100 hover:bg-tint transition-colors cursor-pointer"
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
                className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-100 hover:bg-tint transition-colors cursor-pointer"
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
          <div className="h-[2.5px] w-full bg-tint overflow-hidden">
            <div
              className={`h-full transition-all duration-500 ease-out ${
                progress.allCompleted
                  ? "bg-gradient-to-r from-emerald-400 to-teal-300"
                  : "bg-gradient-to-r from-indigo-500 via-violet-500 to-sky-400"
              }`}
              style={{ width: `${Math.max(progress.percent, 6)}%` }}
            />
          </div>

          {!collapsed && (
            <QuickstartSteps
              projects={projects}
              primaryProject={primaryProject}
              providers={providers}
              progress={progress}
              busy={busy}
              pickingFolder={pickingFolder}
              switchingMode={switchingMode}
              currentMode={currentMode}
              detectingCli={detectingCli}
              anyCliReady={anyCliReady}
              readyCount={readyCount}
              templates={templates}
              onFillPrompt={onFillPrompt}
              onTriggerSend={handleTriggerSend}
              onPickFolder={handlePick}
              onSwitchMode={handleSwitchMode}
              onOpenSettings={onOpenSettings}
            />
          )}
        </section>
      );
    }
  );

OnboardingQuickstart.displayName = "OnboardingQuickstart";
