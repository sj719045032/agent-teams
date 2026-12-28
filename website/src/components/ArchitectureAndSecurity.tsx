import React from "react";
import { Check, Lock, Shield, ShieldCheck, Slash, Sparkles } from "lucide-react";
import type { SiteCopy } from "../i18n";

interface ArchitectureAndSecurityProps {
  security: SiteCopy["security"];
}

export const ArchitectureAndSecurity: React.FC<ArchitectureAndSecurityProps> = ({
  security,
}) => {
  const planeStyles = [
    {
      icon: ShieldCheck,
      accent: "from-indigo-500/50 via-indigo-400/20 to-transparent",
      iconBox: "bg-indigo-500/15 border-indigo-400/25 text-indigo-300",
      badge: "bg-indigo-500/15 text-indigo-300 border-indigo-400/25",
    },
    {
      icon: Sparkles,
      accent: "from-sky-500/50 via-sky-400/20 to-transparent",
      iconBox: "bg-sky-500/15 border-sky-400/25 text-sky-300",
      badge: "bg-sky-500/15 text-sky-300 border-sky-400/25",
    },
    {
      icon: Lock,
      accent: "from-emerald-500/50 via-emerald-400/20 to-transparent",
      iconBox: "bg-emerald-500/15 border-emerald-400/25 text-emerald-300",
      badge: "bg-emerald-500/15 text-emerald-300 border-emerald-400/25",
    },
  ];

  const renderCell = (state: "allow" | "prompt" | "block") => {
    if (state === "allow") {
      return (
        <span
          aria-label={security.legend.allow}
          title={security.legend.allow}
          className="inline-flex items-center justify-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-emerald-500/12 text-emerald-300 border border-emerald-500/25 whitespace-nowrap"
        >
          <Check className="w-3 h-3 shrink-0" aria-hidden="true" />
          <span className="sm:hidden">{security.shortLegend.allow}</span>
          <span className="hidden sm:inline">{security.legend.allow}</span>
        </span>
      );
    }
    if (state === "prompt") {
      return (
        <span
          aria-label={security.legend.prompt}
          title={security.legend.prompt}
          className="inline-flex items-center justify-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-amber-500/12 text-amber-300 border border-amber-500/25 whitespace-nowrap"
        >
          <Shield className="w-3 h-3 shrink-0" aria-hidden="true" />
          <span className="sm:hidden">{security.shortLegend.prompt}</span>
          <span className="hidden sm:inline">{security.legend.prompt}</span>
        </span>
      );
    }
    return (
      <span
        aria-label={security.legend.block}
        title={security.legend.block}
        className="inline-flex items-center justify-center gap-1 px-2.5 py-1 rounded-full text-[11.5px] font-medium bg-rose-500/12 text-rose-300 border border-rose-500/25 whitespace-nowrap"
      >
        <Slash className="w-3 h-3 shrink-0" aria-hidden="true" />
        <span className="sm:hidden">{security.shortLegend.block}</span>
        <span className="hidden sm:inline">{security.legend.block}</span>
      </span>
    );
  };

  return (
    <section
      id="security"
      className="relative scroll-mt-16 py-20 sm:py-28 border-t border-white/[0.05]"
    >
      <div className="max-w-6xl mx-auto px-5 sm:px-8">
        <div className="max-w-2xl mb-12 sm:mb-14">
          <p className="text-[12px] font-mono font-medium uppercase tracking-[0.2em] text-emerald-400 mb-3">
            {security.eyebrow}
          </p>
          <h2 className="text-3xl sm:text-4xl font-semibold tracking-tight text-white mb-4">
            {security.title}
          </h2>
          <p className="text-[15.5px] leading-relaxed text-slate-300">
            {security.subtitle}
          </p>
        </div>

        {/* 3-Plane Physical Isolation Cards */}
        <div className="grid grid-cols-1 md:grid-cols-3 gap-5 mb-8">
          {security.planes.map((plane, idx) => {
            const style = planeStyles[idx] ?? planeStyles[0];
            const Icon = style.icon;
            return (
              <div
                key={plane.name}
                className="relative overflow-hidden glass-card rounded-2xl p-6 flex flex-col gap-4"
              >
                <div
                  aria-hidden="true"
                  className={`absolute inset-x-0 top-0 h-[2px] bg-gradient-to-r ${style.accent}`}
                />
                <div className="flex items-center justify-between gap-2">
                  <div
                    className={`w-9 h-9 rounded-xl border flex items-center justify-center ${style.iconBox}`}
                    aria-hidden="true"
                  >
                    <Icon className="w-4.5 h-4.5" />
                  </div>
                  <span
                    className={`px-2.5 py-0.5 rounded-full text-[11px] font-mono border ${style.badge}`}
                  >
                    {plane.badge}
                  </span>
                </div>
                <div>
                  <h3 className="text-[16px] font-semibold text-white mb-2">
                    {plane.name}
                  </h3>
                  <p className="text-[13.5px] leading-relaxed text-slate-300">
                    {plane.desc}
                  </p>
                </div>
              </div>
            );
          })}
        </div>

        {/* Unified 4-Mode Permission Matrix */}
        <div className="rounded-2xl border border-white/[0.08] bg-[#0b0e15]/90 overflow-hidden shadow-[0_16px_48px_rgba(0,0,0,0.45)]">
          <div className="px-5 sm:px-7 py-4 border-b border-white/[0.06] flex flex-wrap items-center justify-between gap-3">
            <h3 className="text-[15px] font-semibold text-white">
              {security.matrixTitle}
            </h3>
            <div className="flex flex-wrap items-center gap-3 text-[11.5px] text-slate-300">
              <span className="inline-flex items-center gap-1.5">
                <span
                  className="w-2 h-2 rounded-full bg-emerald-400"
                  aria-hidden="true"
                />
                {security.legend.allow}
              </span>
              <span className="inline-flex items-center gap-1.5">
                <span
                  className="w-2 h-2 rounded-full bg-amber-400"
                  aria-hidden="true"
                />
                {security.legend.prompt}
              </span>
              <span className="inline-flex items-center gap-1.5">
                <span
                  className="w-2 h-2 rounded-full bg-rose-400"
                  aria-hidden="true"
                />
                {security.legend.block}
              </span>
            </div>
          </div>

          <div className="overflow-x-auto">
            <table className="w-full min-w-[540px] text-left border-collapse">
              <thead>
                <tr className="border-b border-white/[0.06] bg-white/[0.015] text-[12px] font-mono text-slate-300">
                  <th
                    scope="col"
                    className="py-3.5 px-5 sm:px-7 font-medium w-[40%]"
                  >
                    {security.matrixTierHeader}
                  </th>
                  {security.matrixModes.map((mode) => (
                    <th
                      key={mode}
                      scope="col"
                      className="py-3.5 px-3 sm:px-4 text-center font-medium"
                    >
                      {mode}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody className="divide-y divide-white/[0.05]">
                {security.matrixRows.map((row) => (
                  <tr
                    key={row.tier}
                    className="hover:bg-white/[0.02] transition-colors"
                  >
                    <th scope="row" className="py-4 px-5 sm:px-7 font-normal">
                      <div className="text-[13.5px] font-medium text-slate-100">
                        {row.tier}
                      </div>
                      <div className="text-[12px] text-slate-400 mt-0.5">
                        {row.desc}
                      </div>
                    </th>
                    {row.cells.map((cell, idx) => (
                      <td
                        key={`${row.tier}-${security.matrixModes[idx]}`}
                        className="py-4 px-3 sm:px-4 text-center"
                      >
                        {renderCell(cell)}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      </div>
    </section>
  );
};
