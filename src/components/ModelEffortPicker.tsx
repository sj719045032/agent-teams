import React, { useMemo } from "react";
import { Cpu, Gauge } from "lucide-react";
import type { ModelInfo } from "../types";
import { useI18n } from "../i18n";
import {
  buildEffortOptions,
  buildGroupedModelOptions,
  composeModelEffort,
  groupModelsByBase,
  parseSelectedModelEffort,
} from "../providers";
import { DarkSelect } from "./DarkSelect";

interface ModelEffortPickerProps {
  providerId: string;
  models: ModelInfo[];
  value: string;
  onChange: (value: string) => void;
  defaultModelLabel: string;
  disabled?: boolean;
  placement?: "bottom" | "top";
  compact?: boolean;
  className?: string;
}

/**
 * Reusable two-dropdown picker: Base Model + Reasoning Effort.
 * Collapses effort-suffixed models (`agy`) and encodes `<model>@<effort>`
 * for CLIs with separate effort flags (`codex` / `claude`).
 */
export const ModelEffortPicker: React.FC<ModelEffortPickerProps> = React.memo(
  ({
    providerId,
    models,
    value,
    onChange,
    defaultModelLabel,
    disabled = false,
    placement = "bottom",
    compact = false,
    className = "",
  }) => {
    const { t } = useI18n();

    const families = useMemo(
      () => groupModelsByBase(providerId, models),
      [providerId, models]
    );

    const { baseId, effort } = useMemo(
      () => parseSelectedModelEffort(providerId, value, families),
      [providerId, value, families]
    );

    const modelOptions = useMemo(
      () => buildGroupedModelOptions(families, baseId, defaultModelLabel),
      [families, baseId, defaultModelLabel]
    );

    const effortOptions = useMemo(
      () =>
        buildEffortOptions(
          providerId,
          baseId,
          families,
          t("settings.models.effortDefault")
        ),
      [providerId, baseId, families, t]
    );

    const handleBaseChange = (nextBaseId: string) => {
      onChange(composeModelEffort(providerId, nextBaseId, effort, families));
    };

    const handleEffortChange = (nextEffort: string) => {
      onChange(composeModelEffort(providerId, baseId, nextEffort, families));
    };

    const showEffort = effortOptions.length > 0;

    return (
      <div className={`flex items-center gap-1.5 min-w-0 ${className}`}>
        <DarkSelect
          searchable
          allowCustom
          searchPlaceholder={t("settings.models.searchOrCustomPlaceholder")}
          customOptionLabel={(q) =>
            t("settings.models.useCustomModel", { model: q })
          }
          value={baseId}
          options={modelOptions}
          onChange={handleBaseChange}
          disabled={disabled}
          placement={placement}
          dropdownWidth={compact ? 230 : 280}
          prefix={
            compact ? (
              <Cpu className="w-3 h-3 text-indigo-400" />
            ) : undefined
          }
          className={
            compact
              ? "min-w-[126px] max-w-[176px]"
              : "flex-1 min-w-0 h-9 px-3 rounded-xl bg-[#101420] text-[12.5px]"
          }
        />

        {showEffort && (
          <div title={t("settings.models.effortTooltip")} className="shrink-0">
            <DarkSelect
              value={effort}
              options={effortOptions}
              onChange={handleEffortChange}
              disabled={disabled}
              placement={placement}
              dropdownWidth={128}
              prefix={<Gauge className="w-3 h-3 text-amber-400/90" />}
              className={
                compact
                  ? "min-w-[82px] max-w-[104px]"
                  : "w-[106px] h-9 px-2.5 rounded-xl bg-[#101420] text-[12px]"
              }
            />
          </div>
        )}
      </div>
    );
  }
);
