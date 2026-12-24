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
  Globe,
  CheckCircle2,
  XCircle,
  Layers,
  Activity,
  Download,
} from "lucide-react";
import type {
  AppSettings,
  ModelInfo,
  ProviderBinaryStatus,
  TelemetrySummary,
} from "../types";
import { api } from "../lib/api";
import { useI18n } from "../i18n";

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
  onToast?: (type: "info" | "success" | "error", text: string) => void;
}

const PROVIDER_FALLBACK_IDS = ["agy", "codex", "claude"] as const;

function formatDurationCompact(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0s";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(1)}s`;
  const mins = Math.floor(secs / 60);
  const rem = Math.round(secs % 60);
  return `${mins}m ${rem}s`;
}

function formatTokensCompact(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return "0";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(2)}M`;
  if (tokens >= 1_000) return `${(tokens / 1_000).toFixed(1)}K`;
  return String(Math.round(tokens));
}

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
  onToast,
}) => {
  const { t, locale, setLocale, locales } = useI18n();
  const [form, setForm] = useState<AppSettings>({
    ...settings,
    maxConcurrentWorkers: settings.maxConcurrentWorkers ?? 4,
  });
  const [saving, setSaving] = useState(false);
  const [refreshingModels, setRefreshingModels] = useState(false);
  const [refreshingProviders, setRefreshingProviders] = useState(false);
  const [workerModels, setWorkerModels] = useState<ModelInfo[]>(models);
  const [telemetry, setTelemetry] = useState<TelemetrySummary | null>(null);
  const [exportingDiag, setExportingDiag] = useState(false);
  const [lastExportPath, setLastExportPath] = useState<string | null>(null);

  useEffect(() => {
    setForm({
      ...settings,
      maxConcurrentWorkers: settings.maxConcurrentWorkers ?? 4,
    });
  }, [settings]);

  const activeWorkerProvider = form.defaultWorkerProvider || "agy";

  useEffect(() => {
    let cancelled = false;
    if (activeWorkerProvider === "agy") {
      setWorkerModels(models);
      return;
    }
    api
      .listAvailableModels(false, activeWorkerProvider)
      .then((list) => {
        if (!cancelled) setWorkerModels(list);
      })
      .catch(() => {
        if (!cancelled) setWorkerModels([]);
      });
    return () => {
      cancelled = true;
    };
  }, [activeWorkerProvider, models]);

  useEffect(() => {
    let active = true;
    api
      .getTelemetrySummary()
      .then((summary) => {
        if (active) setTelemetry(summary);
      })
      .catch(() => {
        // Ignore in browser preview or unavailable runtime
      });
    return () => {
      active = false;
    };
  }, []);

  const handleExportDiagnostics = async () => {
    setExportingDiag(true);
    try {
      const res = await api.exportDiagnostics();
      setLastExportPath(res.markdownPath);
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
            <h3 className="text-[14.5px] font-semibold text-white">
              {t("settings.title")}
            </h3>
          </div>
          <button
            onClick={onClose}
            className="p-1 rounded-lg text-slate-400 hover:text-white hover:bg-white/[0.08] cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <form onSubmit={handleSave} className="p-5 space-y-4 overflow-y-auto">
          <div className="px-3 py-2 rounded-xl bg-indigo-500/[0.08] border border-indigo-400/20 text-[11.5px] text-indigo-200/90 leading-relaxed">
            {t("settings.syncBanner")}
          </div>

          {/* Language Switcher (Instant Live UI Switch) */}
          <div className="p-3.5 rounded-xl bg-white/[0.03] border border-white/[0.07] flex items-center justify-between gap-3 flex-wrap">
            <div className="flex items-center gap-2.5 min-w-0">
              <Globe className="w-4 h-4 text-sky-400 shrink-0" />
              <div>
                <p className="text-[12.5px] font-medium text-slate-200">
                  {t("settings.language.label")}
                </p>
                <p className="text-[11px] text-slate-500">
                  {t("settings.language.desc")}
                </p>
              </div>
            </div>
            <div className="inline-flex items-center p-0.5 rounded-lg bg-[#090c14] border border-white/[0.08] shrink-0">
              {locales.map((opt) => {
                const active = locale === opt.value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    onClick={() => {
                      setLocale(opt.value);
                      setForm((prev) => ({ ...prev, language: opt.value }));
                    }}
                    className={`px-2.5 py-1 rounded-md text-[11.5px] font-medium transition-colors cursor-pointer ${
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

          {/* Multi-CLI Providers Detection & Default Worker CLI */}
          <div className="p-3.5 rounded-xl bg-white/[0.025] border border-white/[0.07] space-y-3">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200">
                <Terminal className="w-3.5 h-3.5 text-emerald-400" />
                <span>{t("settings.provider.sectionTitle")}</span>
              </div>
              {onRefreshProviders && (
                <button
                  type="button"
                  disabled={refreshingProviders}
                  onClick={async () => {
                    setRefreshingProviders(true);
                    try {
                      await onRefreshProviders();
                    } finally {
                      setRefreshingProviders(false);
                    }
                  }}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-300 hover:bg-indigo-500/15 cursor-pointer disabled:opacity-40"
                >
                  <RefreshCw
                    className={`w-3 h-3 ${refreshingProviders ? "animate-spin" : ""}`}
                  />
                  {t("common.actions.refresh")}
                </button>
              )}
            </div>

            {/* Detected CLIs List */}
            {providers.length > 0 && (
              <div className="space-y-1.5">
                {providers.map((p) => (
                  <div
                    key={p.providerId}
                    className="px-2.5 py-2 rounded-lg bg-[#0a0d14] border border-white/[0.07] flex items-center justify-between gap-2 flex-wrap"
                  >
                    <div className="flex items-center gap-2 min-w-0">
                      {p.installed ? (
                        <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                      ) : (
                        <XCircle className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                      )}
                      <div className="min-w-0">
                        <div className="flex items-center gap-1.5 flex-wrap">
                          <span className="text-[12px] font-medium text-slate-100">
                            {p.displayName}
                          </span>
                          <span
                            className={`text-[10px] px-1.5 py-0.2 rounded font-medium ${
                              p.installed
                                ? "bg-emerald-500/15 text-emerald-300"
                                : "bg-white/[0.06] text-slate-400"
                            }`}
                          >
                            {p.installed
                              ? p.version || t("settings.provider.statusReady")
                              : t("settings.provider.statusMissing")}
                          </span>
                        </div>
                        {p.resolvedPath && (
                          <p
                            className="text-[10.5px] font-mono text-slate-500 truncate max-w-[260px]"
                            title={p.resolvedPath}
                          >
                            {p.resolvedPath}
                          </p>
                        )}
                      </div>
                    </div>

                    <div className="flex items-center gap-1 flex-wrap shrink-0">
                      {p.capabilities.supportsAcp && (
                        <span className="text-[9.5px] px-1.5 py-0.5 rounded bg-indigo-500/15 text-indigo-300 font-mono">
                          ACP
                        </span>
                      )}
                      {p.capabilities.supportsMcp && (
                        <span className="text-[9.5px] px-1.5 py-0.5 rounded bg-sky-500/15 text-sky-300 font-mono">
                          MCP
                        </span>
                      )}
                      {p.capabilities.supportsSessionResume && (
                        <span className="text-[9.5px] px-1.5 py-0.5 rounded bg-violet-500/15 text-violet-300 font-mono">
                          Resume
                        </span>
                      )}
                      {p.capabilities.supportsImages && (
                        <span className="text-[9.5px] px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-300 font-mono">
                          Images
                        </span>
                      )}
                    </div>
                  </div>
                ))}
              </div>
            )}

            {/* Default Worker CLI Switcher */}
            <div className="flex items-center justify-between gap-3 flex-wrap pt-0.5">
              <span className="text-[12px] text-slate-300">
                {t("settings.provider.workerProvider")}
              </span>
              <div className="inline-flex items-center p-0.5 rounded-lg bg-[#090c14] border border-white/[0.08]">
                {(providers.length > 0
                  ? providers.map((p) => p.providerId)
                  : [...PROVIDER_FALLBACK_IDS]
                ).map((pid) => {
                  const active = (form.defaultWorkerProvider || "agy") === pid;
                  const status = providers.find((x) => x.providerId === pid);
                  return (
                    <button
                      key={pid}
                      type="button"
                      onClick={() =>
                        setForm((prev) => ({
                          ...prev,
                          defaultWorkerProvider: pid,
                          workerModel:
                            (prev.defaultWorkerProvider || "agy") === pid
                              ? prev.workerModel
                              : "",
                        }))
                      }
                      className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[11.5px] font-medium transition-colors cursor-pointer ${
                        active
                          ? "bg-emerald-500/20 text-emerald-100 border border-emerald-400/35"
                          : "text-slate-400 hover:text-slate-200 border border-transparent"
                      }`}
                    >
                      {status && (
                        <span
                          className={`w-1.5 h-1.5 rounded-full ${
                            status.installed ? "bg-emerald-400" : "bg-slate-600"
                          }`}
                        />
                      )}
                      <span>{pid}</span>
                    </button>
                  );
                })}
              </div>
            </div>
          </div>

          {/* Default Worker Permission Mode */}
          <div className="p-3.5 rounded-xl bg-amber-500/[0.05] border border-amber-400/20 space-y-2.5">
            <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-amber-200">
              <Zap className="w-3.5 h-3.5 text-amber-400" />
              {t("settings.workerMode.label")}
            </label>
            <select
              value={form.defaultWorkerMode}
              onChange={(e) =>
                setForm({ ...form, defaultWorkerMode: e.target.value })
              }
              className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-amber-400/50"
            >
              <option value="turbo">{t("settings.workerMode.turbo")}</option>
              <option value="auto">{t("settings.workerMode.auto")}</option>
              <option value="accept-edits">
                {t("settings.workerMode.acceptEdits")}
              </option>
              <option value="plan">{t("settings.workerMode.plan")}</option>
            </select>
          </div>

          {/* Model Selection for Speed */}
          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <span className="text-[11.5px] text-slate-400">
                {t("settings.models.sectionTitle")}
              </span>
              <button
                type="button"
                disabled={refreshingModels}
                onClick={async () => {
                  setRefreshingModels(true);
                  try {
                    await onRefreshModels();
                    if (activeWorkerProvider !== "agy") {
                      const refreshedWorker = await api.listAvailableModels(
                        true,
                        activeWorkerProvider
                      );
                      setWorkerModels(refreshedWorker);
                    }
                  } finally {
                    setRefreshingModels(false);
                  }
                }}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-indigo-300 hover:bg-indigo-500/15 cursor-pointer disabled:opacity-40"
              >
                <RefreshCw
                  className={`w-3 h-3 ${refreshingModels ? "animate-spin" : ""}`}
                />
                {t("settings.models.refresh")}
              </button>
            </div>
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div>
              <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-300 mb-1.5">
                <Cpu className="w-3.5 h-3.5 text-indigo-400" />
                {t("settings.models.masterLabel")}
              </label>
              <select
                value={form.masterModel}
                onChange={(e) => setForm({ ...form, masterModel: e.target.value })}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12px] px-2.5 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              >
                <option value="">{t("settings.models.masterDefault")}</option>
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
                {t("settings.models.workerLabel")} ({activeWorkerProvider})
              </label>
              <select
                value={form.workerModel}
                onChange={(e) => setForm({ ...form, workerModel: e.target.value })}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12px] px-2.5 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              >
                <option value="">{t("settings.models.workerDefault")}</option>
                {workerModels.map((m) => (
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
                  {t("settings.notifications.label")}
                </p>
                <p className="text-[11px] text-slate-500">
                  {t("settings.notifications.desc")}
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

          {/* Stall timeout + Max Concurrent Workers */}
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div>
              <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-300 mb-1.5">
                <Clock className="w-3.5 h-3.5 text-amber-400" />
                {t("settings.stallTimeout.label")}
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
                <Layers className="w-3.5 h-3.5 text-emerald-400" />
                {t("settings.concurrency.label")}
              </label>
              <input
                type="number"
                min={1}
                max={16}
                value={form.maxConcurrentWorkers ?? 4}
                onChange={(e) => {
                  const parsed = Math.round(Number(e.target.value) || 4);
                  const clamped = Math.min(16, Math.max(1, parsed));
                  setForm({
                    ...form,
                    maxConcurrentWorkers: clamped,
                  });
                }}
                className="w-full bg-[#0a0d14] text-slate-100 text-[13px] px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-emerald-500/60"
              />
              <p className="text-[10.5px] text-slate-500 mt-1">
                {t("settings.concurrency.hint")}
              </p>
            </div>
          </div>

          {/* IDE command + agy binary path */}
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div>
              <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-300 mb-1.5">
                <Code2 className="w-3.5 h-3.5 text-sky-400" />
                {t("settings.ide.label")}
              </label>
              <input
                type="text"
                value={form.ideCommand}
                onChange={(e) => setForm({ ...form, ideCommand: e.target.value })}
                placeholder={t("settings.ide.placeholder")}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12.5px] font-mono px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              />
            </div>

            <div>
              <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-300 mb-1.5">
                <Terminal className="w-3.5 h-3.5 text-violet-400" />
                {t("settings.provider.agy.pathLabel")}
              </label>
              <input
                type="text"
                value={form.agyPath}
                onChange={(e) => setForm({ ...form, agyPath: e.target.value })}
                placeholder={t("settings.provider.agy.pathPlaceholder")}
                className="w-full bg-[#0a0d14] text-slate-100 text-[12px] font-mono px-3 py-2 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
              />
            </div>
          </div>

          {/* System Diagnostics & Telemetry Usage */}
          <div className="p-3.5 rounded-xl bg-white/[0.025] border border-white/[0.07] space-y-3">
            <div className="flex items-center justify-between gap-2 flex-wrap">
              <div className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200">
                <Activity className="w-3.5 h-3.5 text-sky-400" />
                <span>{t("settings.diagnostics.sectionTitle")}</span>
              </div>
              <button
                type="button"
                disabled={exportingDiag}
                onClick={handleExportDiagnostics}
                className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-sky-200 bg-sky-500/15 hover:bg-sky-500/25 border border-sky-400/25 cursor-pointer disabled:opacity-40 transition-colors"
              >
                <Download className="w-3.5 h-3.5" />
                {exportingDiag
                  ? t("settings.diagnostics.exporting")
                  : t("settings.diagnostics.exportBtn")}
              </button>
            </div>

            {telemetry && telemetry.totalRuns > 0 ? (
              <div className="grid grid-cols-3 gap-2">
                <div className="px-2.5 py-2 rounded-lg bg-[#0a0d14] border border-white/[0.06]">
                  <p className="text-[10.5px] text-slate-500">
                    {t("settings.diagnostics.totalRuns")}
                  </p>
                  <p className="text-[14px] font-semibold text-slate-100 mt-0.5 tabular-nums">
                    {telemetry.totalRuns}
                    <span className="text-[10.5px] font-normal text-slate-500 ml-1">
                      ({telemetry.successRuns}✓/{telemetry.errorRuns}✗)
                    </span>
                  </p>
                </div>
                <div className="px-2.5 py-2 rounded-lg bg-[#0a0d14] border border-white/[0.06]">
                  <p className="text-[10.5px] text-slate-500">
                    {t("settings.diagnostics.totalTokens")}
                  </p>
                  <p className="text-[14px] font-semibold text-indigo-200 mt-0.5 tabular-nums">
                    {formatTokensCompact(telemetry.totalTokens)}
                  </p>
                </div>
                <div className="px-2.5 py-2 rounded-lg bg-[#0a0d14] border border-white/[0.06]">
                  <p className="text-[10.5px] text-slate-500">
                    {t("settings.diagnostics.avgDuration")}
                  </p>
                  <p className="text-[14px] font-semibold text-emerald-200 mt-0.5 tabular-nums">
                    {formatDurationCompact(telemetry.avgDurationMs)}
                  </p>
                </div>
              </div>
            ) : (
              <p className="text-[11.5px] text-slate-500">
                {t("settings.diagnostics.noRuns")}
              </p>
            )}

            {lastExportPath && (
              <p
                className="text-[11px] text-emerald-300/90 font-mono truncate"
                title={lastExportPath}
              >
                {lastExportPath}
              </p>
            )}
            {logFile && (
              <p
                className="text-[11px] text-slate-500 font-mono truncate"
                title={logFile}
              >
                {t("settings.diagnostics.logFile", { path: logFile })}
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
              {t("settings.resetMaster")}
            </button>

            <div className="flex gap-2">
              <button
                type="button"
                onClick={onClose}
                className="px-3.5 py-2 rounded-xl text-[12.5px] text-slate-300 hover:bg-white/[0.06] cursor-pointer"
              >
                {t("common.actions.cancel")}
              </button>
              <button
                type="submit"
                disabled={saving}
                className="px-4 py-2 rounded-xl text-[12.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 cursor-pointer"
              >
                {saving ? t("common.actions.saving") : t("common.actions.save")}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
};
