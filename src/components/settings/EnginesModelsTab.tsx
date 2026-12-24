import React, { useMemo } from "react";
import { Check, Compass, Cpu, FileEdit, RefreshCw, Shield, Zap } from "lucide-react";
import type { AppSettings, ModelInfo, ProviderBinaryStatus } from "../../types";
import { useI18n } from "../../i18n";
import {
  getProviderActiveButtonStyle,
  getProviderDescriptor,
  normalizeProviderId,
  resolveProviderStatuses,
} from "../../providers";
import { ModelEffortPicker } from "../ModelEffortPicker";
import { ProviderCardGrid } from "./ProviderCardGrid";

interface EnginesModelsTabProps {
  form: AppSettings;
  providers: ProviderBinaryStatus[];
  masterModels: ModelInfo[];
  workerModels: ModelInfo[];
  refreshingProviders: boolean;
  refreshingModels: boolean;
  onPatchForm: (updater: (prev: AppSettings) => AppSettings) => void;
  onRefreshProviders?: () => Promise<void>;
  onRefreshModels: () => Promise<void>;
}

export const EnginesModelsTab: React.FC<EnginesModelsTabProps> = ({
  form,
  providers,
  masterModels,
  workerModels,
  refreshingProviders,
  refreshingModels,
  onPatchForm,
  onRefreshProviders,
  onRefreshModels,
}) => {
  const { t } = useI18n();
  const statuses = resolveProviderStatuses(providers);
  const activeMasterProvider = normalizeProviderId(form.masterProvider);
  const activeWorkerProvider = normalizeProviderId(form.defaultWorkerProvider);
  const masterDescriptor = getProviderDescriptor(activeMasterProvider);
  const workerDescriptor = getProviderDescriptor(activeWorkerProvider);

  const modeCards = useMemo(
    () => [
      {
        value: "turbo",
        title: t("settings.workerMode.turboShort"),
        desc: t("settings.workerMode.turboDesc"),
        icon: Zap,
        accent: "amber" as const,
      },
      {
        value: "auto",
        title: t("settings.workerMode.autoShort"),
        desc: t("settings.workerMode.autoDesc"),
        icon: Shield,
        accent: "indigo" as const,
      },
      {
        value: "accept-edits",
        title: t("settings.workerMode.acceptEditsShort"),
        desc: t("settings.workerMode.acceptEditsDesc"),
        icon: FileEdit,
        accent: "indigo" as const,
      },
      {
        value: "plan",
        title: t("settings.workerMode.planShort"),
        desc: t("settings.workerMode.planDesc"),
        icon: Compass,
        accent: "indigo" as const,
      },
    ],
    [t]
  );

  const selectMasterProvider = (pid: string) => {
    const next = normalizeProviderId(pid);
    onPatchForm((prev) => ({
      ...prev,
      masterProvider: next,
      masterModel:
        normalizeProviderId(prev.masterProvider) === next
          ? prev.masterModel
          : "",
    }));
  };

  const selectWorkerProvider = (pid: string) => {
    const next = normalizeProviderId(pid);
    onPatchForm((prev) => ({
      ...prev,
      defaultWorkerProvider: next,
      workerModel:
        normalizeProviderId(prev.defaultWorkerProvider) === next
          ? prev.workerModel
          : "",
    }));
  };

  return (
    <>
      <ProviderCardGrid
        providers={providers}
        masterProvider={activeMasterProvider}
        workerProvider={activeWorkerProvider}
        refreshing={refreshingProviders}
        onRefresh={onRefreshProviders}
        onSelectWorkerProvider={selectWorkerProvider}
      />

      {/* Symmetrical Master & Worker Engine + Model Config */}
      <section className="p-4 rounded-xl bg-white/[0.025] border border-white/[0.07] space-y-3">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5 text-[13px] font-medium text-slate-100">
            <Cpu className="w-3.5 h-3.5 text-indigo-400" />
            <span>{t("settings.models.sectionTitle")}</span>
          </div>
          <button
            type="button"
            disabled={refreshingModels}
            onClick={onRefreshModels}
            className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-[11.5px] text-indigo-300 hover:bg-indigo-500/15 border border-white/[0.07] cursor-pointer disabled:opacity-40 transition-colors"
          >
            <RefreshCw
              className={`w-3 h-3 ${refreshingModels ? "animate-spin" : ""}`}
            />
            {t("settings.models.refresh")}
          </button>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3.5">
          {/* Master Engine + Model Card */}
          <div className="p-3 rounded-xl bg-[#0a0d14] border border-white/[0.07] space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <span className="flex items-center gap-1.5 text-[12px] font-medium text-slate-200">
                <span
                  className={`w-1.5 h-1.5 rounded-full ${masterDescriptor.dotClassName}`}
                />
                {t("settings.models.masterLabel")}
              </span>
              <span className="text-[10px] text-slate-400">
                {activeMasterProvider === "agy"
                  ? t("settings.provider.acpFastHint")
                  : t("settings.provider.cliResumeHint")}
              </span>
            </div>

            <div className="grid grid-cols-3 gap-1 p-0.5 rounded-lg bg-[#101420] border border-white/[0.07]">
              {statuses.map((p) => {
                const active = activeMasterProvider === p.providerId;
                return (
                  <button
                    key={p.providerId}
                    type="button"
                    onClick={() => selectMasterProvider(p.providerId)}
                    className={`inline-flex items-center justify-center gap-1 py-1 rounded-md text-[11px] font-mono font-medium border transition-colors cursor-pointer ${
                      active
                        ? getProviderActiveButtonStyle(p.providerId)
                        : "text-slate-400 hover:text-slate-200 border-transparent"
                    }`}
                  >
                    <span
                      className={`w-1.5 h-1.5 rounded-full ${
                        p.installed ? "bg-emerald-400" : "bg-slate-600"
                      }`}
                    />
                    <span>{p.providerId}</span>
                  </button>
                );
              })}
            </div>

            <ModelEffortPicker
              providerId={activeMasterProvider}
              models={masterModels}
              value={form.masterModel}
              onChange={(val) =>
                onPatchForm((prev) => ({ ...prev, masterModel: val }))
              }
              defaultModelLabel={t("settings.models.masterDefault")}
            />
          </div>

          {/* Worker Engine + Model Card */}
          <div className="p-3 rounded-xl bg-[#0a0d14] border border-white/[0.07] space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <span className="flex items-center gap-1.5 text-[12px] font-medium text-slate-200">
                <span
                  className={`w-1.5 h-1.5 rounded-full ${workerDescriptor.dotClassName}`}
                />
                {t("settings.models.workerLabel")}
              </span>
              <span
                className={`text-[10px] font-mono px-1.5 py-0.2 rounded border ${workerDescriptor.badgeClassName}`}
              >
                {activeWorkerProvider}
              </span>
            </div>

            <div className="grid grid-cols-3 gap-1 p-0.5 rounded-lg bg-[#101420] border border-white/[0.07]">
              {statuses.map((p) => {
                const active = activeWorkerProvider === p.providerId;
                return (
                  <button
                    key={p.providerId}
                    type="button"
                    onClick={() => selectWorkerProvider(p.providerId)}
                    className={`inline-flex items-center justify-center gap-1 py-1 rounded-md text-[11px] font-mono font-medium border transition-colors cursor-pointer ${
                      active
                        ? getProviderActiveButtonStyle(p.providerId)
                        : "text-slate-400 hover:text-slate-200 border-transparent"
                    }`}
                  >
                    <span
                      className={`w-1.5 h-1.5 rounded-full ${
                        p.installed ? "bg-emerald-400" : "bg-slate-600"
                      }`}
                    />
                    <span>{p.providerId}</span>
                  </button>
                );
              })}
            </div>

            <ModelEffortPicker
              providerId={activeWorkerProvider}
              models={workerModels}
              value={form.workerModel}
              onChange={(val) =>
                onPatchForm((prev) => ({ ...prev, workerModel: val }))
              }
              defaultModelLabel={t("settings.models.workerDefault")}
            />
          </div>
        </div>
      </section>

      {/* Permission Mode Cards */}
      <section className="space-y-2.5">
        <div className="flex items-center gap-1.5 text-[13px] font-medium text-slate-100">
          <Zap className="w-3.5 h-3.5 text-amber-400" />
          <span>{t("settings.workerMode.label")}</span>
        </div>
        <div className="grid grid-cols-2 sm:grid-cols-4 gap-2">
          {modeCards.map((opt) => {
            const Icon = opt.icon;
            const active = form.defaultWorkerMode === opt.value;
            const activeClasses =
              opt.accent === "amber"
                ? "bg-amber-500/[0.11] border-amber-400/45 text-amber-100"
                : "bg-indigo-500/[0.13] border-indigo-400/45 text-indigo-100";
            return (
              <button
                key={opt.value}
                type="button"
                onClick={() =>
                  onPatchForm((prev) => ({
                    ...prev,
                    defaultWorkerMode: opt.value,
                  }))
                }
                className={`text-left p-2.5 rounded-xl border transition-all cursor-pointer ${
                  active
                    ? activeClasses
                    : "bg-[#0a0d14] border-white/[0.07] text-slate-300 hover:border-white/[0.15] hover:bg-white/[0.03]"
                }`}
              >
                <div className="flex items-center justify-between gap-1">
                  <span className="inline-flex items-center gap-1.5 text-[12px] font-semibold">
                    <Icon
                      className={`w-3.5 h-3.5 ${
                        opt.accent === "amber"
                          ? "text-amber-400"
                          : "text-indigo-400"
                      }`}
                    />
                    {opt.title}
                  </span>
                  {active && <Check className="w-3.5 h-3.5 shrink-0 opacity-90" />}
                </div>
                <p className="text-[10.5px] text-slate-400 mt-1 leading-snug">
                  {opt.desc}
                </p>
              </button>
            );
          })}
        </div>
      </section>
    </>
  );
};
