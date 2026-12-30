import React, { useCallback, useEffect, useRef, useState } from "react";
import { Activity, Cpu, Settings, SlidersHorizontal, Sparkles, X } from "lucide-react";
import type {
  AppSettings,
  DiagnosticExportResult,
  ModelInfo,
  ProviderBinaryStatus,
  SystemProfile,
  TelemetrySummary,
} from "../types";
import { api } from "../lib/api";
import {
  AppUpdateStatus,
  isTauriRuntime,
  isUpdateActionable,
  useAppUpdater,
} from "../lib/appUpdater";
import { frontendTelemetry } from "../lib/frontendTelemetry";
import { useFrontendTelemetrySelector } from "../hooks/useFrontendObservability";
import { trackUiAction } from "../lib/uiActionTracker";
import { useI18n } from "../i18n";
import { normalizeProviderId, useProviderModels } from "../providers";
import { EnginesModelsTab } from "./settings/EnginesModelsTab";
import { PreferencesTab } from "./settings/PreferencesTab";
import { SkillsTab } from "./settings/SkillsTab";
import { DiagnosticsTab } from "./settings/DiagnosticsTab";
import {
  TelemetryTimeWindow,
  computeSinceMs,
} from "./settings/diagnostics/telemetryFormatters";

interface SettingsModalProps {
  settings: AppSettings;
  models: ModelInfo[];
  providers?: ProviderBinaryStatus[];
  logFile?: string;
  onRefreshModels: () => Promise<void>;
  onRefreshProviders?: () => Promise<void>;
  onClose: () => void;
  onSaved: (s: AppSettings) => void;
  onResetMaster: () => Promise<void>;
  onOpenOnboarding?: () => void;
  onToast?: (type: "info" | "success" | "error", text: string) => void;
}

type SettingsTab = "engines" | "preferences" | "skills" | "diagnostics";

const MODE_SHORT_LABEL_KEY = {
  turbo: "settings.workerMode.turboShort",
  auto: "settings.workerMode.autoShort",
} as const;

