import React, { useRef, useState } from "react";
import {
  ArrowUp,
  CheckCircle2,
  ChevronDown,
  Eye,
  FileDiff,
  FileText,
  FolderGit2,
  GitBranch,
  GitPullRequest,
  HelpCircle,
  Minimize2,
  Moon,
  Paperclip,
  RotateCcw,
  Settings,
  ShieldCheck,
  Sparkles,
  Square,
  Sun,
  Terminal,
  Users,
} from "lucide-react";
import { BatonLogo } from "./BatonLogo";
import type { SiteCopy } from "../i18n";

type ScenarioId = "parallel" | "team" | "research" | "pr";
type PreviewTheme = "dark" | "light";

interface InteractiveShowcaseProps {
  tabs: SiteCopy["hero"]["scenarioTabs"];
  showcase: SiteCopy["showcase"];
  tablistLabel: string;
}

export const InteractiveShowcase: React.FC<InteractiveShowcaseProps> = ({
  tabs,
  showcase,
  tablistLabel,
}) => {
  const [active, setActive] = useState<ScenarioId>("parallel");
  const [previewTheme, setPreviewTheme] = useState<PreviewTheme>("dark");
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const isLight = previewTheme === "light";

  const handleTabKeyDown = (
    e: React.KeyboardEvent<HTMLButtonElement>,
    index: number
  ) => {
    let nextIdx: number | null = null;
    if (e.key === "ArrowRight") {
      nextIdx = (index + 1) % tabs.length;
    } else if (e.key === "ArrowLeft") {
      nextIdx = (index - 1 + tabs.length) % tabs.length;
    } else if (e.key === "Home") {
      nextIdx = 0;
    } else if (e.key === "End") {
      nextIdx = tabs.length - 1;
    }
    if (nextIdx !== null) {
      e.preventDefault();
      const target = tabs[nextIdx];
      setActive(target.id);
      tabRefs.current[nextIdx]?.focus();
    }
  };

  const activeStatusBadge = (() => {
    switch (active) {
      case "parallel":
        return {
          label: showcase.topbar.parallelStatus,
          dotClass: "bg-sky-400 status-pulse",
          pillClass: isLight
            ? "bg-sky-500/12 text-sky-700 border-sky-500/25"
            : "bg-sky-500/12 text-sky-200 border-sky-400/30",
        };
      case "team":
        return {
          label: showcase.topbar.teamStatus,
          dotClass: "bg-violet-400 status-pulse",
          pillClass: isLight
            ? "bg-violet-500/12 text-violet-700 border-violet-500/25"
            : "bg-violet-500/14 text-violet-200 border-violet-400/30",
        };
      case "research":
        return {
          label: showcase.topbar.researchStatus,
          dotClass: "bg-teal-400",
          pillClass: isLight
            ? "bg-teal-500/12 text-teal-700 border-teal-500/25"
            : "bg-teal-500/14 text-teal-200 border-teal-400/30",
        };
      case "pr":
        return {
          label: showcase.topbar.prStatus,
          dotClass: "bg-emerald-400",
          pillClass: isLight
            ? "bg-emerald-500/12 text-emerald-700 border-emerald-500/25"
            : "bg-emerald-500/14 text-emerald-200 border-emerald-400/30",
        };
    }
  })();

  const panels: Array<{ id: ScenarioId; node: React.ReactNode }> = [
    {
      id: "parallel",
      node: (
        <ParallelScenario
          masterName={showcase.masterName}
          copy={showcase.parallel}
          isLight={isLight}
        />
      ),
    },
    {
      id: "team",
      node: (
        <TeamScenario
          masterName={showcase.masterName}
          copy={showcase.team}
          isLight={isLight}
        />
      ),
    },
    {
      id: "research",
      node: (
        <ResearchScenario
          masterName={showcase.masterName}
          copy={showcase.research}
          isLight={isLight}
        />
      ),
    },
    {
      id: "pr",
      node: <PrScenario copy={showcase.pr} isLight={isLight} />,
    },
  ];

  return (
    <div className="mt-12 sm:mt-14">
      {/* Interactive Scenario Switcher Pills (WAI-ARIA Tabs) */}
      <div
        role="tablist"
        aria-label={tablistLabel}
        className="flex flex-wrap items-center justify-center gap-2 mb-5"
      >
        {tabs.map((tab, index) => {
          const isActive = active === tab.id;
          return (
            <button
              key={tab.id}
              ref={(el) => {
                tabRefs.current[index] = el;
              }}
              id={`scenario-tab-${tab.id}`}
              role="tab"
              type="button"
              aria-selected={isActive}
              aria-controls={`scenario-panel-${tab.id}`}
              tabIndex={isActive ? 0 : -1}
              onClick={() => setActive(tab.id)}
              onKeyDown={(e) => handleTabKeyDown(e, index)}
              className={`px-3.5 py-1.5 rounded-full text-[12.5px] font-medium border transition-all cursor-pointer ${
                isActive
                  ? "bg-indigo-500/20 text-indigo-100 border-indigo-400/45 shadow-[0_0_20px_rgba(99,102,241,0.22)]"
                  : "bg-white/[0.03] text-slate-300 border-white/[0.08] hover:text-white hover:bg-white/[0.06]"
              }`}
            >
              {tab.label}
            </button>
          );
        })}
      </div>

      {/* Authentic macOS Baton Desktop Window Frame */}
      <div className="relative max-w-5xl mx-auto">
        <div
          aria-hidden="true"
          className="absolute -inset-px rounded-2xl bg-gradient-to-b from-indigo-400/25 via-white/[0.06] to-transparent pointer-events-none"
        />
        <div
          className={`relative rounded-2xl overflow-hidden border transition-colors duration-200 ${
            isLight
              ? "bg-[#f4f6fb] border-slate-300/80 shadow-[0_32px_90px_-20px_rgba(15,23,42,0.45),0_0_50px_-20px_rgba(99,102,241,0.28)]"
              : "bg-[#090b10] border-white/[0.09] shadow-[0_32px_90px_-20px_rgba(0,0,0,0.85),0_0_60px_-24px_rgba(99,102,241,0.35)]"
          }`}
        >
          {/* macOS TopBar matching real Baton TopBar */}
          <div
            className={`h-11 px-4 flex items-center justify-between border-b transition-colors duration-200 ${
              isLight
                ? "border-slate-200 bg-white"
                : "border-white/[0.06] bg-[#0b0e15]"
            }`}
          >
            <div className="flex items-center gap-2.5 sm:gap-3 min-w-0">
              <div
                className="flex items-center gap-1.5 shrink-0"
                aria-hidden="true"
              >
                <span className="w-3 h-3 rounded-full bg-[#ff5f57]/90" />
                <span className="w-3 h-3 rounded-full bg-[#febc2e]/90" />
                <span className="w-3 h-3 rounded-full bg-[#28c840]/90" />
              </div>

              <div className="flex items-center gap-1.5 ml-1 shrink-0">
                <BatonLogo className="w-4.5 h-4.5" />
                <span
                  className={`text-[12.5px] font-semibold ${
                    isLight ? "text-slate-900" : "text-white"
                  }`}
                >
                  Baton
                </span>
              </div>

              <div className="flex items-center gap-1.5 ml-1 min-w-0">
                <span
                  className={`inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] border truncate ${activeStatusBadge.pillClass}`}
                >
                  <span
                    className={`w-1.5 h-1.5 rounded-full shrink-0 ${activeStatusBadge.dotClass}`}
                    aria-hidden="true"
                  />
                  <span className="truncate">{activeStatusBadge.label}</span>
                  <ChevronDown
                    className="w-3 h-3 opacity-60 shrink-0"
                    aria-hidden="true"
                  />
                </span>
                <span
                  className={`hidden sm:inline-flex items-center gap-1 px-2.5 py-0.5 rounded-full text-[11px] border shrink-0 ${
                    isLight
                      ? "bg-violet-500/10 text-violet-700 border-violet-500/25"
                      : "bg-violet-500/14 text-violet-200 border-violet-400/30"
                  }`}
                >
                  <Users className="w-3 h-3 shrink-0" aria-hidden="true" />
                  {showcase.topbar.teamsPill}
                  <ChevronDown
                    className="w-3 h-3 opacity-60 shrink-0"
                    aria-hidden="true"
                  />
                </span>
                <span
                  className={`hidden md:inline-flex items-center gap-1 px-2.5 py-0.5 rounded-full text-[11px] border shrink-0 ${
                    isLight
                      ? "bg-slate-100 text-slate-700 border-slate-200"
                      : "bg-white/[0.04] text-slate-300 border-white/[0.08]"
                  }`}
                >
                  <FolderGit2
                    className="w-3 h-3 opacity-70 shrink-0"
                    aria-hidden="true"
                  />
                  {showcase.topbar.projectsPill}
                  <ChevronDown
                    className="w-3 h-3 opacity-60 shrink-0"
                    aria-hidden="true"
                  />
                </span>
              </div>
            </div>

            {/* Right Utility Icons matching real Baton TopBar (with LIVE Dark/Light toggle!) */}
            <div className="flex items-center gap-1 shrink-0">
              <button
                type="button"
                onClick={() =>
                  setPreviewTheme((t) => (t === "dark" ? "light" : "dark"))
                }
                title={showcase.topbar.themeToggleTitle}
                aria-label={showcase.topbar.themeToggleTitle}
                className={`p-1.5 rounded-lg border transition-colors cursor-pointer ${
                  isLight
                    ? "text-amber-600 bg-amber-500/10 border-amber-400/30 hover:bg-amber-500/20"
                    : "text-slate-400 hover:text-indigo-200 border-transparent hover:bg-white/[0.08]"
                }`}
              >
                {isLight ? (
                  <Sun className="w-3.5 h-3.5" aria-hidden="true" />
                ) : (
                  <Moon className="w-3.5 h-3.5" aria-hidden="true" />
                )}
              </button>
              <span
                aria-hidden="true"
                className={`p-1.5 rounded-lg ${
                  isLight ? "text-slate-500" : "text-slate-500"
                }`}
              >
                <HelpCircle className="w-3.5 h-3.5" />
              </span>
              <span
                aria-hidden="true"
                className={`hidden sm:inline-flex p-1 rounded-md border ${
                  isLight
                    ? "text-slate-500 bg-slate-100 border-slate-200"
                    : "text-slate-400 bg-white/[0.03] border-white/[0.06]"
                }`}
              >
                <Minimize2 className="w-3 h-3" />
              </span>
              <span
                aria-hidden="true"
                className={`p-1.5 rounded-lg ${
                  isLight ? "text-slate-500" : "text-slate-500"
                }`}
              >
                <Settings className="w-3.5 h-3.5" />
              </span>
            </div>
          </div>

          {/* Interactive Scenario Body */}
          <div
            className={`p-4 sm:p-6 flex flex-col justify-between transition-colors duration-200 ${
              isLight
                ? "bg-[radial-gradient(ellipse_70%_45%_at_50%_0%,rgba(99,102,241,0.055),transparent_72%)]"
                : "bg-[radial-gradient(ellipse_70%_45%_at_50%_0%,rgba(99,102,241,0.065),transparent_72%)]"
            }`}
          >
            <div className="grid">
              {panels.map(({ id, node }) => {
                const isActive = active === id;
                return (
                  <div
                    key={id}
                    id={`scenario-panel-${id}`}
                    role="tabpanel"
                    aria-labelledby={`scenario-tab-${id}`}
                    aria-hidden={!isActive}
                    inert={!isActive}
                    className={`col-start-1 row-start-1 transition-opacity duration-200 ${
                      isActive
                        ? "opacity-100 visible"
                        : "opacity-0 invisible pointer-events-none select-none"
                    }`}
                  >
                    {node}
                  </div>
                );
              })}
            </div>

            {/* Authentic Next Actions + Minimalist Composer (zero legacy compact pill) */}
            <div aria-hidden="true" className="mt-5 space-y-2.5 select-none">
              {/* Next Actions Row */}
              <div className="flex items-center gap-1.5 flex-wrap text-[11px]">
                <span
                  className={`inline-flex items-center gap-1 mr-0.5 ${
                    isLight ? "text-indigo-600/80" : "text-indigo-300/80"
                  }`}
                >
                  <Sparkles className="w-3 h-3" />
                  <span>{showcase.parallel.nextActionsLabel}</span>
                </span>
                {showcase.parallel.nextActions.map((chip) => (
                  <span
                    key={chip}
                    className={`inline-flex items-center gap-1 px-2.5 py-0.5 rounded-full border ${
                      isLight
                        ? "bg-white border-slate-200 text-slate-600"
                        : "bg-white/[0.03] border-white/[0.08] text-slate-300"
                    }`}
                  >
                    <span>{chip}</span>
                    <span className="opacity-50">↗</span>
                  </span>
                ))}
              </div>

              {/* Minimalist Composer Card */}
              <div
                className={`rounded-2xl border px-3.5 py-2.5 space-y-2.5 transition-colors ${
                  isLight
                    ? "bg-white border-slate-200 shadow-[0_4px_16px_rgba(15,23,42,0.04)]"
                    : "bg-[#101420] border-white/[0.09]"
                }`}
              >
                <div
                  className={`text-[12px] text-left truncate ${
                    isLight ? "text-slate-400" : "text-slate-500"
                  }`}
                >
                  {showcase.composer.placeholder}
                </div>
                <div className="flex items-center justify-between gap-2 flex-wrap">
                  <div className="flex items-center gap-1.5 flex-wrap text-[11px]">
                    <span
                      className={`inline-flex items-center gap-1.5 px-2 py-1 rounded-md border ${
                        isLight
                          ? "bg-slate-50 border-slate-200 text-slate-700"
                          : "bg-white/[0.04] border-white/[0.08] text-slate-300"
                      }`}
                    >
                      <Terminal className="w-3 h-3 text-emerald-500" />
                      <span className="font-medium">
                        {showcase.composer.workerLabel}
                      </span>
                      <span className="font-mono opacity-80">
                        agy · codex · claude
                      </span>
                      <ChevronDown className="w-3 h-3 opacity-50" />
                    </span>
                    <span
                      className={`inline-flex items-center gap-1 px-2 py-1 rounded-md ${
                        isLight ? "text-slate-600" : "text-slate-400"
                      }`}
                    >
                      <span className="font-mono opacity-75">@</span>
                      <span>{showcase.composer.mention}</span>
                    </span>
                    <span
                      className={`inline-flex items-center gap-1 px-2 py-1 rounded-md ${
                        isLight ? "text-slate-600" : "text-slate-400"
                      }`}
                    >
                      <span className="font-mono opacity-75">/</span>
                      <span>{showcase.composer.skills}</span>
                    </span>
                    <span
                      title={showcase.composer.attachTitle}
                      className={`inline-flex items-center px-1.5 py-1 rounded-md ${
                        isLight ? "text-slate-500" : "text-slate-400"
                      }`}
                    >
                      <Paperclip className="w-3.5 h-3.5" />
                    </span>
                    <span
                      className={`inline-flex items-center gap-1 px-2 py-1 rounded-md ${
                        isLight ? "text-slate-500" : "text-slate-500"
                      }`}
                    >
                      <RotateCcw className="w-3 h-3" />
                      <span className="hidden sm:inline">
                        {showcase.composer.newChat}
                      </span>
                    </span>
                  </div>

                  <span className="w-7 h-7 rounded-full flex items-center justify-center bg-indigo-500 text-white shrink-0">
                    <ArrowUp className="w-3.5 h-3.5" />
                  </span>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};

const MasterBubble: React.FC<{
  masterName: string;
  badge?: string;
  isLight: boolean;
  children: React.ReactNode;
}> = ({ masterName, badge, isLight, children }) => (
  <div className="flex items-start gap-2.5 text-left">
    <div
      className={`w-7 h-7 rounded-full border flex items-center justify-center shrink-0 mt-0.5 ${
        isLight
          ? "bg-indigo-500/12 border-indigo-500/25"
          : "bg-indigo-500/18 border-indigo-400/35"
      }`}
      aria-hidden="true"
    >
      <Sparkles
        className={`w-3.5 h-3.5 ${
          isLight ? "text-indigo-600" : "text-indigo-300"
        }`}
      />
    </div>
    <div className="flex-1 min-w-0">
      <div className="flex items-center gap-2 mb-1.5">
        <span
          className={`text-[11px] font-medium ${
            isLight ? "text-indigo-700" : "text-indigo-300"
          }`}
        >
          {masterName}
        </span>
        {badge && (
          <span
            className={`px-1.5 py-0.2 rounded text-[10px] border ${
              isLight
                ? "bg-slate-100 border-slate-200 text-slate-600"
                : "bg-white/[0.04] border-white/[0.08] text-slate-400"
            }`}
          >
            {badge}
          </span>
        )}
      </div>
      <div
        className={`rounded-2xl rounded-tl-sm border p-4 space-y-3 text-[13px] leading-relaxed transition-colors ${
          isLight
            ? "border-slate-200 bg-white text-slate-800 shadow-[0_2px_10px_rgba(15,23,42,0.03)]"
            : "border-white/[0.08] bg-[#101420] text-slate-200"
        }`}
      >
        {children}
      </div>
    </div>
  </div>
);

const UserBubble: React.FC<{
  isLight: boolean;
  pill?: string;
  attachment?: string;
  children: React.ReactNode;
}> = ({ isLight, pill, attachment, children }) => (
  <div className="flex justify-end mb-4">
    <div
      className={`max-w-[88%] rounded-2xl rounded-tr-sm px-4 py-2.5 text-[13px] text-left space-y-1.5 ${
        isLight
          ? "bg-indigo-600 text-white shadow-[0_6px_20px_-8px_rgba(79,70,229,0.55)]"
          : "bg-gradient-to-br from-indigo-500/95 to-violet-600/95 text-white border border-indigo-300/20 shadow-[0_8px_24px_-8px_rgba(99,102,241,0.55)]"
      }`}
    >
      <div className="flex flex-wrap items-center gap-1.5 leading-relaxed">
        {pill && (
          <span className="px-1.5 py-0.5 rounded bg-white/18 border border-white/25 font-mono text-[11px] font-semibold">
            {pill}
          </span>
        )}
        {children}
      </div>
      {attachment && (
        <div className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-md bg-white/15 border border-white/20 text-[11px] font-mono text-white/95">
          <FileText className="w-3 h-3 shrink-0" />
          <span>{attachment}</span>
        </div>
      )}
    </div>
  </div>
);

const UserMentionPill: React.FC<{ name: string }> = ({ name }) => (
  <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded-md bg-white/18 border border-white/25 font-mono text-[11.5px] font-medium text-white align-baseline">
    <FolderGit2 className="w-3 h-3 opacity-90 shrink-0" aria-hidden="true" />
    <span>@{name}</span>
  </span>
);

const ParallelScenario: React.FC<{
  masterName: string;
  copy: SiteCopy["showcase"]["parallel"];
  isLight: boolean;
}> = ({ masterName, copy, isLight }) => {
  const isZh = copy.viewProgress === "看进展";
  return (
    <div>
      <UserBubble isLight={isLight}>
        {isZh ? (
          <>
            <span>并行推进：用 agy 给</span>
            <UserMentionPill name="api-server" />
            <span>加上限流中间件，用 codex 给</span>
            <UserMentionPill name="web-app" />
            <span>补齐 E2E 回归测试。</span>
          </>
        ) : (
          <>
            <span>Run in parallel: have agy add rate-limiting middleware to</span>
            <UserMentionPill name="api-server" />
            <span>and codex add E2E regression tests in</span>
            <UserMentionPill name="web-app" />
            <span>.</span>
          </>
        )}
      </UserBubble>

      <MasterBubble
        masterName={masterName}
        badge={copy.linkedBadge}
        isLight={isLight}
      >
        <p>{copy.masterReply}</p>
        <div
          className={`rounded-xl border divide-y overflow-hidden ${
            isLight
              ? "border-slate-200 bg-slate-50/70 divide-slate-200/80"
              : "border-white/[0.07] bg-white/[0.02] divide-white/[0.05]"
          }`}
        >
          {/* Running Task Row (with 2nd-line live step & actions) */}
          <div className="px-3.5 py-2.5 space-y-1.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 min-w-0">
                <span
                  className="w-2 h-2 rounded-full bg-sky-400 status-pulse shrink-0"
                  aria-hidden="true"
                />
                <span
                  className={`px-1.5 py-0.5 rounded text-[11px] font-medium ${
                    isLight
                      ? "bg-indigo-500/12 text-indigo-700"
                      : "bg-indigo-500/20 text-indigo-200"
                  }`}
                >
                  api-server
                </span>
                <span
                  className={`px-1.5 py-0.5 rounded text-[10.5px] font-mono ${
                    isLight
                      ? "bg-violet-500/12 text-violet-700"
                      : "bg-violet-500/20 text-violet-200"
                  }`}
                >
                  AGY
                </span>
                <span
                  className={`font-medium truncate ${
                    isLight ? "text-slate-900" : "text-slate-100"
                  }`}
                >
                  {copy.task1Title}
                </span>
                <span
                  className={`hidden md:inline-flex items-center gap-1 text-[11px] font-mono ${
                    isLight ? "text-violet-600" : "text-violet-300/90"
                  }`}
                >
                  <GitBranch className="w-3 h-3" aria-hidden="true" />
                  feat/rate-limit-8a2c
                </span>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <span className="text-[11px] font-mono">
                  <span className="text-emerald-500">+184</span>{" "}
                  <span className="text-rose-500">-12</span>
                </span>
                <span
                  className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] border ${
                    isLight
                      ? "bg-sky-500/10 text-sky-700 border-sky-500/25"
                      : "bg-sky-500/15 text-sky-200 border-sky-400/30"
                  }`}
                >
                  <Eye className="w-3 h-3" aria-hidden="true" />
                  {copy.viewProgress}
                </span>
                <span
                  className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] border ${
                    isLight
                      ? "bg-rose-500/10 text-rose-700 border-rose-500/25"
                      : "bg-rose-500/15 text-rose-200 border-rose-400/30"
                  }`}
                >
                  <Square className="w-2.5 h-2.5 fill-current" aria-hidden="true" />
                  {copy.stop}
                </span>
              </div>
            </div>
            <div
              className={`pl-4 text-[11.5px] font-mono truncate ${
                isLight ? "text-slate-500" : "text-slate-400"
              }`}
            >
              {copy.task1LiveStep}
            </div>
          </div>

          {/* Completed Task Row */}
          <div className="px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2 min-w-0">
              <CheckCircle2
                className="w-3.5 h-3.5 text-emerald-500 shrink-0"
                aria-hidden="true"
              />
              <span
                className={`px-1.5 py-0.5 rounded text-[11px] font-medium ${
                  isLight
                    ? "bg-indigo-500/12 text-indigo-700"
                    : "bg-indigo-500/20 text-indigo-200"
                }`}
              >
                web-app
              </span>
              <span
                className={`px-1.5 py-0.5 rounded text-[10.5px] font-mono ${
                  isLight
                    ? "bg-sky-500/12 text-sky-700"
                    : "bg-sky-500/20 text-sky-200"
                }`}
              >
                CODEX
              </span>
              <span
                className={`font-medium truncate ${
                  isLight ? "text-slate-900" : "text-slate-100"
                }`}
              >
                {copy.task2Title}
              </span>
              <span
                className={`hidden md:inline-flex items-center gap-1 text-[11px] font-mono ${
                  isLight ? "text-violet-600" : "text-violet-300/90"
                }`}
              >
                <GitBranch className="w-3 h-3" aria-hidden="true" />
                test/checkout-e2e-4f19
              </span>
            </div>
            <div className="flex items-center gap-1.5 shrink-0">
              <span className="text-[11px] font-mono">
                <span className="text-emerald-500">+246</span>{" "}
                <span className="text-rose-500">-4</span>
              </span>
              <span
                className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] border ${
                  isLight
                    ? "bg-white text-slate-700 border-slate-200"
                    : "bg-white/[0.05] text-slate-200 border-white/[0.09]"
                }`}
              >
                <Eye className="w-3 h-3" aria-hidden="true" />
                {copy.viewSummary}
              </span>
              <span
                className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] border ${
                  isLight
                    ? "bg-indigo-500/10 text-indigo-700 border-indigo-500/25"
                    : "bg-indigo-500/15 text-indigo-200 border-indigo-400/30"
                }`}
              >
                <FileDiff className="w-3 h-3" aria-hidden="true" />
                {copy.viewDiff}
              </span>
            </div>
          </div>
        </div>
      </MasterBubble>
    </div>
  );
};

