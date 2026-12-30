import React, { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronDown, Cpu, Gauge, Sparkles, Terminal, Zap } from "lucide-react";
import type { AutonomyLevel, ModelInfo, ProviderBinaryStatus } from "../types";
import { useI18n } from "../i18n";
import { trackUiAction } from "../lib/uiActionTracker";
import {
  KNOWN_PROVIDERS,
  REASONING_EFFORT_LABELS,
  buildEffortOptions,
  buildGroupedModelOptions,
  composeModelEffort,
  getDefaultModelLabelKey,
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
  autonomyValue?: AutonomyLevel;
  providers: ProviderBinaryStatus[];
  agyModels: ModelInfo[];
  disabled?: boolean;
  onChangeProvider: (providerId: string) => void;
  onChangeModel: (modelValue: string) => void;
  onChangeMode?: (modeValue: string) => void;
  onChangeAutonomyLevel?: (level: AutonomyLevel) => void;
}

export const EngineConfigPopover: React.FC<EngineConfigPopoverProps> =
  React.memo(
    ({
      role,
      providerId,
      modelValue,
      modeValue,
      autonomyValue,
      providers,
      agyModels,
      disabled = false,
      onChangeProvider,
      onChangeModel,
      onChangeMode,
      onChangeAutonomyLevel,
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

      const defaultModelLabel = t(
        getDefaultModelLabelKey(role, activeProvider)
      );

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
        ],
        [t]
      );

      const autonomyOptions = useMemo(
        () => [
          { value: "supervised", label: t("autonomy.levelSupervised") },
          { value: "milestone", label: t("autonomy.levelMilestone") },
          { value: "hands_free", label: t("autonomy.levelHandsFree") },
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
          trackUiAction("composer.engine_config", "composer");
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
        document.addEventListener("keydown", onKey);
        window.addEventListener("resize", onResize);
        return () => {
          window.removeEventListener("mousedown", onDown, true);
          document.removeEventListener("keydown", onKey);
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
      const autonomyBadgeMeta = useMemo(() => {
        if (isMaster || !autonomyValue) return null;
        switch (autonomyValue) {
          case "supervised":
            return {
              dot: "bg-emerald-400",
              cls: "bg-emerald-500/15 text-emerald-200 border border-emerald-400/25",
              label: t("autonomy.levelSupervised"),
            };
          case "hands_free":
            return {
              dot: "bg-amber-400",
              cls: "bg-amber-500/15 text-amber-200 border border-amber-400/25",
              label: t("autonomy.levelHandsFree"),
            };
          default:
            return {
              dot: "bg-indigo-400",
              cls: "bg-indigo-500/15 text-indigo-200 border border-indigo-400/25",
              label: t("autonomy.levelMilestone"),
            };
        }
      }, [isMaster, autonomyValue, t]);

      return (
        <>
          <button
            ref={triggerRef}
            type="button"
            disabled={disabled}
            onClick={toggleOpen}
            data-testid={
              isMaster ? "master-engine-config-btn" : "worker-engine-config-btn"
            }
            title={
              isMaster
                ? t("composer.masterCliTooltip")
                : autonomyBadgeMeta
                ? `${t("composer.workerCliTooltip")} · ${t("autonomy.levelLabel")}: ${autonomyBadgeMeta.label}`
                : t("composer.workerCliTooltip")
            }
            className={`inline-flex items-center gap-1.5 h-7 pl-1.5 pr-2 rounded-lg text-[11.5px] border transition-colors cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed max-w-[300px] ${
              open
                ? isMaster
                  ? "bg-indigo-500/15 border-indigo-400/50 text-slate-100"
                  : "bg-emerald-500/15 border-emerald-400/50 text-slate-100"
                : "bg-tint hover:bg-white/[0.085] border-line text-slate-200"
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
            {autonomyBadgeMeta && (
              <span
                data-testid="engine-config-autonomy-badge"
                className={`inline-flex items-center gap-1 px-1.5 py-0.2 rounded text-[10px] font-medium shrink-0 ${autonomyBadgeMeta.cls}`}
              >
                <span
                  className={`w-1.5 h-1.5 rounded-full shrink-0 ${autonomyBadgeMeta.dot}`}
                />
                <span className="hidden sm:inline">
                  {autonomyBadgeMeta.label}
                </span>
              </span>
            )}
            <ChevronDown
              className={`w-3 h-3 text-slate-400 shrink-0 transition-transform ${
                open ? "rotate-180 text-slate-100" : ""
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
                className="z-[9990] rounded-2xl bg-elevated border border-line-strong shadow-[0_18px_48px_rgba(0,0,0,0.75)] p-3.5 space-y-3 text-slate-200"
              >
                {/* Header */}
                <div className="flex items-center justify-between gap-2 pb-2 border-b border-line-subtle">
                  <div className="flex items-center gap-1.5 min-w-0">
                    {isMaster ? (
                      <Cpu className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
                    ) : (
                      <Terminal className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                    )}
                    <span className="text-[12.5px] font-semibold text-slate-100 truncate">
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
                    className="w-full h-8 px-2.5 rounded-xl bg-chrome text-[12px]"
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
                    className="w-full h-8 px-2.5 rounded-xl bg-chrome text-[12px]"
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
                      className="w-full h-8 px-2.5 rounded-xl bg-chrome text-[12px]"
                    />
                  </div>
                )}

                {/* Worker Default Permission Mode + Cross-Stage Autonomy Level (Dual Axis) */}
                {!isMaster &&
                  ((onChangeMode && modeValue) ||
                    (onChangeAutonomyLevel && autonomyValue)) && (
                    <div className="space-y-2 pt-1 border-t border-line-subtle">
                      <div className="grid grid-cols-2 gap-2">
                        {onChangeMode && modeValue && (
                          <div className="space-y-1">
                            <label className="flex items-center gap-1 text-[11px] font-medium text-slate-400">
                              <Zap className="w-3 h-3 text-amber-400 shrink-0" />
                              <span className="truncate">
                                {t("composer.panelModeLabel")}
                              </span>
                            </label>
                            <DarkSelect
                              value={modeValue}
                              options={modeOptions}
                              onChange={onChangeMode}
                              dropdownWidth={160}
                              placement="top"
                              className="w-full h-8 px-2 rounded-xl bg-chrome text-[11.5px]"
                            />
                          </div>
                        )}

                        {onChangeAutonomyLevel && autonomyValue && (
                          <div className="space-y-1">
                            <label className="flex items-center gap-1 text-[11px] font-medium text-slate-400">
                              <Sparkles className="w-3 h-3 text-indigo-400 shrink-0" />
                              <span className="truncate">
                                {t("autonomy.levelLabel")}
                              </span>
                            </label>
                            <DarkSelect
                              value={autonomyValue}
                              options={autonomyOptions}
                              onChange={(val) =>
                                onChangeAutonomyLevel(val as AutonomyLevel)
                              }
                              dropdownWidth={160}
                              placement="top"
                              className="w-full h-8 px-2 rounded-xl bg-chrome text-[11.5px]"
                            />
                          </div>
                        )}
                      </div>
                      <p className="text-[10.5px] text-slate-500 leading-snug">
                        {t("autonomy.dualAxisHint")}
                      </p>
                    </div>
                  )}
              </div>,
              document.body
            )}
        </>
      );
    }
  );