export const SettingsModal: React.FC<SettingsModalProps> = ({
  settings,
  models,
  providers = [],
  logFile,
  onRefreshModels,
  onRefreshProviders,
  onClose,
  onSaved,
  onResetMaster,
  onOpenOnboarding,
  onToast,
}) => {
  const { t } = useI18n();
  const updater = useAppUpdater();
  const hasFrontendErrorAttention = useFrontendTelemetrySelector(
    (s) => s.errorCount > 0
  );
  const hasUpdateAttention =
    isUpdateActionable(updater.status) ||
    updater.status === AppUpdateStatus.Error;
  const [activeTab, setActiveTab] = useState<SettingsTab>("engines");
  const [form, setForm] = useState<AppSettings>({
    ...settings,
    terminalCommand: settings.terminalCommand || "Terminal",
    maxConcurrentWorkers: settings.maxConcurrentWorkers ?? 6,
    maxConcurrentWorkersAuto: settings.maxConcurrentWorkersAuto ?? true,
  });
  const [saving, setSaving] = useState(false);
  const [refreshingModels, setRefreshingModels] = useState(false);
  const [refreshingProviders, setRefreshingProviders] = useState(false);
  const [telemetry, setTelemetry] = useState<TelemetrySummary | null>(null);
  const [telemetryLoading, setTelemetryLoading] = useState(false);
  const [telemetryError, setTelemetryError] = useState<string | null>(null);
  const [telemetryWindow, setTelemetryWindow] = useState<TelemetryTimeWindow>(
    TelemetryTimeWindow.All
  );
  const [systemProfile, setSystemProfile] = useState<SystemProfile | null>(null);
  const [exportingDiag, setExportingDiag] = useState(false);
  const [lastExportResult, setLastExportResult] =
    useState<DiagnosticExportResult | null>(null);
  const telemetryReqSeqRef = useRef(0);

  useEffect(() => {
    setForm({
      ...settings,
      terminalCommand: settings.terminalCommand || "Terminal",
      maxConcurrentWorkers: settings.maxConcurrentWorkers ?? 6,
      maxConcurrentWorkersAuto: settings.maxConcurrentWorkersAuto ?? true,
    });
  }, [settings]);

  const activeMasterProvider = normalizeProviderId(form.masterProvider);
  const activeWorkerProvider = normalizeProviderId(form.defaultWorkerProvider);
  const { models: masterModels, refresh: refreshMasterModels } =
    useProviderModels(activeMasterProvider, models);
  const { models: workerModels, refresh: refreshWorkerModels } =
    useProviderModels(activeWorkerProvider, models);

  const fetchTelemetry = useCallback(async (win: TelemetryTimeWindow) => {
    const reqId = ++telemetryReqSeqRef.current;
    setTelemetryLoading(true);
    setTelemetryError(null);
    frontendTelemetry.flush();
    try {
      const summary = await api.getTelemetrySummary(computeSinceMs(win));
      if (reqId === telemetryReqSeqRef.current) {
        setTelemetry(summary);
      }
    } catch (err) {
      if (reqId === telemetryReqSeqRef.current && isTauriRuntime()) {
        setTelemetryError(String(err));
      }
    } finally {
      if (reqId === telemetryReqSeqRef.current) {
        setTelemetryLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    void fetchTelemetry(telemetryWindow);
    return () => {
      telemetryReqSeqRef.current += 1;
    };
  }, [fetchTelemetry, telemetryWindow]);

  useEffect(() => {
    let active = true;
    api
      .getSystemProfile()
      .then((profile) => {
        if (active) setSystemProfile(profile);
      })
      .catch(() => {
        // Ignore in browser preview or unavailable runtime
      });
    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const handleRefreshProviders = onRefreshProviders
    ? async () => {
        setRefreshingProviders(true);
        try {
          await onRefreshProviders();
        } finally {
          setRefreshingProviders(false);
        }
      }
    : undefined;

  const handleRefreshAllModels = async () => {
    setRefreshingModels(true);
    try {
      await onRefreshModels();
      const tasks: Promise<unknown>[] = [];
      if (activeMasterProvider !== "agy") {
        tasks.push(refreshMasterModels());
      }
      if (
        activeWorkerProvider !== "agy" &&
        activeWorkerProvider !== activeMasterProvider
      ) {
        tasks.push(refreshWorkerModels());
      }
      if (tasks.length > 0) {
        await Promise.all(tasks);
      }
    } finally {
      setRefreshingModels(false);
    }
  };

  const handleExportDiagnostics = async () => {
    setExportingDiag(true);
    try {
      const res = await api.exportDiagnostics();
      setLastExportResult(res);
      onToast?.(
        "success",
        t("settings.diagnostics.exportSuccess", { path: res.markdownPath })
      );
    } catch (err) {
      onToast?.(
        "error",
        t("settings.diagnostics.exportFailed", { error: String(err) })
      );
    } finally {
      setExportingDiag(false);
    }
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    try {
      const updated = await api.saveSettings(form);
      onSaved(updated);
      onClose();
    } finally {
      setSaving(false);
    }
  };

  const modeKey =
    MODE_SHORT_LABEL_KEY[
      form.defaultWorkerMode as keyof typeof MODE_SHORT_LABEL_KEY
    ];
  const activeModeLabel = modeKey ? t(modeKey) : form.defaultWorkerMode;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-sm p-4"
      onClick={onClose}
    >
      <form
        onSubmit={handleSave}
        onClick={(e) => e.stopPropagation()}
        className="w-[94vw] max-w-[740px] max-h-[84vh] rounded-2xl bg-card border border-line shadow-[0_24px_70px_rgba(0,0,0,0.7)] overflow-hidden flex flex-col"
      >
        {/* Fixed Top Header */}
        <div className="px-6 py-4 border-b border-line-subtle flex items-center justify-between gap-4 shrink-0 bg-card-header">
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <Settings className="w-4 h-4 text-indigo-400 shrink-0" />
              <h3 className="text-[15px] font-semibold text-slate-100">
                {t("settings.title")}
              </h3>
              <span className="px-1.5 py-0.5 rounded-md bg-tint border border-line font-mono text-[10.5px] text-slate-300">
                v{updater.currentVersion}
              </span>
            </div>
            <p className="text-[11.5px] text-slate-400 mt-0.5 truncate">
              {t("settings.syncBanner")}
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="p-1.5 rounded-lg text-slate-400 hover:text-slate-100 hover:bg-tint-strong cursor-pointer shrink-0 transition-colors"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Fixed Tab Bar */}
        <div className="px-6 pt-3 pb-2.5 border-b border-line-subtle shrink-0 bg-card">
          <div className="inline-flex items-center gap-1 p-1 rounded-xl bg-canvas border border-line-subtle">
            {(
              [
                {
                  id: "engines" as const,
                  label: t("settings.tabs.engines"),
                  icon: Cpu,
                },
                {
                  id: "preferences" as const,
                  label: t("settings.tabs.preferences"),
                  icon: SlidersHorizontal,
                },
                {
                  id: "skills" as const,
                  label: t("settings.tabs.skills"),
                  icon: Sparkles,
                },
                {
                  id: "diagnostics" as const,
                  label: t("settings.tabs.diagnostics"),
                  icon: Activity,
                },
              ] as const
            ).map((tab) => {
              const Icon = tab.icon;
              const active = activeTab === tab.id;
              return (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => {
                    trackUiAction(`settings.tab.${tab.id}`, "settings");
                    setActiveTab(tab.id);
                  }}
                  className={`inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-lg text-[12px] font-medium transition-colors cursor-pointer ${
                    active
                      ? "bg-indigo-500/20 text-indigo-100 border border-indigo-400/30 shadow-sm"
                      : "text-slate-400 hover:text-slate-200 border border-transparent"
                  }`}
                >
                  <Icon className="w-3.5 h-3.5" />
                  <span>{tab.label}</span>
                  {tab.id === "diagnostics" &&
                    (hasUpdateAttention || hasFrontendErrorAttention) && (
                      <span
                        className={`w-1.5 h-1.5 rounded-full ${
                          hasFrontendErrorAttention
                            ? "bg-amber-400"
                            : updater.status === AppUpdateStatus.Error
                            ? "bg-rose-400"
                            : updater.status === AppUpdateStatus.Ready
                            ? "bg-emerald-400"
                            : "bg-indigo-400"
                        }`}
                      />
                    )}
                </button>
              );
            })}
          </div>
        </div>

        {/* Scrollable Tab Body */}
        <div className="flex-1 overflow-y-auto px-6 py-5 space-y-5">
          {activeTab === "engines" && (
            <EnginesModelsTab
              form={form}
              providers={providers}
              masterModels={masterModels}
              workerModels={workerModels}
              refreshingProviders={refreshingProviders}
              refreshingModels={refreshingModels}
              onPatchForm={setForm}
              onRefreshProviders={handleRefreshProviders}
              onRefreshModels={handleRefreshAllModels}
            />
          )}

          {activeTab === "preferences" && (
            <PreferencesTab
              form={form}
              providers={providers}
              systemProfile={systemProfile}
              onPatchForm={setForm}
              onOpenOnboarding={onOpenOnboarding}
            />
          )}

          {activeTab === "skills" && <SkillsTab />}

          {activeTab === "diagnostics" && (
            <DiagnosticsTab
              telemetry={telemetry}
              telemetryLoading={telemetryLoading}
              telemetryError={telemetryError}
              telemetryWindow={telemetryWindow}
              exportingDiag={exportingDiag}
              lastExportResult={lastExportResult}
              logFile={logFile}
              onChangeTelemetryWindow={setTelemetryWindow}
              onRefreshTelemetry={() => {
                void fetchTelemetry(telemetryWindow);
              }}
              onExportDiagnostics={handleExportDiagnostics}
              onResetMaster={async () => {
                await onResetMaster();
                onClose();
              }}
            />
          )}
        </div>

        {/* Fixed Sticky Footer */}
        <div className="px-6 py-3.5 border-t border-line-subtle bg-card-header flex items-center justify-between gap-4 shrink-0">
          <div className="text-[11.5px] text-slate-400 font-mono truncate">
            {t("settings.footerSummary", {
              masterProvider: activeMasterProvider,
              workerProvider: activeWorkerProvider,
              mode: activeModeLabel,
            })}
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={onClose}
              className="px-4 py-2 rounded-xl text-[12.5px] text-slate-300 hover:bg-tint cursor-pointer transition-colors"
            >
              {t("common.actions.cancel")}
            </button>
            <button
              type="submit"
              disabled={saving}
              className="px-5 py-2 rounded-xl text-[12.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 cursor-pointer shadow-sm transition-colors"
            >
              {saving ? t("common.actions.saving") : t("common.actions.save")}
            </button>
          </div>
        </div>
      </form>
    </div>
  );
};
