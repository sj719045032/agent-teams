import React, { useEffect, useState } from "react";
import {
  Bell,
  Clock,
  Code2,
  Globe,
  Loader2,
  SlidersHorizontal,
  Zap,
} from "lucide-react";
import type { AppSettings } from "../../types";
import { useI18n } from "../../i18n";
import { useAppStore } from "../../store/appStore";
import { normalizeProviderId, useProviderModels } from "../../providers";
import { EngineModelPairSection } from "../settings/EngineModelPairSection";
import type { WidgetRenderer } from "./widgetTypes";

const MODE_OPTIONS = [
  { value: "turbo", label: "Turbo" },
  { value: "auto", label: "Auto" },
  { value: "accept-edits", label: "Accept-Edits" },
  { value: "plan", label: "Plan" },
];

export const SettingsWidget: WidgetRenderer = ({ ctx }) => {
  const { t, locale, setLocale, locales } = useI18n();
  const settings = useAppStore((s) => s.settings);
  const availableModels = useAppStore((s) => s.availableModels);
  const providers = useAppStore((s) => s.providers);
  const [ideDraft, setIdeDraft] = useState(settings.ideCommand);
  const [timeoutDraft, setTimeoutDraft] = useState(
    String(settings.stallTimeoutMinutes)
  );
  const [concurrencyDraft, setConcurrencyDraft] = useState(
    String(settings.maxConcurrentWorkers || 4)
  );
  const [savingField, setSavingField] = useState<string | null>(null);

  const activeMasterProvider = normalizeProviderId(settings.masterProvider);
  const activeWorkerProvider = normalizeProviderId(
    settings.defaultWorkerProvider
  );
  const { models: masterModels } = useProviderModels(
    activeMasterProvider,
    availableModels
  );
  const { models: workerModels } = useProviderModels(
    activeWorkerProvider,
    availableModels
  );

  useEffect(() => {
    setIdeDraft(settings.ideCommand);
  }, [settings.ideCommand]);

  useEffect(() => {
    setTimeoutDraft(String(settings.stallTimeoutMinutes));
  }, [settings.stallTimeoutMinutes]);

  useEffect(() => {
    setConcurrencyDraft(String(settings.maxConcurrentWorkers || 4));
  }, [settings.maxConcurrentWorkers]);

  const patchSettings = async (
    field: string,
    patch: Partial<AppSettings>
  ) => {
    setSavingField(field);
    try {
      await ctx.onSaveSettings({ ...settings, ...patch });
    } finally {
      setSavingField(null);
    }
  };

  return (
    <div className="rounded-xl border border-white/[0.08] bg-[#0e121d] overflow-hidden">
      <div className="px-3 py-2 border-b border-white/[0.06] bg-[#111625] flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <SlidersHorizontal className="w-3.5 h-3.5 text-sky-400" />
          <span className="text-[12px] font-medium text-slate-200">
            {t("widgets.settings.title")} ({t("widgets.common.liveSync")})
          </span>
        </div>
        {savingField && (
          <span className="inline-flex items-center gap-1 text-[11px] text-indigo-300">
            <Loader2 className="w-3 h-3 animate-spin" />
            {t("common.actions.saving")}
          </span>
        )}
      </div>

      <div className="p-3 space-y-3 text-[12px]">
        {/* Shared Engine + Model Pair (single source of truth with SettingsModal) */}
        <EngineModelPairSection
          providers={providers}
          masterProvider={activeMasterProvider}
          masterModel={settings.masterModel}
          masterModels={masterModels}
          workerProvider={activeWorkerProvider}
          workerModel={settings.workerModel}
          workerModels={workerModels}
          disabled={savingField !== null}
          density="compact"
          onSelectMasterProvider={(pid) => {
            const next = normalizeProviderId(pid);
            void patchSettings("masterProvider", {
              masterProvider: next,
              masterModel:
                activeMasterProvider === next ? settings.masterModel : "",
            });
          }}
          onChangeMasterModel={(val) =>
            void patchSettings("masterModel", { masterModel: val })
          }
          onSelectWorkerProvider={(pid) => {
            const next = normalizeProviderId(pid);
            void patchSettings("provider", {
              defaultWorkerProvider: next,
              workerModel:
                activeWorkerProvider === next ? settings.workerModel : "",
            });
          }}
          onChangeWorkerModel={(val) =>
            void patchSettings("workerModel", { workerModel: val })
          }
        />

        {/* Permission mode */}
        <div className="flex items-center justify-between gap-3 flex-wrap">
          <div className="flex items-center gap-1.5 text-slate-300">
            <Zap className="w-3.5 h-3.5 text-amber-400" />
            <span>{t("widgets.settings.workerMode")}</span>
          </div>
          <div className="inline-flex items-center p-0.5 rounded-lg bg-[#090c14] border border-white/[0.08]">
            {MODE_OPTIONS.map((opt) => {
              const active = settings.defaultWorkerMode === opt.value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  disabled={savingField !== null}
                  onClick={() =>
                    void patchSettings("mode", { defaultWorkerMode: opt.value })
                  }
                  className={`px-2.5 py-1 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
                    active
                      ? "bg-amber-500/25 text-amber-100 border border-amber-400/35"
                      : "text-slate-400 hover:text-slate-200 border border-transparent"
                  }`}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </div>

        {/* Language */}
        <div className="flex items-center justify-between gap-3 flex-wrap">
          <div className="flex items-center gap-1.5 text-slate-300">
            <Globe className="w-3.5 h-3.5 text-sky-400" />
            <span>{t("widgets.settings.language")}</span>
          </div>
          <div className="inline-flex items-center p-0.5 rounded-lg bg-[#090c14] border border-white/[0.08]">
            {locales.map((opt) => {
              const active = locale === opt.value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  onClick={() => setLocale(opt.value)}
                  className={`px-2.5 py-1 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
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

        {/* IDE Command + Max Concurrent Workers + Notifications + Stall Timeout */}
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5 pt-0.5">
          <div className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-white/[0.03] border border-white/[0.07]">
            <span className="flex items-center gap-1.5 text-[11.5px] text-slate-300 shrink-0">
              <Code2 className="w-3.5 h-3.5 text-sky-400" />
              {t("widgets.settings.ideCommand")}
            </span>
            <input
              type="text"
              value={ideDraft}
              onChange={(e) => setIdeDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && ideDraft.trim()) {
                  void patchSettings("ide", { ideCommand: ideDraft.trim() });
                }
              }}
              onBlur={() => {
                if (
                  ideDraft.trim() &&
                  ideDraft.trim() !== settings.ideCommand
                ) {
                  void patchSettings("ide", { ideCommand: ideDraft.trim() });
                }
              }}
              placeholder={t("settings.ide.placeholder")}
              className="w-32 bg-[#090c14] text-slate-100 text-[11.5px] font-mono px-2 py-0.5 rounded border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
            />
          </div>

          <div className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-white/[0.03] border border-white/[0.07]">
            <span className="flex items-center gap-1.5 text-[11.5px] text-slate-300 shrink-0">
              <Zap className="w-3.5 h-3.5 text-indigo-400" />
              {t("settings.concurrency.label")}
            </span>
            <input
              type="number"
              min={1}
              max={16}
              value={concurrencyDraft}
              onChange={(e) => setConcurrencyDraft(e.target.value)}
              onBlur={() => {
                const parsed = Math.max(
                  1,
                  Math.min(16, Number(concurrencyDraft) || 4)
                );
                setConcurrencyDraft(String(parsed));
                if (parsed !== settings.maxConcurrentWorkers) {
                  void patchSettings("concurrency", {
                    maxConcurrentWorkers: parsed,
                  });
                }
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  (e.target as HTMLInputElement).blur();
                }
              }}
              className="w-14 bg-[#090c14] text-slate-100 text-[12px] font-mono text-center px-1.5 py-0.5 rounded border border-white/[0.1] focus:outline-none focus:border-indigo-500/60"
            />
          </div>

          <button
            type="button"
            disabled={savingField !== null}
            onClick={() =>
              void patchSettings("notif", {
                notificationsEnabled: !settings.notificationsEnabled,
              })
            }
            className="flex items-center justify-between px-2.5 py-1.5 rounded-lg bg-white/[0.03] hover:bg-white/[0.06] border border-white/[0.07] transition-colors cursor-pointer"
          >
            <span className="flex items-center gap-1.5 text-[11.5px] text-slate-300">
              <Bell className="w-3.5 h-3.5 text-indigo-400" />
              {t("widgets.settings.notifications")}
            </span>
            <span
              className={`px-2 py-0.5 rounded-full text-[10.5px] font-medium ${
                settings.notificationsEnabled
                  ? "bg-emerald-500/20 text-emerald-300"
                  : "bg-white/[0.06] text-slate-400"
              }`}
            >
              {settings.notificationsEnabled
                ? t("widgets.settings.enabled")
                : t("widgets.settings.disabled")}
            </span>
          </button>

          <div className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-white/[0.03] border border-white/[0.07]">
            <span className="flex items-center gap-1.5 text-[11.5px] text-slate-300 shrink-0">
              <Clock className="w-3.5 h-3.5 text-amber-400" />
              {t("widgets.settings.stallTimeout")}
            </span>
            <div className="flex items-center gap-1">
              <input
                type="number"
                min={1}
                max={120}
                value={timeoutDraft}
                onChange={(e) => setTimeoutDraft(e.target.value)}
                onBlur={() => {
                  const parsed = Math.max(
                    1,
                    Math.min(120, Number(timeoutDraft) || 8)
                  );
                  setTimeoutDraft(String(parsed));
                  if (parsed !== settings.stallTimeoutMinutes) {
                    void patchSettings("timeout", {
                      stallTimeoutMinutes: parsed,
                    });
                  }
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    (e.target as HTMLInputElement).blur();
                  }
                }}
                className="w-14 bg-[#090c14] text-slate-100 text-[12px] font-mono text-center px-1.5 py-0.5 rounded border border-white/[0.1] focus:outline-none focus:border-indigo-500/60"
              />
              <span className="text-[11px] text-slate-500">
                {locale === "en-US" ? "min" : "分钟"}
              </span>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
