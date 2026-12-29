import React from "react";
import {
  AlertTriangle,
  ArrowUpRight,
  Check,
  FolderGit2,
  FolderInput,
  FolderPlus,
  Loader2,
  PenLine,
  Settings,
  Shield,
  ShieldCheck,
  Sparkles,
} from "lucide-react";
import type {
  Project,
  ProviderBinaryStatus,
  WorkerMode,
} from "../../types";
import type { OnboardingProgress } from "./onboardingState";
import { useI18n } from "../../i18n";

export interface QuickstartPromptTemplate {
  id: string;
  badge: string;
  badgeClass: string;
  icon: React.ReactNode;
  title: string;
  subtitle: string;
  prompt: string;
  requiresProject: boolean;
}

const StepBadge: React.FC<{
  stepNum: 1 | 2 | 3;
  activeStep: number;
  completed: boolean;
  warning?: boolean;
}> = ({ stepNum, activeStep, completed, warning = false }) => {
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
  const isActive = activeStep === stepNum;
  return (
    <span
      className={`w-5 h-5 rounded-full text-[11px] font-semibold tabular-nums flex items-center justify-center shrink-0 border ${
        isActive
          ? "bg-indigo-500/25 text-indigo-200 border-indigo-400/50 shadow-[0_0_12px_rgba(99,102,241,0.3)]"
          : "bg-tint text-slate-400 border-line"
      }`}
    >
      {stepNum}
    </span>
  );
};

interface QuickstartStepsProps {
  projects: Project[];
  primaryProject: Project | null;
  providers: ProviderBinaryStatus[];
  progress: OnboardingProgress;
  busy: boolean;
  pickingFolder: boolean;
  switchingMode: boolean;
  currentMode: WorkerMode;
  detectingCli: boolean;
  anyCliReady: boolean;
  readyCount: number;
  templates: QuickstartPromptTemplate[];
  onFillPrompt: (prompt: string) => void;
  onTriggerSend: (prompt: string) => Promise<void>;
  onPickFolder: () => Promise<void>;
  onSwitchMode: (mode: "auto" | "turbo") => Promise<void>;
  onOpenSettings?: () => void;
}

