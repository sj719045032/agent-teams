import React, { useMemo, useState } from "react";
import {
  Bell,
  Clock,
  Code2,
  Cpu,
  Gauge,
  Globe,
  Layers,
  Monitor,
  Moon,
  Palette,
  RefreshCw,
  RotateCw,
  ShieldCheck,
  Sun,
  Terminal,
} from "lucide-react";
import type {
  AppSettings,
  ProviderBinaryStatus,
  SystemProfile,
} from "../../types";
import { api } from "../../lib/api";
import { appStoreActions } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { useTheme, type ThemePreference } from "../../theme";
import {
  BUILTIN_PROVIDERS,
  normalizeProviderId,
  resolveProviderStatuses,
} from "../../providers";
import {
  clampOrchestratorHops,
  clampVerifyRetries,
} from "./AutonomySettingsSection";
import {
  TERMINAL_PRESETS,
  getProviderPathInputValue,
  isTerminalPresetActive,
  patchProviderPath,
} from "./preferencesHelpers";

interface PreferencesTabProps {
  form: AppSettings;
  providers?: ProviderBinaryStatus[];
  systemProfile?: SystemProfile | null;
  onPatchForm: (updater: (prev: AppSettings) => AppSettings) => void;
}

const PROVIDER_PLACEHOLDER_KEY = {
  agy: "settings.provider.agy.pathPlaceholder",
  codex: "settings.provider.codex.pathPlaceholder",
  claude: "settings.provider.claude.pathPlaceholder",
} as const;