const TeamScenario: React.FC<{
  masterName: string;
  copy: SiteCopy["showcase"]["team"];
  isLight: boolean;
}> = ({ masterName, copy, isLight }) => (
  <div>
    <UserBubble pill="/team" isLight={isLight}>
      <UserMentionPill name="payments-core" />
      <span>{copy.userPrompt.replace(/^@payments-core\s*/i, "")}</span>
    </UserBubble>
    <MasterBubble masterName={masterName} isLight={isLight}>
      <p>{copy.masterReply}</p>
      <div
        className={`rounded-xl border p-3.5 space-y-2.5 ${
          isLight
            ? "border-violet-500/25 bg-violet-500/[0.05]"
            : "border-violet-400/25 bg-violet-500/[0.07]"
        }`}
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 flex-wrap">
            <Users
              className={`w-4 h-4 shrink-0 ${
                isLight ? "text-violet-600" : "text-violet-300"
              }`}
              aria-hidden="true"
            />
            <span
              className={`font-semibold ${
                isLight ? "text-slate-900" : "text-white"
              }`}
            >
              {copy.teamTitle}
            </span>
            <span
              className={`px-2 py-0.5 rounded-full text-[10.5px] border ${
                isLight
                  ? "bg-emerald-500/12 text-emerald-700 border-emerald-500/25"
                  : "bg-emerald-500/18 text-emerald-300 border-emerald-400/30"
              }`}
            >
              {copy.roundBadge}
            </span>
          </div>
          <div className="flex items-center gap-1.5 text-[11px] font-mono flex-wrap">
            <span
              className={`px-2 py-0.5 rounded ${
                isLight
                  ? "bg-white border border-slate-200 text-slate-700"
                  : "bg-white/[0.06] text-slate-200"
              }`}
            >
              @coder · AGY
            </span>
            <span
              className={`px-2 py-0.5 rounded border ${
                isLight
                  ? "bg-amber-500/12 text-amber-800 border-amber-500/25"
                  : "bg-amber-500/15 text-amber-200 border-amber-400/25"
              }`}
            >
              @reviewer · CLAUDE (plan)
            </span>
          </div>
        </div>
        <div
          className={`rounded-lg border p-2.5 space-y-1.5 text-[12px] font-mono ${
            isLight
              ? "bg-white border-slate-200 text-slate-700"
              : "bg-black/30 border-white/[0.06] text-slate-300"
          }`}
        >
          <div>
            <span className={isLight ? "text-violet-700" : "text-violet-300"}>
              @coder
            </span>
            : {copy.coderMsg}
          </div>
          <div className={isLight ? "text-emerald-700" : "text-emerald-300/95"}>
            <span className={isLight ? "text-amber-700" : "text-amber-300"}>
              @reviewer
            </span>
            : {copy.reviewerMsg}
          </div>
        </div>
      </div>
    </MasterBubble>
  </div>
);

