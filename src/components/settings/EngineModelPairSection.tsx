import React from "react";
import type { ModelInfo, ProviderBinaryStatus } from "../../types";
import { useI18n } from "../../i18n";
import {
  getDefaultModelLabelKey,
  getProviderActiveButtonStyle,
  getProviderDescriptor,
  normalizeProviderId,
  resolveProviderStatuses,
} from "../../providers";
import { ModelEffortPicker } from "../ModelEffortPicker";

export interface EngineModelPairSectionProps {
  providers: ProviderBinaryStatus[];
  masterProvider: string;
  masterModel: string;
  masterModels: ModelInfo[];
  workerProvider: string;
  workerModel: string;
  workerModels: ModelInfo[];
  disabled?: boolean;
  /** `"full"` for SettingsModal, `"compact"` for inline chat SettingsWidget. */
  density?: "full" | "compact";
  onSelectMasterProvider: (providerId: string) => void;
  onChangeMasterModel: (model: string) => void;
  onSelectWorkerProvider: (providerId: string) => void;
  onChangeWorkerModel: (model: string) => void;
}

/**
 * Single source of truth for symmetrical Master + Worker CLI engine & model/effort selection.
 * Shared by `SettingsModal` (`EnginesModelsTab`) and inline `SettingsWidget` so future
 * provider/model/effort changes stay 100% in sync without drift.
 */
export const EngineModelPairSection: React.FC<EngineModelPairSectionProps> = ({
  providers,
  masterProvider,
  masterModel,
  masterModels,
  workerProvider,
  workerModel,
  workerModels,
  disabled = false,
  density = "full",
  onSelectMasterProvider,
  onChangeMasterModel,
  onSelectWorkerProvider,
  onChangeWorkerModel,
}) => {
  const { t } = useI18n();
  const statuses = resolveProviderStatuses(providers);
  const activeMaster = normalizeProviderId(masterProvider);
  const activeWorker = normalizeProviderId(workerProvider);
  const masterDescriptor = getProviderDescriptor(activeMaster);
  const workerDescriptor = getProviderDescriptor(activeWorker);

  const cardPad = density === "compact" ? "p-2.5 space-y-2" : "p-3 space-y-2.5";
  const gridGap = density === "compact" ? "gap-2.5" : "gap-3.5";

  return (
    <div className={`grid grid-cols-1 sm:grid-cols-2 ${gridGap}`}>
      {/* Master Engine + Model Card */}
      <div
        className={`${cardPad} rounded-xl bg-[#0a0d14] border border-white/[0.07]`}
      >
        <div className="flex items-center justify-between gap-2">
          <span className="flex items-center gap-1.5 text-[12px] font-medium text-slate-200">
            <span
              className={`w-1.5 h-1.5 rounded-full ${masterDescriptor.dotClassName}`}
            />
            {t("settings.models.masterLabel")}
          </span>
          <span className="text-[10px] text-slate-400">
            {activeMaster === "agy"
              ? t("settings.provider.acpFastHint")
              : t("settings.provider.cliResumeHint")}
          </span>
        </div>

        <div className="grid grid-cols-3 gap-1 p-0.5 rounded-lg bg-[#101420] border border-white/[0.07]">
          {statuses.map((p) => {
            const active = activeMaster === p.providerId;
            return (
              <button
                key={p.providerId}
                type="button"
                disabled={disabled}
                onClick={() => onSelectMasterProvider(p.providerId)}
                className={`inline-flex items-center justify-center gap-1 py-1 rounded-md text-[11px] font-mono font-medium border transition-colors cursor-pointer disabled:opacity-50 ${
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
          providerId={activeMaster}
          models={masterModels}
          value={masterModel}
          disabled={disabled}
          onChange={onChangeMasterModel}
          defaultModelLabel={t(getDefaultModelLabelKey("master", activeMaster))}
        />
      </div>

      {/* Worker Engine + Model Card */}
      <div
        className={`${cardPad} rounded-xl bg-[#0a0d14] border border-white/[0.07]`}
      >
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
            {activeWorker}
          </span>
        </div>

        <div className="grid grid-cols-3 gap-1 p-0.5 rounded-lg bg-[#101420] border border-white/[0.07]">
          {statuses.map((p) => {
            const active = activeWorker === p.providerId;
            return (
              <button
                key={p.providerId}
                type="button"
                disabled={disabled}
                onClick={() => onSelectWorkerProvider(p.providerId)}
                className={`inline-flex items-center justify-center gap-1 py-1 rounded-md text-[11px] font-mono font-medium border transition-colors cursor-pointer disabled:opacity-50 ${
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
          providerId={activeWorker}
          models={workerModels}
          value={workerModel}
          disabled={disabled}
          onChange={onChangeWorkerModel}
          defaultModelLabel={t(getDefaultModelLabelKey("worker", activeWorker))}
        />
      </div>
    </div>
  );
};
