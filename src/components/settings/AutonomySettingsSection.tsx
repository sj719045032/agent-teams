import React from "react";
import {
  Check,
  Compass,
  Gauge,
  RefreshCw,
  Rocket,
  ShieldCheck,
  Sparkles,
} from "lucide-react";
import type { AutonomyLevel } from "../../types";
import { useI18n } from "../../i18n";

export const AUTONOMY_LEVELS: readonly AutonomyLevel[] = [
  "supervised",
  "milestone",
  "hands_free",
] as const;

export function clampVerifyRetries(value: number): number {
  if (!Number.isFinite(value)) return 2;
  return Math.min(5, Math.max(0, Math.round(value)));
}

export function clampOrchestratorHops(value: number): number {
  if (!Number.isFinite(value)) return 5;
  return Math.min(12, Math.max(1, Math.round(value)));
}

export function getAutonomyLevelLabelKey(level: AutonomyLevel) {
  switch (level) {
    case "supervised":
      return "autonomy.levelSupervised" as const;
    case "hands_free":
      return "autonomy.levelHandsFree" as const;
    default:
      return "autonomy.levelMilestone" as const;
  }
}

export function getAutonomyLevelDescKey(level: AutonomyLevel) {
  switch (level) {
    case "supervised":
      return "autonomy.levelSupervisedDesc" as const;
    case "hands_free":
      return "autonomy.levelHandsFreeDesc" as const;
    default:
      return "autonomy.levelMilestoneDesc" as const;
  }
}

export interface AutonomySettingsSectionProps {
  defaultAutonomyLevel: AutonomyLevel;
  maxAutoVerifyRetries: number;
  maxAutoOrchestratorHops: number;
  autoSettleStalledTools: boolean;
  density?: "compact" | "full";
  disabled?: boolean;
  onChangeAutonomyLevel: (level: AutonomyLevel) => void;
  onChangeMaxAutoVerifyRetries: (value: number) => void;
  onChangeMaxAutoOrchestratorHops: (value: number) => void;
  onChangeAutoSettleStalledTools: (value: boolean) => void;
}

/**
 * Single source of truth for global orchestration autonomy configuration.
 * Reused across SettingsModal (`PreferencesTab`, `density="full"`) and compact views.
 */
