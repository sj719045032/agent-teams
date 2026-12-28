import React, { useEffect, useState } from "react";
import { ArrowUpRight, Download, Sparkles } from "lucide-react";
import { COPY, REPO_URL, type Locale } from "./i18n";
import { useLatestRelease } from "./hooks/useLatestRelease";
import { Navbar } from "./components/Navbar";
import { InteractiveShowcase } from "./components/InteractiveShowcase";
import { BentoFeatures } from "./components/BentoFeatures";
import { ArchitectureAndSecurity } from "./components/ArchitectureAndSecurity";
import { NotToDoManifesto } from "./components/NotToDoManifesto";
import { DownloadFooter } from "./components/DownloadFooter";

const LOCALE_STORAGE_KEY = "baton_website_locale";

function getInitialLocale(): Locale {
  try {
    const saved = localStorage.getItem(LOCALE_STORAGE_KEY);
    if (saved === "zh" || saved === "en") {
      return saved;
    }
  } catch {
    // Ignore storage access errors
  }
  if (typeof navigator !== "undefined") {
    return navigator.language.toLowerCase().startsWith("zh") ? "zh" : "en";
  }
  return "zh";
}

export const App: React.FC = () => {
  const [locale, setLocale] = useState<Locale>(getInitialLocale);
  const release = useLatestRelease();
  const copy = COPY[locale];

  useEffect(() => {
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en";
    document.title = copy.meta.title;
    const descMeta = document.querySelector('meta[name="description"]');
    if (descMeta) {
      descMeta.setAttribute("content", copy.meta.description);
    }
    try {
      localStorage.setItem(LOCALE_STORAGE_KEY, locale);
    } catch {
      // Ignore storage access errors
    }
  }, [locale, copy.meta.title, copy.meta.description]);

  const toggleLocale = () => {
    setLocale((prev) => (prev === "zh" ? "en" : "zh"));
  };

  return (
    <div className="min-h-screen bg-[#070910] text-slate-100 antialiased selection:bg-indigo-500/35 selection:text-white">
      <a
        href="#main-content"
        className="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-[100] focus:px-4 focus:py-2 focus:rounded-lg focus:bg-indigo-600 focus:text-white focus:text-sm focus:font-medium focus:shadow-lg"
      >
        {copy.a11y.skipToContent}
      </a>

      <Navbar
        locale={locale}
        onToggleLocale={toggleLocale}
        copy={copy.nav}
        a11y={copy.a11y}
        stars={release.stars}
      />

      <main id="main-content" tabIndex={-1} className="outline-none">
        {/* Hero + Interactive Desktop Showcase */}
        <section className="relative overflow-hidden hero-spotlight pt-14 sm:pt-24 pb-20 sm:pb-28">
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-0 subtle-grid"
          />
          <div className="relative z-10 max-w-6xl mx-auto px-5 sm:px-8">
            <div className="max-w-3xl mx-auto text-center">
              <div className="inline-flex items-center gap-2 px-3.5 py-1.5 rounded-full bg-indigo-500/10 border border-indigo-400/25 text-[12.5px] font-medium text-indigo-200 mb-6">
                <Sparkles className="w-3.5 h-3.5 text-sky-300" aria-hidden="true" />
                <span>{copy.hero.badge}</span>
                <span className="text-indigo-400/60" aria-hidden="true">·</span>
                <span className="font-mono text-[11.5px] text-sky-300">
                  {release.version}
                </span>
              </div>

              <h1 className="text-4xl sm:text-6xl font-semibold tracking-tight leading-[1.12] text-white mb-6">
                <span className="block">{copy.hero.titleLine1}</span>
                <span className="block bg-gradient-to-r from-indigo-300 via-sky-200 to-indigo-300 bg-clip-text text-transparent">
                  {copy.hero.titleLine2}
                </span>
              </h1>

              <p className="max-w-2xl mx-auto text-[16px] sm:text-[17.5px] leading-relaxed text-slate-300/95 mb-8">
                {copy.hero.subtitle}
              </p>

              <div className="flex flex-wrap items-center justify-center gap-3.5 mb-6">
                <a
                  href="#download"
                  className="inline-flex items-center gap-2 px-6 py-3 rounded-xl text-[14.5px] font-medium text-white bg-indigo-500 hover:bg-indigo-400 shadow-[0_0_32px_rgba(99,102,241,0.45)] transition-all"
                >
                  <Download className="w-4 h-4" aria-hidden="true" />
                  <span>{copy.hero.downloadMac}</span>
                </a>

                <a
                  href={REPO_URL}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1.5 px-5 py-3 rounded-xl text-[14.5px] font-medium text-slate-200 hover:text-white bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.1] transition-colors"
                >
                  <span>{copy.hero.viewGithub}</span>
                  <ArrowUpRight className="w-4 h-4 text-slate-400" aria-hidden="true" />
                </a>
              </div>

              <p className="text-[12.5px] text-slate-400 font-mono">
                {copy.hero.meta}
              </p>
            </div>

            <InteractiveShowcase
              tabs={copy.hero.scenarioTabs}
              showcase={copy.showcase}
              tablistLabel={copy.a11y.scenarioTabs}
            />
          </div>
        </section>

        <BentoFeatures
          beforeAfter={copy.beforeAfter}
          bento={copy.bento}
        />

        <ArchitectureAndSecurity security={copy.security} />

        <NotToDoManifesto manifesto={copy.manifesto} />

        <DownloadFooter
          download={copy.download}
          footer={copy.footer}
          release={release}
        />
      </main>
    </div>
  );
};

export default App;
