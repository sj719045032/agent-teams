import React, { useEffect, useState } from "react";
import { Download, Globe, Menu, Star, X } from "lucide-react";
import { BatonLogo } from "./BatonLogo";
import { REPO_URL, type Locale, type SiteCopy } from "../i18n";

interface NavbarProps {
  locale: Locale;
  onToggleLocale: () => void;
  copy: SiteCopy["nav"];
  a11y: SiteCopy["a11y"];
  stars: number | null;
}

export const Navbar: React.FC<NavbarProps> = ({
  locale,
  onToggleLocale,
  copy,
  a11y,
  stars,
}) => {
  const [menuOpen, setMenuOpen] = useState(false);

  useEffect(() => {
    if (!menuOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setMenuOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [menuOpen]);

  const navLinks = [
    { href: "#workflow", label: copy.workflow },
    { href: "#features", label: copy.features },
    { href: "#security", label: copy.security },
    { href: "#manifesto", label: copy.manifesto },
  ];

  return (
    <header className="sticky top-0 z-50 border-b border-white/[0.06] bg-[#070910]/85 backdrop-blur-xl">
      <div className="max-w-6xl mx-auto px-4 sm:px-8 h-15 flex items-center justify-between gap-3">
        <a href="#" className="flex items-center gap-2.5 group shrink-0">
          <BatonLogo className="w-7 h-7 transition-transform duration-200 group-hover:scale-105 drop-shadow-[0_2px_10px_rgba(99,102,241,0.35)]" />
          <span className="text-[15.5px] font-semibold tracking-tight text-white">
            Baton
          </span>
        </a>

        <nav
          aria-label={a11y.primaryNav}
          className="hidden md:flex items-center gap-7 text-[13.5px] text-slate-300"
        >
          {navLinks.map((item) => (
            <a
              key={item.href}
              href={item.href}
              className="hover:text-white transition-colors"
            >
              {item.label}
            </a>
          ))}
        </nav>

        <div className="flex items-center gap-2 sm:gap-2.5 shrink-0">
          <button
            type="button"
            onClick={onToggleLocale}
            className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-slate-300 hover:text-white bg-white/[0.04] hover:bg-white/[0.08] border border-white/[0.07] transition-colors cursor-pointer"
            title={a11y.switchLocale}
            aria-label={a11y.switchLocale}
          >
            <Globe className="w-3.5 h-3.5 text-slate-400" aria-hidden="true" />
            <span>{locale === "zh" ? "EN" : "中文"}</span>
          </button>

          <a
            href={REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
            className="hidden sm:inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-slate-300 hover:text-white bg-white/[0.04] hover:bg-white/[0.08] border border-white/[0.07] transition-colors"
          >
            <Star className="w-3.5 h-3.5 text-amber-300" aria-hidden="true" />
            <span>GitHub</span>
            {stars !== null && stars > 0 && (
              <span className="text-slate-300 font-mono text-[11px]">
                {stars}
              </span>
            )}
          </a>

          <a
            href="#download"
            className="inline-flex items-center gap-1.5 px-3 sm:px-3.5 py-1.5 rounded-lg text-[12.5px] font-medium text-white bg-indigo-500 hover:bg-indigo-400 shadow-[0_0_20px_rgba(99,102,241,0.35)] transition-all"
          >
            <Download className="w-3.5 h-3.5" aria-hidden="true" />
            <span className="sm:hidden">{copy.downloadShort}</span>
            <span className="hidden sm:inline">{copy.download}</span>
          </a>

          <button
            type="button"
            onClick={() => setMenuOpen((prev) => !prev)}
            className="md:hidden inline-flex items-center justify-center w-9 h-9 rounded-lg text-slate-300 hover:text-white bg-white/[0.04] hover:bg-white/[0.08] border border-white/[0.07] transition-colors cursor-pointer"
            aria-expanded={menuOpen}
            aria-controls="mobile-nav"
            aria-label={menuOpen ? a11y.closeMenu : a11y.openMenu}
          >
            {menuOpen ? (
              <X className="w-4 h-4" aria-hidden="true" />
            ) : (
              <Menu className="w-4 h-4" aria-hidden="true" />
            )}
          </button>
        </div>
      </div>

      {/* Mobile Collapsible Navigation Drawer */}
      {menuOpen && (
        <nav
          id="mobile-nav"
          aria-label={a11y.mobileNav}
          className="md:hidden border-t border-white/[0.06] bg-[#0a0d16]/95 backdrop-blur-xl px-5 py-4 space-y-1"
        >
          {navLinks.map((item) => (
            <a
              key={item.href}
              href={item.href}
              onClick={() => setMenuOpen(false)}
              className="block px-3 py-2.5 rounded-xl text-[14.5px] font-medium text-slate-200 hover:text-white hover:bg-white/[0.06] transition-colors"
            >
              {item.label}
            </a>
          ))}
          <a
            href={REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
            onClick={() => setMenuOpen(false)}
            className="flex items-center justify-between px-3 py-2.5 rounded-xl text-[14.5px] font-medium text-slate-200 hover:text-white hover:bg-white/[0.06] transition-colors"
          >
            <span className="inline-flex items-center gap-2">
              <Star className="w-4 h-4 text-amber-300" aria-hidden="true" />
              <span>GitHub</span>
            </span>
            {stars !== null && stars > 0 && (
              <span className="text-slate-400 font-mono text-[12px]">
                {stars}
              </span>
            )}
          </a>
        </nav>
      )}
    </header>
  );
};
