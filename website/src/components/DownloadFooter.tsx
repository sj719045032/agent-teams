import React, { useEffect, useRef, useState } from "react";
import {
  ArrowUpRight,
  Check,
  Copy,
  Download,
  Info,
  Terminal,
} from "lucide-react";
import { BatonLogo } from "./BatonLogo";
import { RELEASES_URL, REPO_URL, type SiteCopy } from "../i18n";
import type { LatestReleaseInfo } from "../hooks/useLatestRelease";

interface DownloadFooterProps {
  download: SiteCopy["download"];
  footer: SiteCopy["footer"];
  release: LatestReleaseInfo;
}

const XATTR_CMD = 'xattr -cr "/Applications/Baton.app"';

function detectNonMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const ua = navigator.userAgent.toLowerCase();
  const isMac = ua.includes("macintosh") || ua.includes("mac os x");
  const isMobile =
    ua.includes("iphone") || ua.includes("ipad") || ua.includes("android");
  return !isMac && !isMobile;
}

export const DownloadFooter: React.FC<DownloadFooterProps> = ({
  download,
  footer,
  release,
}) => {
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">(
    "idle"
  );
  const [isNonMac] = useState<boolean>(detectNonMacPlatform);
  const timerRef = useRef<number | null>(null);
  const codeRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    };
  }, []);

  const scheduleReset = () => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
    }
    timerRef.current = window.setTimeout(() => {
      setCopyState("idle");
      timerRef.current = null;
    }, 2000);
  };

  const handleCopy = async () => {
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(XATTR_CMD);
        setCopyState("copied");
        scheduleReset();
        return;
      }
      // Graceful fallback for non-secure HTTP contexts
      const textarea = document.createElement("textarea");
      textarea.value = XATTR_CMD;
      textarea.style.position = "fixed";
      textarea.style.opacity = "0";
      document.body.appendChild(textarea);
      textarea.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(textarea);
      if (ok) {
        setCopyState("copied");
        scheduleReset();
        return;
      }
    } catch {
      // Fall through to manual selection hint
    }

    if (codeRef.current) {
      const range = document.createRange();
      range.selectNodeContents(codeRef.current);
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(range);
    }
    setCopyState("failed");
    scheduleReset();
  };

  return (
    <>
      <section
        id="download"
        className="relative scroll-mt-16 py-20 sm:py-28 border-t border-white/[0.05]"
      >
        <div className="max-w-4xl mx-auto px-5 sm:px-8">
          <div className="relative overflow-hidden rounded-3xl border border-indigo-500/25 bg-gradient-to-b from-indigo-500/[0.1] via-[#0c101b]/95 to-[#090c14] p-7 sm:p-12 text-center shadow-[0_24px_80px_rgba(79,70,229,0.18)]">
            {/* Subtle top glow */}
            <div
              aria-hidden="true"
              className="pointer-events-none absolute -top-24 left-1/2 -translate-x-1/2 w-[420px] h-[200px] rounded-full bg-indigo-500/25 blur-[80px]"
            />

            <div className="relative z-10 flex flex-col items-center">
              <BatonLogo className="w-16 h-16 mb-5 drop-shadow-[0_8px_24px_rgba(99,102,241,0.45)]" />

              <div className="inline-flex items-center gap-2 px-3 py-1 rounded-full bg-white/[0.05] border border-white/[0.1] text-[12px] font-mono text-indigo-300 mb-4">
                <span>{download.eyebrow}</span>
                <span className="text-slate-500" aria-hidden="true">·</span>
                <span>{release.version}</span>
              </div>

              <h2 className="text-3xl sm:text-4xl font-semibold tracking-tight text-white mb-4">
                {download.title}
              </h2>
              <p className="max-w-xl text-[15px] leading-relaxed text-slate-300 mb-8">
                {download.subtitle}
              </p>

              {/* Download CTAs */}
              <div className="flex flex-wrap items-center justify-center gap-3 mb-5">
                <a
                  href={release.appleSiliconUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-2 px-6 py-3 rounded-xl text-[14.5px] font-medium text-white bg-indigo-500 hover:bg-indigo-400 shadow-[0_0_32px_rgba(99,102,241,0.45)] transition-all"
                >
                  <Download className="w-4 h-4" aria-hidden="true" />
                  <span>{download.appleSilicon}</span>
                  <span className="text-[11.5px] font-mono text-indigo-100/85">
                    arm64
                  </span>
                </a>

                <a
                  href={release.intelUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-2 px-5 py-3 rounded-xl text-[14.5px] font-medium text-slate-200 hover:text-white bg-white/[0.06] hover:bg-white/[0.1] border border-white/[0.1] transition-colors"
                >
                  <Download
                    className="w-4 h-4 text-slate-300"
                    aria-hidden="true"
                  />
                  <span>{download.intelMac}</span>
                  <span className="text-[11.5px] font-mono text-slate-300">
                    x64
                  </span>
                </a>
              </div>

              <a
                href={RELEASES_URL}
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1 text-[13px] text-slate-300 hover:text-indigo-300 transition-colors mb-6"
              >
                <span>{download.allReleases}</span>
                <ArrowUpRight className="w-3.5 h-3.5" aria-hidden="true" />
              </a>

              {isNonMac && (
                <div className="w-full max-w-xl mb-6 rounded-xl border border-amber-400/20 bg-amber-500/[0.07] px-3.5 py-2.5 flex items-start gap-2 text-left text-[12.5px] text-amber-200/95">
                  <Info
                    className="w-4 h-4 text-amber-300 shrink-0 mt-0.5"
                    aria-hidden="true"
                  />
                  <span>{download.nonMacNotice}</span>
                </div>
              )}

              {/* Gatekeeper 1-line copy */}
              <div className="w-full max-w-xl rounded-2xl border border-white/[0.07] bg-[#070910]/85 p-4 text-left space-y-3">
                <p className="text-[12px] text-slate-300">
                  {download.gatekeeperNote}
                </p>
                <div className="flex items-center justify-between gap-2 rounded-xl bg-white/[0.03] border border-white/[0.07] px-3.5 py-2.5">
                  <div className="flex items-center gap-2 min-w-0 font-mono text-[12.5px] text-sky-300 overflow-x-auto">
                    <Terminal
                      className="w-3.5 h-3.5 text-slate-400 shrink-0"
                      aria-hidden="true"
                    />
                    <code ref={codeRef} className="whitespace-nowrap">
                      {XATTR_CMD}
                    </code>
                  </div>
                  <button
                    type="button"
                    onClick={handleCopy}
                    aria-live="polite"
                    className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-slate-200 hover:text-white bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.08] transition-colors shrink-0 cursor-pointer"
                  >
                    {copyState === "copied" ? (
                      <>
                        <Check
                          className="w-3.5 h-3.5 text-emerald-400"
                          aria-hidden="true"
                        />
                        <span className="text-emerald-300">
                          {download.copied}
                        </span>
                      </>
                    ) : copyState === "failed" ? (
                      <span className="text-amber-300">
                        {download.copyFailed}
                      </span>
                    ) : (
                      <>
                        <Copy
                          className="w-3.5 h-3.5 text-slate-300"
                          aria-hidden="true"
                        />
                        <span>{download.copy}</span>
                      </>
                    )}
                  </button>
                </div>

                <div className="pt-1 flex items-start gap-2 text-[12px] text-slate-300">
                  <span className="px-1.5 py-0.5 rounded bg-white/[0.06] text-slate-200 font-medium shrink-0">
                    {download.prereqLabel}
                  </span>
                  <span className="leading-relaxed">{download.prereqNote}</span>
                </div>
              </div>
            </div>
          </div>
        </div>
      </section>

      {/* Minimal Footer */}
      <footer className="border-t border-white/[0.06] py-10">
        <div className="max-w-6xl mx-auto px-5 sm:px-8 flex flex-col sm:flex-row items-center justify-between gap-4 text-[13px] text-slate-400">
          <div className="flex items-center gap-2.5 text-center sm:text-left">
            <BatonLogo className="w-5 h-5 shrink-0" />
            <span className="font-medium text-slate-200">Baton</span>
            <span className="text-slate-500" aria-hidden="true">·</span>
            <span>{footer.tagline}</span>
          </div>

          <div className="flex flex-wrap items-center justify-center gap-5">
            <span>{footer.license}</span>
            <a
              href={REPO_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="hover:text-white transition-colors"
            >
              GitHub
            </a>
            <a
              href={RELEASES_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="hover:text-white transition-colors"
            >
              {footer.releases}
            </a>
            <a
              href={`${REPO_URL}/blob/main/docs/ARCHITECTURE.md`}
              target="_blank"
              rel="noopener noreferrer"
              className="hover:text-white transition-colors"
            >
              {footer.architecture}
            </a>
          </div>
        </div>
      </footer>
    </>
  );
};
