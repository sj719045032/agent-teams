import React from "react";
import {
  Clock,
  Gauge,
  Globe,
  HelpCircle,
  Layers,
  Monitor,
  Moon,
  Palette,
  RefreshCw,
  ShieldCheck,
  Sun,
} from "lucide-react";
import type {
  AppSettings,
  ProviderBinaryStatus,
  SystemProfile,
} from "../../types";
import { useI18n } from "../../i18n";
import { trackUiAction } from "../../lib/uiActionTracker";
import { useTheme, type ThemePreference } from "../../theme";
import {
  clampOrchestratorHops,
  clampVerifyRetries,
} from "./AutonomySettingsSection";
import { PreferencesToolsSection } from "./PreferencesToolsSection";

interface PreferencesTabProps {
  form: AppSettings;
  providers?: ProviderBinaryStatus[];
  systemProfile?: SystemProfile | null;
  onPatchForm: (updater: (prev: AppSettings) => AppSettings) => void;
  onOpenOnboarding?: () => void;
}

export const PreferencesTab: React.FC<PreferencesTabProps> = ({
  form,
  providers = [],
  systemProfile = null,
  onPatchForm,
  onOpenOnboarding,
}) => {
  const { t, locale, setLocale, locales } = useI18n();
  const { theme, setTheme } = useTheme();

  const minConcurrency = systemProfile?.minConcurrency ?? 1;
  const maxConcurrency = systemProfile?.maxConcurrency ?? 24;
  const recommendedConcurrency =
    systemProfile?.recommendedMaxConcurrentWorkers ?? 6;
  const isConcurrencyAuto = form.maxConcurrentWorkersAuto ?? true;
  const autoSettleStalledTools = form.autoSettleStalledTools ?? true;

  const themeOptions: Array<{
    value: ThemePreference;
    label: string;
    icon: React.ReactNode;
  }> = [
    {
      value: "dark",
      label: t("settings.theme.dark"),
      icon: <Moon className="w-3.5 h-3.5" />,
    },
    {
      value: "light",
      label: t("settings.theme.light"),
      icon: <Sun className="w-3.5 h-3.5" />,
    },
    {
      value: "system",
      label: t("settings.theme.system"),
      icon: <Monitor className="w-3.5 h-3.5" />,
    },
  ];

  const renderGroupHeader = (label: string) => (
    <div className="flex items-center gap-2 px-0.5">
      <h4 className="text-[11.5px] font-semibold tracking-wide uppercase text-slate-400 shrink-0">
        {label}
      </h4>
      <span className="h-px flex-1 bg-line-subtle" />
    </div>
  );

  return (
    <>
      {/* Group 1: Appearance & Language */}
      <section data-testid="preferences-group-appearance" className="space-y-3">
        {renderGroupHeader(t("settings.preferencesGroups.appearance"))}

        {/* Interface & Master Language */}
        <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle flex items-center justify-between gap-4 flex-wrap">
          <div className="flex items-center gap-2.5 min-w-0">
            <Globe className="w-4 h-4 text-sky-400 shrink-0" />
            <div>
              <p className="text-[13px] font-medium text-slate-100">
                {t("settings.language.label")}
              </p>
              <p className="text-[11px] text-slate-500 mt-0.5">
                {t("settings.language.desc")}
              </p>
            </div>
          </div>
          <div className="inline-flex items-center p-0.5 rounded-lg bg-canvas border border-line shrink-0">
            {locales.map((opt) => {
              const active = locale === opt.value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  onClick={() => {
                    setLocale(opt.value);
                    onPatchForm((prev) => ({ ...prev, language: opt.value }));
                  }}
                  className={`px-3 py-1.5 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                    active
                      ? "bg-indigo-500/25 text-indigo-100 border border-indigo-400/35"
                      : "text-slate-400 hover:text-slate-200 border border-transparent"
                  }`}
                >
                  {opt.nativeLabel}
                </button>
              );
            })}
          </div>
        </div>

        {/* Appearance Theme */}
        <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle flex items-center justify-between gap-4 flex-wrap">
          <div className="flex items-center gap-2.5 min-w-0">
            <Palette className="w-4 h-4 text-violet-400 shrink-0" />
            <div>
              <p className="text-[13px] font-medium text-slate-100">
                {t("settings.theme.label")}
              </p>
              <p className="text-[11px] text-slate-500 mt-0.5">
                {t("settings.theme.desc")}
              </p>
            </div>
          </div>
          <div className="inline-flex items-center p-0.5 rounded-lg bg-canvas border border-line shrink-0">
            {themeOptions.map((opt) => {
              const active = theme === opt.value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  onClick={() => setTheme(opt.value)}
                  aria-pressed={active}
                  className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                    active
                      ? "bg-indigo-500/25 text-indigo-100 border border-indigo-400/35"
                      : "text-slate-400 hover:text-slate-200 border border-transparent"
                  }`}
                >
                  {opt.icon}
                  <span>{opt.label}</span>
                </button>
              );
            })}
          </div>
        </div>
      </section>

      {/* Group 2: Runtime & Concurrency */}
      <section data-testid="preferences-group-runtime" className="space-y-3">
        {renderGroupHeader(t("settings.preferencesGroups.runtime"))}

        {/* Concurrency & Timeout */}
        <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle grid grid-cols-1 sm:grid-cols-2 gap-4">
          <div>
            <div className="flex items-center justify-between gap-2 mb-1.5">
              <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200">
                <Layers className="w-3.5 h-3.5 text-emerald-400" />
                {t("settings.concurrency.label")}
              </label>
              {isConcurrencyAuto ? (
                <span className="px-1.5 py-0.5 rounded-md text-[10.5px] font-medium bg-emerald-500/15 text-emerald-300 border border-emerald-500/30">
                  {t("settings.concurrency.autoBadge")}
                </span>
              ) : (
                <button
                  type="button"
                  onClick={() =>
                    onPatchForm((prev) => ({
                      ...prev,
                      maxConcurrentWorkersAuto: true,
                      maxConcurrentWorkers: recommendedConcurrency,
                    }))
                  }
                  className="px-1.5 py-0.5 rounded-md text-[10.5px] font-medium text-emerald-300 hover:text-emerald-200 bg-emerald-500/10 hover:bg-emerald-500/20 border border-emerald-500/25 cursor-pointer transition-colors"
                >
                  {t("settings.concurrency.resetAuto", {
                    recommended: recommendedConcurrency,
                  })}
                </button>
              )}
            </div>
            <input
              type="number"
              min={minConcurrency}
              max={maxConcurrency}
              value={
                isConcurrencyAuto
                  ? recommendedConcurrency
                  : form.maxConcurrentWorkers ?? recommendedConcurrency
              }
              onChange={(e) => {
                const parsed = Math.round(
                  Number(e.target.value) || recommendedConcurrency
                );
                const clamped = Math.min(
                  maxConcurrency,
                  Math.max(minConcurrency, parsed)
                );
                onPatchForm((prev) => ({
                  ...prev,
                  maxConcurrentWorkersAuto: false,
                  maxConcurrentWorkers: clamped,
                }));
              }}
              className="w-full h-9 bg-field text-slate-100 text-[13px] px-3 rounded-xl border border-line focus:outline-none focus:border-emerald-500/60"
            />
            <p className="text-[11px] text-slate-500 mt-1.5">
              {systemProfile &&
              systemProfile.logicalCpus > 0 &&
              systemProfile.totalMemoryGb > 0
                ? t("settings.concurrency.hardwareHint", {
                    cpus: systemProfile.logicalCpus,
                    memGb: systemProfile.totalMemoryGb,
                    recommended: recommendedConcurrency,
                  })
                : t("settings.concurrency.hint")}
            </p>
          </div>

          <div>
            <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200 mb-1.5">
              <Clock className="w-3.5 h-3.5 text-amber-400" />
              {t("settings.stallTimeout.label")}
            </label>
            <input
              type="number"
              min={1}
              max={120}
              value={form.stallTimeoutMinutes}
              onChange={(e) =>
                onPatchForm((prev) => ({
                  ...prev,
                  stallTimeoutMinutes: Math.max(1, Number(e.target.value) || 8),
                }))
              }
              className="w-full h-9 bg-field text-slate-100 text-[13px] px-3 rounded-xl border border-line focus:outline-none focus:border-indigo-500/60"
            />
          </div>
        </div>

        {/* Auto-Settle Stalled Background Tools Toggle */}
        <button
          type="button"
          role="switch"
          aria-checked={autoSettleStalledTools}
          onClick={() =>
            onPatchForm((prev) => ({
              ...prev,
              autoSettleStalledTools: !(prev.autoSettleStalledTools ?? true),
            }))
          }
          className="w-full text-left flex items-center justify-between gap-4 p-4 rounded-xl bg-tint-subtle hover:bg-tint border border-line-subtle transition-colors cursor-pointer"
        >
          <div className="flex items-center gap-2.5 min-w-0">
            <ShieldCheck className="w-4 h-4 text-emerald-400 shrink-0" />
            <div>
              <p className="text-[13px] font-medium text-slate-100">
                {t("autonomy.autoSettleStalledLabel")}
              </p>
              <p className="text-[11px] text-slate-500 mt-0.5 leading-relaxed">
                {t("autonomy.autoSettleStalledDesc")}
              </p>
            </div>
          </div>
          <span
            className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors ${
              autoSettleStalledTools ? "bg-emerald-500" : "bg-tint-strong"
            }`}
          >
            <span
              className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white transition-transform ${
                autoSettleStalledTools
                  ? "translate-x-[18px]"
                  : "translate-x-[3px]"
              }`}
            />
          </span>
        </button>
      </section>

      {/* Group 3: Orchestration Safety Limits */}
      <section
        data-testid="preferences-group-orchestration"
        className="space-y-3"
      >
        {renderGroupHeader(t("settings.preferencesGroups.orchestration"))}

        <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle grid grid-cols-1 sm:grid-cols-2 gap-4">
          <div>
            <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200 mb-1.5">
              <RefreshCw className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
              <span>{t("autonomy.maxVerifyRetriesLabel")}</span>
            </label>
            <input
              type="number"
              min={0}
              max={5}
              aria-label={t("autonomy.maxVerifyRetriesLabel")}
              value={clampVerifyRetries(form.maxAutoVerifyRetries ?? 2)}
              onChange={(e) =>
                onPatchForm((prev) => ({
                  ...prev,
                  maxAutoVerifyRetries: clampVerifyRetries(
                    Number(e.target.value)
                  ),
                }))
              }
              className="w-full h-9 bg-field text-slate-100 text-[13px] px-3 rounded-xl border border-line focus:outline-none focus:border-emerald-500/60"
            />
            <p className="text-[11px] text-slate-500 mt-1.5 leading-relaxed">
              {t("autonomy.maxVerifyRetriesHint")}
            </p>
          </div>

          <div>
            <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200 mb-1.5">
              <Gauge className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
              <span>{t("autonomy.maxOrchestratorHopsLabel")}</span>
            </label>
            <input
              type="number"
              min={1}
              max={12}
              aria-label={t("autonomy.maxOrchestratorHopsLabel")}
              value={clampOrchestratorHops(form.maxAutoOrchestratorHops ?? 5)}
              onChange={(e) =>
                onPatchForm((prev) => ({
                  ...prev,
                  maxAutoOrchestratorHops: clampOrchestratorHops(
                    Number(e.target.value)
                  ),
                }))
              }
              className="w-full h-9 bg-field text-slate-100 text-[13px] px-3 rounded-xl border border-line focus:outline-none focus:border-indigo-500/60"
            />
            <p className="text-[11px] text-slate-500 mt-1.5 leading-relaxed">
              {t("autonomy.maxOrchestratorHopsHint")}
            </p>
          </div>
        </div>
      </section>

      {/* Group 4: Local Tools & Notifications */}
      <PreferencesToolsSection
        form={form}
        providers={providers}
        onPatchForm={onPatchForm}
        renderGroupHeader={renderGroupHeader}
      />

      {/* Quickstart Guide Replay */}
      {onOpenOnboarding && (
        <section className="space-y-3">
          <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle flex items-center justify-between gap-4 flex-wrap">
            <div className="flex items-center gap-2.5 min-w-0">
              <HelpCircle className="w-4 h-4 text-indigo-400 shrink-0" />
              <div>
                <p className="text-[13px] font-medium text-slate-100">
                  {t("settings.onboarding.replayLabel")}
                </p>
                <p className="text-[11px] text-slate-500 mt-0.5">
                  {t("settings.onboarding.replayDesc")}
                </p>
              </div>
            </div>
            <button
              type="button"
              data-testid="preferences-replay-onboarding-btn"
              onClick={() => {
                trackUiAction("settings.replay_onboarding", "settings");
                onOpenOnboarding();
              }}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 cursor-pointer shrink-0 transition-colors"
            >
              <HelpCircle className="w-3.5 h-3.5" />
              <span>{t("settings.onboarding.replayBtn")}</span>
            </button>
          </div>
        </section>
      )}
    </>
  );
};
