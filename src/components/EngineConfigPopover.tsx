import React, { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronDown, Cpu, Gauge, Terminal, Zap } from "lucide-react";
import type { ModelInfo, ProviderBinaryStatus } from "../types";
import { useI18n } from "../i18n";
import {
  KNOWN_PROVIDERS,
  REASONING_EFFORT_LABELS,
  buildEffortOptions,
  buildGroupedModelOptions,
  composeModelEffort,
  getProviderDescriptor,
  groupModelsByBase,
  normalizeProviderId,
  parseSelectedModelEffort,
  useProviderModels,
  type ReasoningEffort,
} from "../providers";
import { DarkSelect } from "./DarkSelect";

interface EngineConfigPopoverProps {
  role: "master" | "worker";
  providerId: string;
  modelValue: string;
  modeValue?: string;
  providers: ProviderBinaryStatus[];
  agyModels: ModelInfo[];
  disabled?: boolean;
  onChangeProvider: (providerId: string) => void;
  onChangeModel: (modelValue: string) => void;
  onChangeMode?: (modeValue: string) => void;
}

export const EngineConfigPopover: React.FC<EngineConfigPopoverProps> =
  React.memo(
    ({
      role,
      providerId,
      modelValue,
      modeValue,
      providers,
      agyModels,
      disabled = false,
      onChangeProvider,
      onChangeModel,
      onChangeMode,
    }) => {
      const { t } = useI18n();
      const [open, setOpen] = useState(false);
      const [pos, setPos] = useState<{ bottom: number; left: number } | null>(
        null
      );

      const triggerRef = useRef<HTMLButtonElement>(null);
      const panelRef = useRef<HTMLDivElement>(null);

      const activeProvider = normalizeProviderId(providerId);
      const descriptor = getProviderDescriptor(activeProvider);
      const { models } = useProviderModels(activeProvider, agyModels);

      const families = useMemo(
        () => groupModelsByBase(activeProvider, models),
        [activeProvider, models]
      );
      const { baseId, effort } = useMemo(
        () => parseSelectedModelEffort(activeProvider, modelValue, families),
        [activeProvider, modelValue, families]
      );

      const providerOptions = useMemo(() => {
        const ids =
          providers.length > 0
            ? providers.map((p) => p.providerId)
            : [...KNOWN_PROVIDERS];
        return ids.map((pid) => {
          const st = providers.find((p) => p.providerId === pid);
          const shortName = getProviderDescriptor(pid).shortName;
          const suffix =
            role === "master" && pid === "agy"
              ? " · ACP"
              : st && !st.installed
              ? " (!)"
              : "";
          return {
            value: pid,
            label: `${shortName} (${pid})${suffix}`,
          };
        });
      }, [providers, role]);

      const defaultModelLabel =
        role === "master"
          ? t("settings.models.masterDefault")
          : t("settings.models.workerDefault");

      const modelOptions = useMemo(
        () => buildGroupedModelOptions(families, baseId, defaultModelLabel),
        [families, baseId, defaultModelLabel]
      );

      const effortOptions = useMemo(
        () =>
          buildEffortOptions(
            activeProvider,
            baseId,
            families,
            t("settings.models.effortDefault")
          ),
        [activeProvider, baseId, families, t]
      );

      const modeOptions = useMemo(
        () => [
          { value: "turbo", label: t("settings.workerMode.turboShort") },
          { value: "auto", label: t("settings.workerMode.autoShort") },
          {
            value: "accept-edits",
            label: t("settings.workerMode.acceptEditsShort"),
          },
          { value: "plan", label: t("settings.workerMode.planShort") },
        ],
        [t]
      );

      const shortModelDisplay = useMemo(() => {
        if (!baseId) return "";
        const fam = families.find((f) => f.baseId === baseId);
        const label = fam?.baseLabel || baseId;
        return label.length > 16 ? `${label.slice(0, 15)}…` : label;
      }, [baseId, families]);

      const shortEffortDisplay = effort
        ? REASONING_EFFORT_LABELS[effort as ReasoningEffort] || effort
        : "";

      const computePos = () => {
        const btn = triggerRef.current;
        if (!btn) return;
        const rect = btn.getBoundingClientRect();
        const panelWidth = 296;
        const left = Math.max(
          8,
          Math.min(rect.left, window.innerWidth - panelWidth - 8)
        );
        setPos({
          bottom: window.innerHeight - rect.top + 8,
          left,
        });
      };

      const toggleOpen = () => {
        if (disabled) return;
        if (!open) {
          computePos();
          setOpen(true);
        } else {
          setOpen(false);
        }
      };

      useEffect(() => {
        if (!open) return;
        const onDown = (e: MouseEvent) => {
          const target = e.target as Node;
          if (
            triggerRef.current?.contains(target) ||
            panelRef.current?.contains(target)
          ) {
            return;
          }
          if (
            target instanceof Element &&
            target.closest('[data-dark-select-menu="true"]')
          ) {
            return;
          }
          setOpen(false);
        };
        const onKey = (e: KeyboardEvent) => {
          if (e.key === "Escape") {
            if (document.querySelector('[data-dark-select-menu="true"]')) {
              return;
            }
            e.preventDefault();
            e.stopPropagation();
            setOpen(false);
          }
        };
        const onResize = () => setOpen(false);
        window.addEventListener("mousedown", onDown, true);
        window.addEventListener("keydown", onKey);
        window.addEventListener("resize", onResize);
        return () => {
          window.removeEventListener("mousedown", onDown, true);
          window.removeEventListener("keydown", onKey);
          window.removeEventListener("resize", onResize);
        };
      }, [open]);

      const isMaster = role === "master";
      const pillPrefix = isMaster
        ? t("composer.masterPillPrefix")
        : t("composer.workerPillPrefix");
      const summaryParts = [
        activeProvider,
        shortModelDisplay || null,
        shortEffortDisplay || null,
      ].filter(Boolean);

      return (
        <>
          <button
            ref={triggerRef}
            type="button"
            disabled={disabled}
            onClick={toggleOpen}
            title={
              isMaster
                ? t("composer.masterCliTooltip")
                : t("composer.workerCliTooltip")
            }
            className={`inline-flex items-center gap-1.5 h-7 pl-1.5 pr-2 rounded-lg text-[11.5px] border transition-colors cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed max-w-[220px] ${
              open
                ? isMaster
                  ? "bg-indigo-500/15 border-indigo-400/50 text-white"
                  : "bg-emerald-500/15 border-emerald-400/50 text-white"
                : "bg-white/[0.045] hover:bg-white/[0.085] border-white/[0.08] text-slate-200"
            }`}
          >
            <span
              className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10px] font-semibold shrink-0 ${
                isMaster
                  ? "bg-indigo-500/22 text-indigo-200"
                  : "bg-emerald-500/18 text-emerald-200"
              }`}
            >
              {isMaster ? (
                <Cpu className="w-2.5 h-2.5" />
              ) : (
                <Terminal className="w-2.5 h-2.5" />
              )}
              <span>{pillPrefix}</span>
            </span>
            <span className="truncate font-mono text-[11.5px] text-slate-100">
              {summaryParts.join(" · ")}
            </span>
            <ChevronDown
              className={`w-3 h-3 text-slate-400 shrink-0 transition-transform ${
                open ? "rotate-180 text-white" : ""
              }`}
            />
          </button>

          {open &&
            pos &&
            createPortal(
              <div
                ref={panelRef}
                style={{
                  position: "fixed",
                  bottom: pos.bottom,
                  left: pos.left,
                  width: 296,
                }}
                className="z-[9990] rounded-2xl bg-[#141927] border border-white/[0.12] shadow-[0_18px_48px_rgba(0,0,0,0.75)] p-3.5 space-y-3 text-slate-200"
              >
                {/* Header */}
                <div className="flex items-center justify-between gap-2 pb-2 border-b border-white/[0.07]">
                  <div className="flex items-center gap-1.5 min-w-0">
                    {isMaster ? (
                      <Cpu className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
                    ) : (
                      <Terminal className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                    )}
                    <span className="text-[12.5px] font-semibold text-white truncate">
                      {isMaster
                        ? t("composer.masterPanelTitle")
                        : t("composer.workerPanelTitle")}
                    </span>
                  </div>
                  {isMaster && (
                    <span className="text-[10px] text-slate-400 shrink-0">
                      {activeProvider === "agy"
                        ? t("settings.provider.acpFastHint")
                        : t("settings.provider.cliResumeHint")}
                    </span>
                  )}
                </div>

                {/* CLI Engine */}
                <div className="space-y-1">
                  <label className="text-[11px] font-medium text-slate-400 block">
                    {t("composer.panelCliLabel")}
                  </label>
                  <DarkSelect
                    value={activeProvider}
                    options={providerOptions}
                    onChange={onChangeProvider}
                    dropdownWidth={268}
                    placement="top"
                    prefix={
                      <span
                        className={`w-2 h-2 rounded-full ${descriptor.dotClassName}`}
                      />
                    }
                    className="w-full h-8 px-2.5 rounded-xl bg-[#0b0f18] text-[12px]"
                  />
                </div>

                {/* Base Model */}
                <div className="space-y-1">
                  <label className="text-[11px] font-medium text-slate-400 block">
                    {t("composer.panelModelLabel")}
                  </label>
                  <DarkSelect
                    searchable
                    allowCustom
                    searchPlaceholder={t(
                      "settings.models.searchOrCustomPlaceholder"
                    )}
                    customOptionLabel={(q) =>
                      t("settings.models.useCustomModel", { model: q })
                    }
                    value={baseId}
                    options={modelOptions}
                    onChange={(nextBase) =>
                      onChangeModel(
                        composeModelEffort(
                          activeProvider,
                          nextBase,
                          effort,
                          families
                        )
                      )
                    }
                    dropdownWidth={268}
                    placement="top"
                    className="w-full h-8 px-2.5 rounded-xl bg-[#0b0f18] text-[12px]"
                  />
                </div>

                {/* Reasoning Effort */}
                {effortOptions.length > 0 && (
                  <div className="space-y-1">
                    <label className="flex items-center gap-1 text-[11px] font-medium text-slate-400">
                      <Gauge className="w-3 h-3 text-amber-400/90" />
                      {t("composer.panelEffortLabel")}
                    </label>
                    <DarkSelect
                      value={effort}
                      options={effortOptions}
                      onChange={(nextEffort) =>
                        onChangeModel(
                          composeModelEffort(
                            activeProvider,
                            baseId,
                            nextEffort,
                            families
                          )
                        )
                      }
                      dropdownWidth={268}
                      placement="top"
                      className="w-full h-8 px-2.5 rounded-xl bg-[#0b0f18] text-[12px]"
                    />
                  </div>
                )}

                {/* Worker Default Permission Mode */}
                {!isMaster && onChangeMode && modeValue && (
                  <div className="space-y-1">
                    <label className="flex items-center gap-1 text-[11px] font-medium text-slate-400">
                      <Zap className="w-3 h-3 text-amber-400" />
                      {t("composer.panelModeLabel")}
                    </label>
                    <DarkSelect
                      value={modeValue}
                      options={modeOptions}
                      onChange={onChangeMode}
                      dropdownWidth={268}
                      placement="top"
                      className="w-full h-8 px-2.5 rounded-xl bg-[#0b0f18] text-[12px]"
                    />
                  </div>
                )}
              </div>,
              document.body
            )}
        </>
      );
    }
  );
