import React from "react";
import {
  Archive,
  ArrowRight,
  Check,
  Compass,
  Cpu,
  Gauge,
  Layers,
  ShieldAlert,
  Sparkles,
  Terminal,
  Users,
  Workflow,
  X,
} from "lucide-react";
import type { SiteCopy } from "../i18n";

interface BentoFeaturesProps {
  beforeAfter: SiteCopy["beforeAfter"];
  bento: SiteCopy["bento"];
}

export const BentoFeatures: React.FC<BentoFeaturesProps> = ({
  beforeAfter,
  bento,
}) => {
  return (
    <>
      {/* Before vs After Section */}
      <section id="workflow" className="relative scroll-mt-16 py-20 sm:py-28">
        <div className="max-w-6xl mx-auto px-5 sm:px-8">
          <div className="max-w-2xl mx-auto text-center mb-12 sm:mb-14">
            <p className="text-[12px] font-mono font-medium uppercase tracking-[0.2em] text-indigo-400 mb-3">
              {beforeAfter.eyebrow}
            </p>
            <h2 className="text-3xl sm:text-4xl font-semibold tracking-tight text-white">
              {beforeAfter.title}
            </h2>
          </div>

          <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
            {/* Before Card */}
            <div className="rounded-2xl border border-white/[0.07] bg-[#0b0d14]/80 p-6 sm:p-8 flex flex-col">
              <div className="flex items-center justify-between gap-3 mb-6">
                <div className="inline-flex items-center gap-2 text-[14px] font-medium text-slate-200">
                  <span
                    className="w-7 h-7 rounded-lg bg-rose-500/10 border border-rose-500/20 flex items-center justify-center text-rose-400 shrink-0"
                    aria-hidden="true"
                  >
                    <ShieldAlert className="w-4 h-4" />
                  </span>
                  <span>{beforeAfter.beforeTitle}</span>
                </div>
                <span className="text-[11px] font-mono uppercase tracking-wider text-slate-400 shrink-0">
                  {beforeAfter.beforeBadge}
                </span>
              </div>

              <ul className="space-y-4 flex-1">
                {beforeAfter.beforeItems.map((item) => (
                  <li
                    key={item}
                    className="flex items-start gap-3 text-[14px] leading-relaxed text-slate-300"
                  >
                    <span
                      className="mt-0.5 w-5 h-5 rounded-full bg-rose-500/10 border border-rose-500/20 flex items-center justify-center shrink-0"
                      aria-hidden="true"
                    >
                      <X className="w-3 h-3 text-rose-400" />
                    </span>
                    <span>{item}</span>
                  </li>
                ))}
              </ul>
            </div>

            {/* After Card */}
            <div className="relative rounded-2xl border border-indigo-500/25 bg-gradient-to-b from-indigo-500/[0.08] via-[#0c101b]/90 to-[#0a0d16]/90 p-6 sm:p-8 flex flex-col shadow-[0_12px_40px_rgba(79,70,229,0.12)]">
              <div className="flex items-center justify-between gap-3 mb-6">
                <div className="inline-flex items-center gap-2 text-[14px] font-medium text-white">
                  <span
                    className="w-7 h-7 rounded-lg bg-indigo-500/20 border border-indigo-400/30 flex items-center justify-center text-indigo-300 shrink-0"
                    aria-hidden="true"
                  >
                    <Sparkles className="w-4 h-4" />
                  </span>
                  <span>{beforeAfter.afterTitle}</span>
                </div>
                <span className="text-[11px] font-mono uppercase tracking-wider text-indigo-300 shrink-0">
                  {beforeAfter.afterBadge}
                </span>
              </div>

              <ul className="space-y-4 flex-1">
                {beforeAfter.afterItems.map((item) => (
                  <li
                    key={item}
                    className="flex items-start gap-3 text-[14px] leading-relaxed text-slate-200"
                  >
                    <span
                      className="mt-0.5 w-5 h-5 rounded-full bg-emerald-500/15 border border-emerald-400/30 flex items-center justify-center shrink-0"
                      aria-hidden="true"
                    >
                      <Check className="w-3 h-3 text-emerald-400" />
                    </span>
                    <span>{item}</span>
                  </li>
                ))}
              </ul>
            </div>
          </div>
        </div>
      </section>

      {/* Bento Core Capabilities */}
      <section
        id="features"
        className="relative scroll-mt-16 py-20 sm:py-28 border-t border-white/[0.05]"
      >
        <div className="max-w-6xl mx-auto px-5 sm:px-8">
          <div className="max-w-2xl mb-12 sm:mb-14">
            <p className="text-[12px] font-mono font-medium uppercase tracking-[0.2em] text-sky-400 mb-3">
              {bento.eyebrow}
            </p>
            <h2 className="text-3xl sm:text-4xl font-semibold tracking-tight text-white mb-4">
              {bento.title}
            </h2>
            <p className="text-[15.5px] leading-relaxed text-slate-300">
              {bento.subtitle}
            </p>
          </div>

          <div className="grid grid-cols-1 md:grid-cols-12 gap-5">
            {/* Card 1: Multi-CLI & Handoff (7 cols) */}
            <div className="md:col-span-7 glass-card rounded-2xl p-6 sm:p-7 flex flex-col justify-between gap-6">
              <div>
                <div
                  className="w-10 h-10 rounded-xl bg-indigo-500/15 border border-indigo-400/25 flex items-center justify-center text-indigo-300 mb-4"
                  aria-hidden="true"
                >
                  <Cpu className="w-5 h-5" />
                </div>
                <h3 className="text-[18px] font-semibold text-white mb-2">
                  {bento.cards.enginesTitle}
                </h3>
                <p className="text-[14px] leading-relaxed text-slate-300">
                  {bento.cards.enginesDesc}
                </p>
              </div>

              {/* Mini Visual: Engine Handoff Pipeline (flex-wrap prevents narrow-screen overflow) */}
              <div className="rounded-xl border border-white/[0.06] bg-[#070910]/80 p-3.5 flex flex-wrap items-center justify-between gap-2.5 text-[12px] font-mono">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="px-2.5 py-1 rounded-md bg-sky-500/15 border border-sky-400/25 text-sky-300 whitespace-nowrap">
                    agy · acp
                  </span>
                  <ArrowRight
                    className="w-3.5 h-3.5 text-slate-500 shrink-0"
                    aria-hidden="true"
                  />
                  <span className="px-2.5 py-1 rounded-md bg-violet-500/15 border border-violet-400/25 text-violet-300 whitespace-nowrap">
                    claude · stdio
                  </span>
                  <ArrowRight
                    className="w-3.5 h-3.5 text-slate-500 shrink-0"
                    aria-hidden="true"
                  />
                  <span className="px-2.5 py-1 rounded-md bg-emerald-500/15 border border-emerald-400/25 text-emerald-300 whitespace-nowrap">
                    codex · app-server
                  </span>
                </div>
                <span className="text-[11px] text-slate-400">
                  {bento.cards.enginesVisualNote}
                </span>
              </div>
            </div>

            {/* Card 2: Cross-Engine Teams & Native Swarm (5 cols) */}
            <div className="md:col-span-5 glass-card rounded-2xl p-6 sm:p-7 flex flex-col justify-between gap-6">
              <div>
                <div
                  className="w-10 h-10 rounded-xl bg-violet-500/15 border border-violet-400/25 flex items-center justify-center text-violet-300 mb-4"
                  aria-hidden="true"
                >
                  <Users className="w-5 h-5" />
                </div>
                <h3 className="text-[18px] font-semibold text-white mb-2">
                  {bento.cards.teamsTitle}
                </h3>
                <p className="text-[14px] leading-relaxed text-slate-300">
                  {bento.cards.teamsDesc}
                </p>
              </div>

              <div className="rounded-xl border border-white/[0.06] bg-[#070910]/80 p-3.5 space-y-2 text-[12px] font-mono">
                <div className="flex flex-wrap items-center justify-between gap-2 text-slate-200">
                  <span>
                    <span className="text-indigo-400">@coder</span> →{" "}
                    <span className="text-sky-400">@reviewer</span>
                  </span>
                  <span className="text-[10.5px] px-2 py-0.5 rounded bg-emerald-500/15 text-emerald-300">
                    {bento.cards.teamsGuardBadge}
                  </span>
                </div>
                <div className="text-[11px] text-slate-400">
                  {bento.cards.teamsVisualNote}
                </div>
              </div>
            </div>

            {/* Card 3: Hardware-Adaptive Concurrency, DAG & PR Delivery (5 cols) */}
            <div className="md:col-span-5 glass-card rounded-2xl p-6 sm:p-7 flex flex-col justify-between gap-6">
              <div>
                <div
                  className="w-10 h-10 rounded-xl bg-emerald-500/15 border border-emerald-400/25 flex items-center justify-center text-emerald-300 mb-4"
                  aria-hidden="true"
                >
                  <Workflow className="w-5 h-5" />
                </div>
                <h3 className="text-[18px] font-semibold text-white mb-2">
                  {bento.cards.schedulerTitle}
                </h3>
                <p className="text-[14px] leading-relaxed text-slate-300">
                  {bento.cards.schedulerDesc}
                </p>
              </div>

              <div className="rounded-xl border border-white/[0.06] bg-[#070910]/80 p-3.5 space-y-2 text-[12px] font-mono">
                <div className="flex flex-wrap items-center justify-between gap-2 text-slate-200">
                  <span className="inline-flex items-center gap-1.5">
                    <Gauge
                      className="w-3.5 h-3.5 text-emerald-400 shrink-0"
                      aria-hidden="true"
                    />
                    <span>{bento.cards.schedulerPoolLabel}</span>
                  </span>
                  <span className="text-[10.5px] px-2 py-0.5 rounded bg-emerald-500/15 text-emerald-300 shrink-0">
                    {bento.cards.schedulerDagBadge}
                  </span>
                </div>
                <div className="text-[11px] text-slate-400">
                  {bento.cards.schedulerPipelineNote}
                </div>
              </div>
            </div>

            {/* Card 4: General Workspace & Plan Elevation (7 cols) */}
            <div className="md:col-span-7 glass-card rounded-2xl p-6 sm:p-7 flex flex-col justify-between gap-6">
              <div>
                <div
                  className="w-10 h-10 rounded-xl bg-sky-500/15 border border-sky-400/25 flex items-center justify-center text-sky-300 mb-4"
                  aria-hidden="true"
                >
                  <Compass className="w-5 h-5" />
                </div>
                <h3 className="text-[18px] font-semibold text-white mb-2">
                  {bento.cards.workspaceTitle}
                </h3>
                <p className="text-[14px] leading-relaxed text-slate-300">
                  {bento.cards.workspaceDesc}
                </p>
              </div>

              <div className="rounded-xl border border-white/[0.06] bg-[#070910]/80 p-3.5 flex flex-wrap items-center justify-between gap-2 text-[12px]">
                <span className="font-mono text-slate-300 break-all">
                  ~/.baton/workspace/research-e2a1/
                </span>
                <div className="flex flex-wrap items-center gap-2">
                  <span className="px-2.5 py-1 rounded-md bg-white/[0.04] border border-white/[0.07] text-slate-300 text-[11.5px]">
                    {bento.cards.workspaceActionPlace}
                  </span>
                  <span className="px-2.5 py-1 rounded-md bg-indigo-500/15 border border-indigo-400/25 text-indigo-200 text-[11.5px]">
                    {bento.cards.workspaceActionBranch}
                  </span>
                </div>
              </div>
            </div>

            {/* Card 5: Extensible `/` Skills (6 cols) */}
            <div className="md:col-span-6 glass-card rounded-2xl p-6 sm:p-7 flex flex-col justify-between gap-6">
              <div>
                <div
                  className="w-10 h-10 rounded-xl bg-amber-500/15 border border-amber-400/25 flex items-center justify-center text-amber-300 mb-4"
                  aria-hidden="true"
                >
                  <Terminal className="w-5 h-5" />
                </div>
                <h3 className="text-[18px] font-semibold text-white mb-2">
                  {bento.cards.skillsTitle}
                </h3>
                <p className="text-[14px] leading-relaxed text-slate-300">
                  {bento.cards.skillsDesc}
                </p>
              </div>

              <div className="flex flex-wrap gap-2 font-mono text-[12px]">
                {["/team", "/swarm", "/audit", "/status", "/clean"].map(
                  (cmd) => (
                    <span
                      key={cmd}
                      className="px-2.5 py-1 rounded-lg bg-white/[0.04] border border-white/[0.08] text-slate-200"
                    >
                      {cmd}
                    </span>
                  )
                )}
                <span className="px-2.5 py-1 rounded-lg bg-indigo-500/10 border border-indigo-400/20 text-indigo-300">
                  + ~/.baton/skills/
                </span>
              </div>
            </div>

            {/* Card 6: Compaction, Silent Archive & Recall (6 cols) */}
            <div className="md:col-span-6 glass-card rounded-2xl p-6 sm:p-7 flex flex-col justify-between gap-6">
              <div>
                <div
                  className="w-10 h-10 rounded-xl bg-cyan-500/15 border border-cyan-400/25 flex items-center justify-center text-cyan-300 mb-4"
                  aria-hidden="true"
                >
                  <Archive className="w-5 h-5" />
                </div>
                <h3 className="text-[18px] font-semibold text-white mb-2">
                  {bento.cards.memoryTitle}
                </h3>
                <p className="text-[14px] leading-relaxed text-slate-300">
                  {bento.cards.memoryDesc}
                </p>
              </div>

              <div className="rounded-xl border border-white/[0.06] bg-[#070910]/80 p-3.5 space-y-2 text-[12px]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 text-slate-200">
                    <Layers
                      className="w-3.5 h-3.5 text-cyan-400 shrink-0"
                      aria-hidden="true"
                    />
                    <span>{bento.cards.memoryTriggerLabel}</span>
                  </span>
                  <span className="font-mono text-[11px] px-2 py-0.5 rounded bg-cyan-500/15 border border-cyan-400/25 text-cyan-300 shrink-0">
                    {bento.cards.memorySummaryBadge}
                  </span>
                </div>
                <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-slate-400">
                  <span>{bento.cards.memoryArchiveNote}</span>
                  <span className="font-mono text-slate-300">SQLite</span>
                </div>
              </div>
            </div>
          </div>
        </div>
      </section>
    </>
  );
};
