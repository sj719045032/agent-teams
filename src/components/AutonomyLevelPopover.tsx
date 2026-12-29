import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  CheckCircle2,
  ChevronDown,
  Compass,
  Rocket,
  ShieldCheck,
} from "lucide-react";
import type { AutonomyLevel } from "../types";
import { useI18n } from "../i18n";
import {
  getAutonomyLevelDescKey,
  getAutonomyLevelLabelKey,
} from "./settings/AutonomySettingsSection";

export interface AutonomyLevelPopoverProps {
  value: AutonomyLevel;
  disabled?: boolean;
  onChange: (level: AutonomyLevel) => void;
}

const LEVEL_META: Record<
  AutonomyLevel,
  {
    icon: React.FC<{ className?: string }>;
    badgeClass: string;
    iconClass: string;
    activeOpenClass: string;
    optionActiveClass: string;
  }
> = {
  supervised: {
    icon: Compass,
    badgeClass: "bg-sky-500/16 text-sky-200",
    iconClass: "text-sky-400",
    activeOpenClass: "bg-sky-500/15 border-sky-400/50 text-slate-100",
    optionActiveClass: "bg-sky-500/16 border-sky-400/40 text-sky-100",
  },
  milestone: {
    icon: ShieldCheck,
    badgeClass: "bg-indigo-500/18 text-indigo-200",
    iconClass: "text-indigo-400",
    activeOpenClass: "bg-indigo-500/15 border-indigo-400/50 text-slate-100",
    optionActiveClass: "bg-indigo-500/18 border-indigo-400/40 text-indigo-100",
  },
  hands_free: {
    icon: Rocket,
    badgeClass: "bg-emerald-500/18 text-emerald-200",
    iconClass: "text-emerald-400",
    activeOpenClass: "bg-emerald-500/15 border-emerald-400/50 text-slate-100",
    optionActiveClass: "bg-emerald-500/16 border-emerald-400/40 text-emerald-100",
  },
};

export const AutonomyLevelPopover: React.FC<AutonomyLevelPopoverProps> =
  React.memo(({ value, disabled = false, onChange }) => {
    const { t } = useI18n();
    const [open, setOpen] = useState(false);
    const [pos, setPos] = useState<{ bottom: number; left: number } | null>(
      null
    );

    const triggerRef = useRef<HTMLButtonElement>(null);
    const panelRef = useRef<HTMLDivElement>(null);

    const currentLabel = t(getAutonomyLevelLabelKey(value));
    const currentDesc = t(getAutonomyLevelDescKey(value));
    const meta = LEVEL_META[value] ?? LEVEL_META.milestone;
    const ActiveIcon = meta.icon;

    const computePos = () => {
      const btn = triggerRef.current;
      if (!btn) return;
      const rect = btn.getBoundingClientRect();
      const panelWidth = 304;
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
        setOpen(false);
      };
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") {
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

    const options: Array<{
      value: AutonomyLevel;
      label: string;
      desc: string;
    }> = [
      {
        value: "supervised",
        label: t("autonomy.levelSupervised"),
        desc: t("autonomy.levelSupervisedDesc"),
      },
      {
        value: "milestone",
        label: t("autonomy.levelMilestone"),
        desc: t("autonomy.levelMilestoneDesc"),
      },
      {
        value: "hands_free",
        label: t("autonomy.levelHandsFree"),
        desc: t("autonomy.levelHandsFreeDesc"),
      },
    ];

    return (
      <>
        <button
          ref={triggerRef}
          type="button"
          disabled={disabled}
          data-testid="composer-autonomy-toggle"
          aria-expanded={open}
          aria-haspopup="listbox"
          onClick={toggleOpen}
          title={t("autonomy.composerTooltip", {
            level: currentLabel,
            desc: currentDesc,
          })}
          className={`inline-flex items-center gap-1.5 h-7 pl-1.5 pr-2 rounded-lg text-[11.5px] border transition-colors cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
            open
              ? meta.activeOpenClass
              : "bg-tint hover:bg-white/[0.085] border-line text-slate-200"
          }`}
        >
          <span
            className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10px] font-semibold shrink-0 ${meta.badgeClass}`}
          >
            <ActiveIcon className="w-2.5 h-2.5" />
            <span>{t("autonomy.pillPrefix")}</span>
          </span>
          <span className="sr-only">: </span>
          <span className="text-[11.5px] font-medium text-slate-100 whitespace-nowrap">
            {currentLabel}
          </span>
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
              role="listbox"
              aria-label={t("autonomy.levelLabel")}
              style={{
                position: "fixed",
                bottom: pos.bottom,
                left: pos.left,
                width: 304,
              }}
              className="z-[9990] rounded-2xl bg-elevated border border-line-strong shadow-[0_18px_48px_rgba(0,0,0,0.75)] overflow-hidden text-slate-200"
            >
              <div className="px-3.5 py-2.5 border-b border-line-subtle bg-card-header">
                <p className="text-[12px] font-semibold text-slate-100">
                  {t("autonomy.levelLabel")}
                </p>
                <p className="text-[10.5px] text-slate-400 mt-0.5 leading-snug">
                  {t("autonomy.dualAxisHint")}
                </p>
              </div>
              <div className="p-2 space-y-1">
                {options.map((opt) => {
                  const active = value === opt.value;
                  const optMeta = LEVEL_META[opt.value];
                  const OptIcon = optMeta.icon;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      role="option"
                      aria-selected={active}
                      onClick={() => {
                        onChange(opt.value);
                        setOpen(false);
                      }}
                      className={`w-full text-left px-2.5 py-2 rounded-xl border transition-colors cursor-pointer ${
                        active
                          ? optMeta.optionActiveClass
                          : "bg-tint-subtle hover:bg-tint border-transparent text-slate-200"
                      }`}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="inline-flex items-center gap-1.5 text-[12px] font-medium">
                          <OptIcon className={`w-3.5 h-3.5 ${optMeta.iconClass}`} />
                          <span>{opt.label}</span>
                        </span>
                        {active && (
                          <CheckCircle2 className="w-3.5 h-3.5 opacity-90 shrink-0" />
                        )}
                      </div>
                      <p className="text-[10.5px] text-slate-400 mt-0.5 leading-snug">
                        {opt.desc}
                      </p>
                    </button>
                  );
                })}
              </div>
            </div>,
            document.body
          )}
      </>
    );
  });