export const AutonomySettingsSection: React.FC<AutonomySettingsSectionProps> = ({
  defaultAutonomyLevel,
  maxAutoVerifyRetries,
  maxAutoOrchestratorHops,
  autoSettleStalledTools,
  density = "full",
  disabled = false,
  onChangeAutonomyLevel,
  onChangeMaxAutoVerifyRetries,
  onChangeMaxAutoOrchestratorHops,
  onChangeAutoSettleStalledTools,
}) => {
  const { t } = useI18n();
  const isCompact = density === "compact";

  const levelCards: Array<{
    value: AutonomyLevel;
    label: string;
    desc: string;
    icon: React.FC<{ className?: string }>;
    accent: "slate" | "indigo" | "emerald";
  }> = [
    {
      value: "supervised",
      label: t("autonomy.levelSupervised"),
      desc: t("autonomy.levelSupervisedDesc"),
      icon: Compass,
      accent: "slate",
    },
    {
      value: "milestone",
      label: t("autonomy.levelMilestone"),
      desc: t("autonomy.levelMilestoneDesc"),
      icon: ShieldCheck,
      accent: "indigo",
    },
    {
      value: "hands_free",
      label: t("autonomy.levelHandsFree"),
      desc: t("autonomy.levelHandsFreeDesc"),
      icon: Rocket,
      accent: "emerald",
    },
  ];

  const containerPad = isCompact ? "p-3 space-y-3" : "p-4 space-y-4";

  return (
    <section
      data-testid="autonomy-settings-section"
      data-density={density}
      className={`${containerPad} rounded-xl bg-tint-subtle border border-line-subtle`}
    >
      <div>
        <div className="flex items-center gap-1.5 text-[13px] font-medium text-slate-100">
          <Sparkles className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
          <span>{t("autonomy.sectionTitle")}</span>
        </div>
        <p className="text-[11px] text-slate-400 mt-0.5 leading-relaxed">
          {t("autonomy.dualAxisHint")}
        </p>
      </div>

      {/* 3-option Autonomy Level Selector */}
      <div className="space-y-1.5">
        <span className="text-[11.5px] font-medium text-slate-300 block">
          {t("autonomy.levelLabel")}
        </span>
        <div
          role="radiogroup"
          aria-label={t("autonomy.levelLabel")}
          className={`grid grid-cols-1 sm:grid-cols-3 ${
            isCompact ? "gap-1.5" : "gap-2"
          }`}
        >
          {levelCards.map((opt) => {
            const Icon = opt.icon;
            const active = defaultAutonomyLevel === opt.value;
            const activeClasses =
              opt.accent === "emerald"
                ? "bg-emerald-500/[0.12] border-emerald-400/45 text-emerald-100"
                : opt.accent === "indigo"
                ? "bg-indigo-500/[0.14] border-indigo-400/45 text-indigo-100"
                : "bg-sky-500/[0.12] border-sky-400/40 text-sky-100";
            const iconColor =
              opt.accent === "emerald"
                ? "text-emerald-400"
                : opt.accent === "indigo"
                ? "text-indigo-400"
                : "text-sky-400";

            return (
              <button
                key={opt.value}
                type="button"
                role="radio"
                aria-checked={active}
                disabled={disabled}
                onClick={() => onChangeAutonomyLevel(opt.value)}
                className={`text-left ${
                  isCompact ? "p-2" : "p-2.5"
                } rounded-xl border transition-all cursor-pointer disabled:opacity-50 ${
                  active
                    ? activeClasses
                    : "bg-field border-line-subtle text-slate-300 hover:border-line-strong hover:bg-tint-subtle"
                }`}
              >
                <div className="flex items-center justify-between gap-1">
                  <span className="inline-flex items-center gap-1.5 text-[12px] font-semibold">
                    <Icon className={`w-3.5 h-3.5 ${iconColor}`} />
                    {opt.label}
                  </span>
                  {active && (
                    <Check className="w-3.5 h-3.5 shrink-0 opacity-90" />
                  )}
                </div>
                <p className="text-[10.5px] text-slate-400 mt-1 leading-snug">
                  {opt.desc}
                </p>
              </button>
            );
          })}
        </div>
      </div>

      {/* Bounded Self-Heal & Continuation Budgets */}
      <div
        className={`grid grid-cols-1 sm:grid-cols-2 ${
          isCompact ? "gap-2.5" : "gap-4"
        }`}
      >
        <div>
          <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-200 mb-1">
            <RefreshCw className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
            <span>{t("autonomy.maxVerifyRetriesLabel")}</span>
          </label>
          <input
            type="number"
            min={0}
            max={5}
            disabled={disabled}
            aria-label={t("autonomy.maxVerifyRetriesLabel")}
            value={clampVerifyRetries(maxAutoVerifyRetries)}
            onChange={(e) =>
              onChangeMaxAutoVerifyRetries(
                clampVerifyRetries(Number(e.target.value))
              )
            }
            className="w-full h-8.5 bg-field text-slate-100 text-[12.5px] px-3 rounded-xl border border-line focus:outline-none focus:border-emerald-500/60 disabled:opacity-50"
          />
          {!isCompact && (
            <p className="text-[11px] text-slate-500 mt-1 leading-relaxed">
              {t("autonomy.maxVerifyRetriesHint")}
            </p>
          )}
        </div>

        <div>
          <label className="flex items-center gap-1.5 text-[12px] font-medium text-slate-200 mb-1">
            <Gauge className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
            <span>{t("autonomy.maxOrchestratorHopsLabel")}</span>
          </label>
          <input
            type="number"
            min={1}
            max={12}
            disabled={disabled}
            aria-label={t("autonomy.maxOrchestratorHopsLabel")}
            value={clampOrchestratorHops(maxAutoOrchestratorHops)}
            onChange={(e) =>
              onChangeMaxAutoOrchestratorHops(
                clampOrchestratorHops(Number(e.target.value))
              )
            }
            className="w-full h-8.5 bg-field text-slate-100 text-[12.5px] px-3 rounded-xl border border-line focus:outline-none focus:border-indigo-500/60 disabled:opacity-50"
          />
          {!isCompact && (
            <p className="text-[11px] text-slate-500 mt-1 leading-relaxed">
              {t("autonomy.maxOrchestratorHopsHint")}
            </p>
          )}
        </div>
      </div>

      {/* Auto-Settle Stalled Background Tools Toggle */}
      <button
        type="button"
        role="switch"
        disabled={disabled}
        aria-checked={autoSettleStalledTools}
        onClick={() => onChangeAutoSettleStalledTools(!autoSettleStalledTools)}
        className={`w-full text-left flex items-center justify-between gap-3 ${
          isCompact ? "p-2.5" : "p-3"
        } rounded-xl bg-field hover:bg-tint border border-line-subtle transition-colors cursor-pointer disabled:opacity-50`}
      >
        <div className="min-w-0">
          <p className="text-[12.5px] font-medium text-slate-100">
            {t("autonomy.autoSettleStalledLabel")}
          </p>
          <p className="text-[11px] text-slate-500 mt-0.5 leading-relaxed">
            {t("autonomy.autoSettleStalledDesc")}
          </p>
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
  );
};