const ResearchScenario: React.FC<{
  masterName: string;
  copy: SiteCopy["showcase"]["research"];
  isLight: boolean;
}> = ({ masterName, copy, isLight }) => {
  const [elevated, setElevated] = useState<"none" | "inplace" | "worktree">(
    "none"
  );

  return (
    <div>
      <UserBubble attachment="release-signing-spec.pdf · 420 KB" isLight={isLight}>
        <span>{copy.userPrompt}</span>
      </UserBubble>
      <MasterBubble masterName={masterName} isLight={isLight}>
        <p>{copy.masterReply}</p>
        <div
          className={`rounded-xl border px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2 ${
            isLight
              ? "border-teal-500/25 bg-teal-500/[0.06]"
              : "border-teal-400/25 bg-teal-500/[0.06]"
          }`}
        >
          <div className="flex items-center gap-2 min-w-0">
            <CheckCircle2
              className="w-3.5 h-3.5 text-emerald-500 shrink-0"
              aria-hidden="true"
            />
            <span
              className={`px-1.5 py-0.5 rounded text-[11px] font-medium shrink-0 ${
                isLight
                  ? "bg-teal-500/15 text-teal-800"
                  : "bg-teal-500/20 text-teal-200"
              }`}
            >
              {copy.generalTag}
            </span>
            <span
              className={`font-medium truncate ${
                isLight ? "text-slate-900" : "text-slate-100"
              }`}
            >
              {copy.taskTitle}
            </span>
          </div>
          <span
            className={`text-[11px] font-mono ${
              isLight ? "text-teal-700" : "text-teal-300/90"
            }`}
          >
            ~/.baton/workspace/tauri-v2-3f8a/
          </span>
        </div>

        {/* Interactive Plan -> Writable Elevation Demo */}
        <div
          aria-live="polite"
          className={`rounded-xl border p-3 flex flex-wrap items-center justify-between gap-3 ${
            isLight
              ? "border-emerald-500/25 bg-emerald-500/[0.06]"
              : "border-emerald-400/25 bg-emerald-500/[0.06]"
          }`}
        >
          {elevated === "none" ? (
            <>
              <div className="flex items-center gap-2 text-[12px]">
                <ShieldCheck
                  className="w-4 h-4 text-emerald-500 shrink-0"
                  aria-hidden="true"
                />
                <span className={isLight ? "text-slate-700" : "text-slate-200"}>
                  {copy.elevateHint}
                </span>
              </div>
              <div className="flex items-center gap-1.5 text-[11.5px]">
                <button
                  type="button"
                  onClick={() => setElevated("inplace")}
                  className={`px-2.5 py-1 rounded-lg border font-medium transition-colors cursor-pointer ${
                    isLight
                      ? "bg-emerald-600 hover:bg-emerald-500 text-white border-emerald-600"
                      : "bg-emerald-500/22 hover:bg-emerald-500/32 text-emerald-100 border-emerald-400/35"
                  }`}
                >
                  {copy.executeInPlace}
                </button>
                <button
                  type="button"
                  onClick={() => setElevated("worktree")}
                  className={`px-2.5 py-1 rounded-lg border font-medium transition-colors cursor-pointer ${
                    isLight
                      ? "bg-indigo-500/12 hover:bg-indigo-500/20 text-indigo-700 border-indigo-500/30"
                      : "bg-indigo-500/20 hover:bg-indigo-500/30 text-indigo-100 border-indigo-400/35"
                  }`}
                >
                  {copy.promoteWorktree}
                </button>
              </div>
            </>
          ) : (
            <>
              <div
                className={`flex items-center gap-2 text-[12px] ${
                  isLight ? "text-emerald-800" : "text-emerald-200"
                }`}
              >
                <CheckCircle2
                  className="w-4 h-4 text-emerald-500 shrink-0"
                  aria-hidden="true"
                />
                <span>
                  {elevated === "inplace"
                    ? copy.elevatedInPlace
                    : copy.elevatedWorktree}
                </span>
              </div>
              <button
                type="button"
                onClick={() => setElevated("none")}
                className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-lg border text-[11.5px] transition-colors cursor-pointer ${
                  isLight
                    ? "bg-white hover:bg-slate-100 border-slate-200 text-slate-700"
                    : "bg-white/[0.06] hover:bg-white/[0.12] border-white/[0.1] text-slate-200"
                }`}
              >
                <RotateCcw className="w-3 h-3" aria-hidden="true" />
                <span>{copy.resetDemo}</span>
              </button>
            </>
          )}
        </div>
      </MasterBubble>
    </div>
  );
};

const PrScenario: React.FC<{
  copy: SiteCopy["showcase"]["pr"];
  isLight: boolean;
}> = ({ copy, isLight }) => {
  const [pushed, setPushed] = useState(false);

  return (
    <div className="grid grid-cols-1 md:grid-cols-12 gap-4 text-left">
      <div className="md:col-span-7 space-y-3">
        <div
          className={`rounded-xl border p-4 space-y-3 ${
            isLight
              ? "border-slate-200 bg-white shadow-[0_2px_10px_rgba(15,23,42,0.03)]"
              : "border-white/[0.08] bg-[#101420]"
          }`}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <GitBranch
                className={`w-4 h-4 shrink-0 ${
                  isLight ? "text-violet-600" : "text-violet-300"
                }`}
                aria-hidden="true"
              />
              <span
                className={`font-mono text-[12.5px] ${
                  isLight ? "text-slate-900" : "text-white"
                }`}
              >
                feat/rate-limit-8a2c
              </span>
            </div>
            <span
              className={`text-[11px] font-mono ${
                isLight ? "text-slate-600" : "text-slate-300"
              }`}
            >
              {copy.vsMain} ·{" "}
              <span className="text-emerald-500">+184</span>{" "}
              <span className="text-rose-500">-12</span>
            </span>
          </div>
          <div
            className={`divide-y text-[12px] font-mono ${
              isLight ? "divide-slate-100" : "divide-white/[0.05]"
            }`}
          >
            {[
              {
                file: "src/middleware/rate_limit.rs",
                add: "+126",
                del: "-0",
                tag: "A",
              },
              { file: "src/routes/mod.rs", add: "+14", del: "-6", tag: "M" },
              {
                file: "tests/rate_limit_test.rs",
                add: "+44",
                del: "-6",
                tag: "A",
              },
            ].map((f) => (
              <div
                key={f.file}
                className="py-2 flex items-center justify-between gap-2"
              >
                <div className="flex items-center gap-2 min-w-0">
                  <span
                    className={`w-4 text-center text-[10.5px] font-semibold rounded shrink-0 ${
                      f.tag === "A"
                        ? isLight
                          ? "text-emerald-700 bg-emerald-500/15"
                          : "text-emerald-300 bg-emerald-500/15"
                        : isLight
                        ? "text-amber-700 bg-amber-500/15"
                        : "text-amber-300 bg-amber-500/15"
                    }`}
                  >
                    {f.tag}
                  </span>
                  <span
                    className={`truncate ${
                      isLight ? "text-slate-700" : "text-slate-200"
                    }`}
                  >
                    {f.file}
                  </span>
                </div>
                <span className="text-[11px] shrink-0">
                  <span className="text-emerald-500">{f.add}</span>{" "}
                  <span className="text-rose-500">{f.del}</span>
                </span>
              </div>
            ))}
          </div>
        </div>
      </div>

      <div className="md:col-span-5">
        <div
          aria-live="polite"
          className={`rounded-xl border p-4 h-full flex flex-col justify-between space-y-3 ${
            isLight
              ? "border-indigo-500/25 bg-indigo-500/[0.06]"
              : "border-indigo-400/30 bg-indigo-500/[0.08]"
          }`}
        >
          <div className="space-y-2">
            <div
              className={`inline-flex items-center gap-1.5 text-[12px] font-semibold ${
                isLight ? "text-indigo-800" : "text-indigo-200"
              }`}
            >
              <GitPullRequest
                className={`w-4 h-4 ${
                  isLight ? "text-indigo-600" : "text-indigo-300"
                }`}
                aria-hidden="true"
              />
              <span>{copy.panelTitle}</span>
            </div>
            <p
              className={`text-[12px] leading-relaxed ${
                isLight ? "text-slate-600" : "text-slate-300"
              }`}
            >
              {copy.panelDesc}
            </p>
          </div>
          <div className="space-y-2">
            {!pushed ? (
              <button
                type="button"
                onClick={() => setPushed(true)}
                className="w-full px-3 py-2 rounded-lg bg-indigo-500 hover:bg-indigo-400 text-white text-[12px] font-medium text-center shadow-[0_6px_20px_-6px_rgba(99,102,241,0.7)] transition-colors cursor-pointer"
              >
                {copy.ctaIdle}
              </button>
            ) : (
              <div className="space-y-2">
                <div
                  className={`px-3 py-2 rounded-lg border text-[12px] font-medium flex items-center justify-center gap-1.5 ${
                    isLight
                      ? "bg-emerald-500/15 border-emerald-500/30 text-emerald-800"
                      : "bg-emerald-500/18 border-emerald-400/35 text-emerald-200"
                  }`}
                >
                  <CheckCircle2
                    className="w-3.5 h-3.5 text-emerald-500 shrink-0"
                    aria-hidden="true"
                  />
                  <span>{copy.ctaPushed}</span>
                </div>
                <button
                  type="button"
                  onClick={() => setPushed(false)}
                  className={`w-full inline-flex items-center justify-center gap-1 text-[11px] transition-colors cursor-pointer ${
                    isLight
                      ? "text-slate-600 hover:text-slate-900"
                      : "text-slate-300 hover:text-white"
                  }`}
                >
                  <RotateCcw className="w-3 h-3" aria-hidden="true" />
                  <span>{copy.ctaReset}</span>
                </button>
              </div>
            )}
            <div
              className={`text-[11px] text-center ${
                isLight ? "text-slate-500" : "text-slate-400"
              }`}
            >
              {copy.ideHint}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
