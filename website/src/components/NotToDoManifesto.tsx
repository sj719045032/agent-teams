import React from "react";
import { Ban } from "lucide-react";
import type { SiteCopy } from "../i18n";

interface NotToDoManifestoProps {
  manifesto: SiteCopy["manifesto"];
}

export const NotToDoManifesto: React.FC<NotToDoManifestoProps> = ({
  manifesto,
}) => {
  return (
    <section
      id="manifesto"
      className="relative scroll-mt-16 py-20 sm:py-28 border-t border-white/[0.05]"
    >
      <div className="max-w-6xl mx-auto px-5 sm:px-8">
        <div className="max-w-2xl mb-12 sm:mb-14">
          <p className="text-[12px] font-mono font-medium uppercase tracking-[0.2em] text-slate-400 mb-3">
            {manifesto.eyebrow}
          </p>
          <h2 className="text-3xl sm:text-4xl font-semibold tracking-tight text-white mb-4">
            {manifesto.title}
          </h2>
          <p className="text-[15.5px] leading-relaxed text-slate-300">
            {manifesto.subtitle}
          </p>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-4 sm:gap-5">
          {manifesto.items.map((item) => (
            <div
              key={item.title}
              className="rounded-2xl border border-white/[0.06] bg-[#0a0c13]/80 p-6 flex items-start gap-4 hover:border-white/[0.11] transition-colors"
            >
              <div
                className="w-9 h-9 rounded-xl bg-white/[0.04] border border-white/[0.08] flex items-center justify-center text-slate-300 shrink-0 mt-0.5"
                aria-hidden="true"
              >
                <Ban className="w-4 h-4" />
              </div>
              <div>
                <h3 className="text-[15.5px] font-semibold text-slate-100 mb-1.5">
                  {item.title}
                </h3>
                <p className="text-[13.5px] leading-relaxed text-slate-300">
                  {item.desc}
                </p>
              </div>
            </div>
          ))}
        </div>
      </div>
    </section>
  );
};