export const QuickstartSteps: React.FC<QuickstartStepsProps> = ({
  projects,
  primaryProject,
  providers,
  progress,
  busy,
  pickingFolder,
  switchingMode,
  currentMode,
  detectingCli,
  anyCliReady,
  readyCount,
  templates,
  onFillPrompt,
  onTriggerSend,
  onPickFolder,
  onSwitchMode,
  onOpenSettings,
}) => {
  const { t } = useI18n();
  const hasProject = projects.length > 0;
  const isAuto = currentMode === "auto";
  const isTurbo = currentMode === "turbo";

  return (
    <div className="p-3.5 space-y-2.5">
      {/* Step 1: Connect First Project */}
      <div
        className={`rounded-xl p-3 border transition-colors ${
          progress.steps.project.completed
            ? "bg-emerald-500/[0.04] border-emerald-400/20"
            : progress.activeStep === 1
            ? "bg-indigo-500/[0.06] border-indigo-400/30"
            : "bg-tint-subtle border-line-subtle"
        }`}
      >
        <div className="flex items-start justify-between gap-2 flex-wrap">
          <div className="flex items-start gap-2.5 min-w-0">
            <StepBadge
              stepNum={1}
              activeStep={progress.activeStep}
              completed={progress.steps.project.completed}
            />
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
            onClick={() => void onPickFolder()}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line transition-colors cursor-pointer disabled:opacity-45"
          >
            {pickingFolder ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin text-indigo-300" />
            ) : (
              <FolderPlus className="w-3.5 h-3.5 text-indigo-400" />
            )}
            {t("onboarding.quickstart.pickFolderBtn")}
          </button>

          <span className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px] text-slate-400 bg-tint-subtle border border-dashed border-line-strong">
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
            : "bg-tint-subtle border-line-subtle"
        }`}
      >
        <div className="flex items-start justify-between gap-3 flex-wrap">
          <div className="flex items-start gap-2.5 min-w-0 flex-1">
            <StepBadge
              stepNum={2}
              activeStep={progress.activeStep}
              completed={progress.steps.environment.completed}
              warning={!detectingCli && !anyCliReady}
            />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-1.5 flex-wrap">
                <span className="text-[12.5px] font-medium text-slate-100">
                  {t("onboarding.quickstart.step2Title")}
                </span>

                {detectingCli ? (
                  <span className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[10.5px] bg-tint text-slate-400 border border-line">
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
                            : "bg-tint-subtle text-slate-500 border-line-subtle"
                        }`}
                      >
                        <span
                          className={`w-1.5 h-1.5 rounded-full ${
                            p.installed ? "bg-emerald-400" : "bg-slate-600"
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
                    : isTurbo
                    ? t("onboarding.quickstart.modeTurboDesc")
                    : t("onboarding.quickstart.modeOtherDesc", {
                        mode: currentMode,
                      })}
                </p>
              )}
            </div>
          </div>

          <div className="pl-7 sm:pl-0 flex items-center gap-1 p-0.5 rounded-xl bg-field border border-line shrink-0 self-start">
            <button
              type="button"
              disabled={switchingMode}
              onClick={() => void onSwitchMode("auto")}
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
              onClick={() => void onSwitchMode("turbo")}
              className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium transition-colors cursor-pointer disabled:opacity-50 ${
                isTurbo
                  ? "bg-amber-500/20 text-amber-200 border border-amber-400/35"
                  : "text-slate-400 hover:text-slate-200 border border-transparent"
              }`}
            >
              <Shield className="w-3 h-3 text-amber-300" />
              {t("onboarding.quickstart.modeTurboBtn")}
            </button>
          </div>
        </div>
      </div>

      {/* Step 3: Send First Command */}
      <div
        className={`rounded-xl p-3 border transition-colors ${
          progress.steps.firstCommand.completed
            ? "bg-emerald-500/[0.04] border-emerald-400/20"
            : progress.activeStep === 3
            ? "bg-indigo-500/[0.06] border-indigo-400/30"
            : "bg-tint-subtle border-line-subtle"
        }`}
      >
        <div className="flex items-start gap-2.5">
          <StepBadge
            stepNum={3}
            activeStep={progress.activeStep}
            completed={progress.steps.firstCommand.completed}
          />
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
                    ? "bg-tint-subtle border-line-subtle opacity-60"
                    : "bg-card/85 border-line-subtle hover:border-indigo-400/40 hover:bg-elevated"
                }`}
              >
                <button
                  type="button"
                  disabled={locked || busy}
                  onClick={() => void onTriggerSend(tpl.prompt)}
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
                  <div className="px-2.5 pb-2 pt-0.5 flex items-center justify-end border-t border-line-subtle">
                    <button
                      type="button"
                      disabled={busy}
                      onClick={(e) => {
                        e.stopPropagation();
                        onFillPrompt(tpl.prompt);
                      }}
                      title={t("onboarding.quickstart.tplFillTitle")}
                      className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10.5px] text-slate-400 hover:text-indigo-200 hover:bg-tint transition-colors cursor-pointer disabled:opacity-40"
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
            <kbd className="px-1.5 py-0.5 rounded bg-tint border border-line font-mono text-[10px] text-indigo-300">
              @
            </kbd>
            <span>{t("onboarding.quickstart.cheatMention")}</span>
          </span>
          <span className="inline-flex items-center gap-1">
            <kbd className="px-1.5 py-0.5 rounded bg-tint border border-line font-mono text-[10px] text-indigo-300">
              /
            </kbd>
            <span>{t("onboarding.quickstart.cheatSkills")}</span>
          </span>
          <span className="inline-flex items-center gap-1">
            <kbd className="px-1.5 py-0.5 rounded bg-tint border border-line font-mono text-[10px] text-slate-300">
              ⌘K
            </kbd>
            <span>{t("onboarding.quickstart.cheatFocus")}</span>
          </span>
          <span className="inline-flex items-center gap-1">
            <kbd className="px-1.5 py-0.5 rounded bg-tint border border-line font-mono text-[10px] text-slate-300">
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
  );
};
