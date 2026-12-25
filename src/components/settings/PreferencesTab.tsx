import React, { useState } from "react";
import {
  Bell,
  Clock,
  Code2,
  FolderOpen,
  Globe,
  Layers,
  RefreshCw,
  Sparkles,
  Terminal,
} from "lucide-react";
import type { AppSettings } from "../../types";
import { api } from "../../lib/api";
import { appStoreActions, useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";

interface PreferencesTabProps {
  form: AppSettings;
  onPatchForm: (updater: (prev: AppSettings) => AppSettings) => void;
}

export const PreferencesTab: React.FC<PreferencesTabProps> = ({
  form,
  onPatchForm,
}) => {
  const { t, locale, setLocale, locales } = useI18n();
  const skills = useAppStore((s) => s.skills);
  const [reloadingSkills, setReloadingSkills] = useState(false);

  const customSkills = skills.filter((s) => s.source !== "builtin");

  const handleOpenSkillsDir = async () => {
    try {
      await api.openSkillsDir();
    } catch (err) {
      appStoreActions.pushToast({
        type: "error",
        text: t("settings.preferences.skills.openDirFailedToast", {
          error: String(err),
        }),
      });
    }
  };

  const handleReloadSkills = async () => {
    if (reloadingSkills) return;
    setReloadingSkills(true);
    try {
      const nextSkills = await api.reloadSkills();
      appStoreActions.setSkills(nextSkills);
      const nextCustom = nextSkills.filter((s) => s.source !== "builtin").length;
      const nextBuiltin = nextSkills.length - nextCustom;
      appStoreActions.pushToast({
        type: "success",
        text: t("settings.preferences.skills.reloadedToast", {
          builtin: nextBuiltin,
          custom: nextCustom,
        }),
      });
    } catch (err) {
      appStoreActions.pushToast({
        type: "error",
        text: t("settings.preferences.skills.reloadFailedToast", {
          error: String(err),
        }),
      });
    } finally {
      setReloadingSkills(false);
    }
  };

  return (
    <>
      {/* Interface & Master Language */}
      <div className="p-4 rounded-xl bg-white/[0.025] border border-white/[0.07] flex items-center justify-between gap-4 flex-wrap">
        <div className="flex items-center gap-2.5 min-w-0">
          <Globe className="w-4 h-4 text-sky-400 shrink-0" />
          <div>
            <p className="text-[13px] font-medium text-slate-100">
              {t("settings.language.label")}
            </p>
            <p className="text-[11px] text-slate-500 mt-0.5">
              {t("settings.language.desc")}
            </p>
          </div>
        </div>
        <div className="inline-flex items-center p-0.5 rounded-lg bg-[#090c14] border border-white/[0.08] shrink-0">
          {locales.map((opt) => {
            const active = locale === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                onClick={() => {
                  setLocale(opt.value);
                  onPatchForm((prev) => ({ ...prev, language: opt.value }));
                }}
                className={`px-3 py-1.5 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                  active
                    ? "bg-indigo-500/25 text-indigo-100 border border-indigo-400/35"
                    : "text-slate-400 hover:text-slate-200 border border-transparent"
                }`}
              >
                {opt.nativeLabel}
              </button>
            );
          })}
        </div>
      </div>

      {/* Concurrency & Timeout */}
      <div className="p-4 rounded-xl bg-white/[0.025] border border-white/[0.07] grid grid-cols-1 sm:grid-cols-2 gap-4">
        <div>
          <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200 mb-1.5">
            <Layers className="w-3.5 h-3.5 text-emerald-400" />
            {t("settings.concurrency.label")}
          </label>
          <input
            type="number"
            min={1}
            max={16}
            value={form.maxConcurrentWorkers ?? 4}
            onChange={(e) => {
              const parsed = Math.round(Number(e.target.value) || 4);
              const clamped = Math.min(16, Math.max(1, parsed));
              onPatchForm((prev) => ({
                ...prev,
                maxConcurrentWorkers: clamped,
              }));
            }}
            className="w-full h-9 bg-[#0a0d14] text-slate-100 text-[13px] px-3 rounded-xl border border-white/[0.09] focus:outline-none focus:border-emerald-500/60"
          />
          <p className="text-[11px] text-slate-500 mt-1.5">
            {t("settings.concurrency.hint")}
          </p>
        </div>

        <div>
          <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200 mb-1.5">
            <Clock className="w-3.5 h-3.5 text-amber-400" />
            {t("settings.stallTimeout.label")}
          </label>
          <input
            type="number"
            min={1}
            max={120}
            value={form.stallTimeoutMinutes}
            onChange={(e) =>
              onPatchForm((prev) => ({
                ...prev,
                stallTimeoutMinutes: Math.max(1, Number(e.target.value) || 8),
              }))
            }
            className="w-full h-9 bg-[#0a0d14] text-slate-100 text-[13px] px-3 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
          />
        </div>
      </div>

      {/* External IDE & CLI Path */}
      <div className="p-4 rounded-xl bg-white/[0.025] border border-white/[0.07] grid grid-cols-1 sm:grid-cols-2 gap-4">
        <div>
          <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200 mb-1.5">
            <Code2 className="w-3.5 h-3.5 text-sky-400" />
            {t("settings.ide.label")}
          </label>
          <input
            type="text"
            value={form.ideCommand}
            onChange={(e) =>
              onPatchForm((prev) => ({ ...prev, ideCommand: e.target.value }))
            }
            placeholder={t("settings.ide.placeholder")}
            className="w-full h-9 bg-[#0a0d14] text-slate-100 text-[12.5px] font-mono px-3 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
          />
        </div>

        <div>
          <label className="flex items-center gap-1.5 text-[12.5px] font-medium text-slate-200 mb-1.5">
            <Terminal className="w-3.5 h-3.5 text-violet-400" />
            {t("settings.provider.agy.pathLabel")}
          </label>
          <input
            type="text"
            value={form.agyPath}
            onChange={(e) =>
              onPatchForm((prev) => ({ ...prev, agyPath: e.target.value }))
            }
            placeholder={t("settings.provider.agy.pathPlaceholder")}
            className="w-full h-9 bg-[#0a0d14] text-slate-100 text-[12.5px] font-mono px-3 rounded-xl border border-white/[0.09] focus:outline-none focus:border-indigo-500/60"
          />
        </div>
      </div>

      {/* Custom Skills (SKILL.md) */}
      <div className="p-4 rounded-xl bg-white/[0.025] border border-white/[0.07]">
        <div className="flex items-center justify-between gap-4 flex-wrap">
          <div className="flex items-center gap-2.5 min-w-0 flex-1">
            <Sparkles className="w-4 h-4 text-violet-400 shrink-0" />
            <div className="min-w-0">
              <p className="text-[13px] font-medium text-slate-100">
                {t("settings.preferences.skills.label")}
              </p>
              <p className="text-[11px] text-slate-500 mt-0.5 leading-relaxed">
                {customSkills.length > 0
                  ? t("settings.preferences.skills.loadedSummary", {
                      count: customSkills.length,
                    })
                  : t("settings.preferences.skills.emptyHint")}
              </p>
            </div>
          </div>
          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={() => void handleOpenSkillsDir()}
              className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-slate-200 bg-white/[0.05] hover:bg-white/[0.1] border border-white/[0.09] transition-colors cursor-pointer"
            >
              <FolderOpen className="w-3.5 h-3.5 text-slate-400" />
              {t("settings.preferences.skills.openDirBtn")}
            </button>
            <button
              type="button"
              disabled={reloadingSkills}
              onClick={() => void handleReloadSkills()}
              className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 disabled:opacity-50 transition-colors cursor-pointer"
            >
              <RefreshCw
                className={`w-3.5 h-3.5 ${reloadingSkills ? "animate-spin" : ""}`}
              />
              {reloadingSkills
                ? t("settings.preferences.skills.reloadingBtn")
                : t("settings.preferences.skills.reloadBtn")}
            </button>
          </div>
        </div>
        {customSkills.length > 0 && (
          <div className="mt-3 pt-2.5 border-t border-white/[0.06] flex flex-wrap gap-1.5">
            {customSkills.map((skill) => (
              <span
                key={skill.id}
                title={skill.desc}
                className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-md text-[11px] bg-violet-500/10 text-violet-200 border border-violet-400/20 max-w-full"
              >
                <span className="font-mono font-semibold text-violet-300 shrink-0">
                  {skill.cmd}
                </span>
                <span className="text-slate-300 truncate max-w-[180px]">
                  {skill.label}
                </span>
              </span>
            ))}
          </div>
        )}
      </div>

      {/* Native Notifications Toggle Switch */}
      <button
        type="button"
        role="switch"
        aria-checked={form.notificationsEnabled}
        onClick={() =>
          onPatchForm((prev) => ({
            ...prev,
            notificationsEnabled: !prev.notificationsEnabled,
          }))
        }
        className="w-full text-left flex items-center justify-between gap-4 p-4 rounded-xl bg-white/[0.025] hover:bg-white/[0.04] border border-white/[0.07] transition-colors cursor-pointer"
      >
        <div className="flex items-center gap-2.5 min-w-0">
          <Bell className="w-4 h-4 text-indigo-400 shrink-0" />
          <div>
            <p className="text-[13px] font-medium text-slate-100">
              {t("settings.notifications.label")}
            </p>
            <p className="text-[11px] text-slate-500 mt-0.5">
              {t("settings.notifications.desc")}
            </p>
          </div>
        </div>
        <span
          className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors ${
            form.notificationsEnabled ? "bg-indigo-500" : "bg-white/[0.12]"
          }`}
        >
          <span
            className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white transition-transform ${
              form.notificationsEnabled
                ? "translate-x-[18px]"
                : "translate-x-[3px]"
            }`}
          />
        </span>
      </button>
    </>
  );
};
