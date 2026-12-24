import React, { useMemo } from "react";
import { Check, Compass, Cpu, FileEdit, RefreshCw, Shield, Zap } from "lucide-react";
import type { AppSettings, ModelInfo, ProviderBinaryStatus } from "../../types";
import { useI18n } from "../../i18n";
import {
  buildModelSelectOptions,
  getProviderDescriptor,
  normalizeProviderId,
} from "../../providers";
import { DarkSelect } from "../DarkSelect";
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
  const activeWorkerProvider = normalizeProviderId(form.defaultWorkerProvider);
  const activeDescriptor = getProviderDescriptor(activeWorkerProvider);

  const masterModelOptions = useMemo(
    () =>
      buildModelSelectOptions(
        masterModels,
        form.masterModel,
        t("settings.models.masterDefault")
      ),
    [masterModels, form.masterModel, t]
  );

  const workerModelOptions = useMemo(
    () =>
      buildModelSelectOptions(
        workerModels,
        form.workerModel,
        t("settings.models.workerDefault")
      ),
    [workerModels, form.workerModel, t]
  );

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

  return (
    <>
      <ProviderCardGrid
        providers={providers}
        selectedProvider={activeWorkerProvider}
        refreshing={refreshingProviders}
        onRefresh={onRefreshProviders}
        onSelectProvider={(pid) =>
          onPatchForm((prev) => ({
            ...prev,
            defaultWorkerProvider: pid,
            workerModel:
              normalizeProviderId(prev.defaultWorkerProvider) ===
              normalizeProviderId(pid)
                ? prev.workerModel
                : "",
          }))
        }
      />

      {/* Unified Model Selection (Searchable + Custom ID) */}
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
          <div className="space-y-1.5">
            <label className="flex items-center justify-between text-[12px] font-medium text-slate-300">
              <span className="flex items-center gap-1.5">
                <span className="w-1.5 h-1.5 rounded-full bg-violet-400" />
                {t("settings.models.masterLabel")}
              </span>
              <span className="text-[10.5px] font-mono text-slate-500">
                agy
              </span>
            </label>
            <DarkSelect
              value={form.masterModel}
              options={masterModelOptions}
              onChange={(val) =>
                onPatchForm((prev) => ({ ...prev, masterModel: val }))
              }
              searchable
              allowCustom
              searchPlaceholder={t("settings.models.searchOrCustomPlaceholder")}
              customOptionLabel={(q) =>
                t("settings.models.useCustomModel", { model: q })
              }
              dropdownWidth={310}
              className="w-full h-9 px-3 rounded-xl bg-[#0a0d14] text-[12.5px]"
            />
          </div>

          <div className="space-y-1.5">
            <label className="flex items-center justify-between text-[12px] font-medium text-slate-300">
              <span className="flex items-center gap-1.5">
                <span
                  className={`w-1.5 h-1.5 rounded-full ${activeDescriptor.dotClassName}`}
                />
                {t("settings.models.workerLabel")}
              </span>
              <span
                className={`text-[10.5px] font-mono px-1.5 py-0.2 rounded border ${activeDescriptor.badgeClassName}`}
              >
                {activeWorkerProvider}
              </span>
            </label>
            <DarkSelect
              value={form.workerModel}
              options={workerModelOptions}
              onChange={(val) =>
                onPatchForm((prev) => ({ ...prev, workerModel: val }))
              }
              searchable
              allowCustom
              searchPlaceholder={t("settings.models.searchOrCustomPlaceholder")}
              customOptionLabel={(q) =>
                t("settings.models.useCustomModel", { model: q })
              }
              dropdownWidth={310}
              className="w-full h-9 px-3 rounded-xl bg-[#0a0d14] text-[12.5px]"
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