export const PreferencesTab: React.FC<PreferencesTabProps> = ({
  form,
  providers = [],
  systemProfile = null,
  onPatchForm,
}) => {
  const { t, locale, setLocale, locales } = useI18n();
  const { theme, setTheme } = useTheme();
  const [testingNotif, setTestingNotif] = useState(false);

  const minConcurrency = systemProfile?.minConcurrency ?? 1;
  const maxConcurrency = systemProfile?.maxConcurrency ?? 24;
  const recommendedConcurrency =
    systemProfile?.recommendedMaxConcurrentWorkers ?? 6;
  const isConcurrencyAuto = form.maxConcurrentWorkersAuto ?? true;

  const activeMasterProvider = normalizeProviderId(form.masterProvider);
  const activeWorkerProvider = normalizeProviderId(form.defaultWorkerProvider);

  const providerStatusById = useMemo(() => {
    const map = new Map<string, ProviderBinaryStatus>();
    for (const status of resolveProviderStatuses(providers)) {
      map.set(normalizeProviderId(status.providerId), status);
    }
    return map;
  }, [providers]);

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

  const handleTestNotification = async () => {
    if (testingNotif) return;
    setTestingNotif(true);
    try {
      await api.sendTestNotification();
      appStoreActions.pushToast({
        type: "success",
        text: t("settings.notifications.testSentToast"),
      });
    } catch (err) {
      appStoreActions.pushToast({
        type: "error",
        text: t("settings.notifications.testFailedToast", {
          error: String(err),
        }),
      });
    } finally {
      setTestingNotif(false);
    }
  };

  const terminalValue = form.terminalCommand ?? "Terminal";
  const autoSettleStalledTools = form.autoSettleStalledTools ?? true;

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
      <section
        data-testid="preferences-group-appearance"
        className="space-y-3"
      >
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
                  : (form.maxConcurrentWorkers ?? recommendedConcurrency)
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
      <section data-testid="preferences-group-tools" className="space-y-3">
        {renderGroupHeader(t("settings.preferencesGroups.tools"))}

        {/* External IDE & Default External Terminal */}
        <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle grid grid-cols-1 sm:grid-cols-2 gap-4">
          <div>
            <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200 mb-1.5">
              <Code2 className="w-3.5 h-3.5 text-sky-400" />
              {t("settings.ide.label")}
            </label>
            <input
              type="text"
              value={form.ideCommand}
              onChange={(e) =>
                onPatchForm((prev) => ({ ...prev, ideCommand: e.target.value }))
              }
              placeholder={t("settings.ide.placeholder")}
              className="w-full h-9 bg-field text-slate-100 text-[12.5px] font-mono px-3 rounded-xl border border-line focus:outline-none focus:border-indigo-500/60"
            />
            <p className="text-[11px] text-slate-500 mt-1.5">
              {t("settings.ide.hint")}
            </p>
          </div>

          <div>
            <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200 mb-1.5">
              <Terminal className="w-3.5 h-3.5 text-emerald-400" />
              {t("settings.terminal.label")}
            </label>
            <input
              type="text"
              value={terminalValue}
              onChange={(e) =>
                onPatchForm((prev) => ({
                  ...prev,
                  terminalCommand: e.target.value,
                }))
              }
              placeholder={t("settings.terminal.placeholder")}
              className="w-full h-9 bg-field text-slate-100 text-[12.5px] font-mono px-3 rounded-xl border border-line focus:outline-none focus:border-emerald-500/60"
            />
            <div className="flex items-center flex-wrap gap-1.5 mt-2">
              {TERMINAL_PRESETS.map((preset) => {
                const active = isTerminalPresetActive(terminalValue, preset);
                return (
                  <button
                    key={preset.id}
                    type="button"
                    aria-pressed={active}
                    onClick={() =>
                      onPatchForm((prev) => ({
                        ...prev,
                        terminalCommand: preset.value,
                      }))
                    }
                    className={`px-2 py-0.5 rounded-md text-[10.5px] font-mono transition-colors cursor-pointer border ${
                      active
                        ? "bg-emerald-500/20 text-emerald-200 border-emerald-400/40"
                        : "bg-canvas text-slate-400 border-line-subtle hover:text-slate-200 hover:border-line"
                    }`}
                  >
                    {preset.label}
                  </button>
                );
              })}
            </div>
            <p className="text-[11px] text-slate-500 mt-1.5">
              {t("settings.terminal.hint")}
            </p>
          </div>
        </div>

        {/* Multi-Engine CLI Binary Paths (Optional Overrides) */}
        <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle space-y-3">
          <div>
            <div className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200">
              <Cpu className="w-3.5 h-3.5 text-violet-400" />
              <span>{t("settings.cliPaths.sectionTitle")}</span>
            </div>
            <p className="text-[11px] text-slate-500 mt-0.5 leading-relaxed">
              {t("settings.cliPaths.sectionDesc")}
            </p>
          </div>

          <div className="grid grid-cols-1 gap-2.5">
            {BUILTIN_PROVIDERS.map((provider) => {
              const status = providerStatusById.get(provider.id);
              const isMaster = activeMasterProvider === provider.id;
              const isWorker = activeWorkerProvider === provider.id;
              const inputValue = getProviderPathInputValue(form, provider.id);
              const fallbackPlaceholderKey =
                PROVIDER_PLACEHOLDER_KEY[
                  provider.id as keyof typeof PROVIDER_PLACEHOLDER_KEY
                ];
              const placeholder = status?.resolvedPath
                ? t("settings.cliPaths.autoDetectedPlaceholder", {
                    path: status.resolvedPath,
                  })
                : fallbackPlaceholderKey
                  ? t(fallbackPlaceholderKey)
                  : t("settings.cliPaths.notDetectedHint");

              return (
                <div
                  key={provider.id}
                  className="grid grid-cols-1 sm:grid-cols-[175px_1fr] items-center gap-2"
                >
                  <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                    <span
                      className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                        status?.installed ? "bg-emerald-400" : "bg-slate-600"
                      }`}
                    />
                    <span className="text-[12px] font-medium text-slate-200 truncate">
                      {provider.shortName}
                    </span>
                    <span className="text-[10.5px] font-mono text-slate-500">
                      {provider.id}
                    </span>
                    {isMaster && (
                      <span className="px-1.5 py-0.2 rounded bg-indigo-500/20 text-indigo-200 text-[9.5px] font-medium">
                        {t("settings.provider.masterBadge")}
                      </span>
                    )}
                    {isWorker && (
                      <span className="px-1.5 py-0.2 rounded bg-emerald-500/18 text-emerald-200 text-[9.5px] font-medium">
                        {t("settings.provider.workerBadge")}
                      </span>
                    )}
                  </div>

                  <input
                    type="text"
                    aria-label={`${provider.shortName} (${provider.id})`}
                    value={inputValue}
                    onChange={(e) =>
                      onPatchForm((prev) =>
                        patchProviderPath(prev, provider.id, e.target.value)
                      )
                    }
                    placeholder={placeholder}
                    className="w-full h-8.5 bg-field text-slate-100 text-[12px] font-mono px-3 rounded-xl border border-line focus:outline-none focus:border-indigo-500/60"
                  />
                </div>
              );
            })}
          </div>
        </div>

        {/* Auto-Resume Interrupted Work Toggle Switch */}
        <button
          type="button"
          role="switch"
          aria-checked={Boolean(form.autoResumeInterrupted)}
          onClick={() =>
            onPatchForm((prev) => ({
              ...prev,
              autoResumeInterrupted: !prev.autoResumeInterrupted,
            }))
          }
          className="w-full text-left flex items-center justify-between gap-4 p-4 rounded-xl bg-tint-subtle hover:bg-tint border border-line-subtle transition-colors cursor-pointer"
        >
          <div className="flex items-center gap-2.5 min-w-0">
            <RotateCw className="w-4 h-4 text-emerald-400 shrink-0" />
            <div>
              <p className="text-[13px] font-medium text-slate-100">
                {t("settings.autoResume.label")}
              </p>
              <p className="text-[11px] text-slate-500 mt-0.5 leading-relaxed">
                {t("settings.autoResume.desc")}
              </p>
            </div>
          </div>
          <span
            className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors ${
              form.autoResumeInterrupted ? "bg-emerald-500" : "bg-tint-strong"
            }`}
          >
            <span
              className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white transition-transform ${
                form.autoResumeInterrupted
                  ? "translate-x-[18px]"
                  : "translate-x-[3px]"
              }`}
            />
          </span>
        </button>

        {/* Native Notifications Row + Test Button */}
        <div className="flex items-center justify-between gap-4 p-4 rounded-xl bg-tint-subtle border border-line-subtle">
          <div className="flex items-center gap-2.5 min-w-0 flex-1">
            <Bell className="w-4 h-4 text-indigo-400 shrink-0" />
            <div className="min-w-0">
              <p className="text-[13px] font-medium text-slate-100">
                {t("settings.notifications.label")}
              </p>
              <p className="text-[11px] text-slate-500 mt-0.5 leading-relaxed">
                {t("settings.notifications.desc")}
              </p>
            </div>
          </div>
          <div className="flex items-center gap-3 shrink-0">
            <button
              type="button"
              disabled={testingNotif}
              onClick={() => void handleTestNotification()}
              className="px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line disabled:opacity-45 transition-colors cursor-pointer"
            >
              {t("settings.notifications.testBtn")}
            </button>
            <button
              type="button"
              role="switch"
              aria-label={t("settings.notifications.label")}
              aria-checked={form.notificationsEnabled}
              onClick={() =>
                onPatchForm((prev) => ({
                  ...prev,
                  notificationsEnabled: !prev.notificationsEnabled,
                }))
              }
              className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors cursor-pointer ${
                form.notificationsEnabled ? "bg-indigo-500" : "bg-tint-strong"
              }`}
            >
              <span
                className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white transition-transform ${
                  form.notificationsEnabled
                    ? "translate-x-[18px]"
                    : "translate-x-[3px]"
                }`}
              />
            </button>
          </div>
        </div>
      </section>
    </>
  );
};
