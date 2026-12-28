import React, { useState } from "react";
import {
  Bell,
  Clock,
  Code2,
  Globe,
  Layers,
  Monitor,
  Moon,
  Palette,
  RotateCw,
  Sun,
  Terminal,
} from "lucide-react";
import type { AppSettings } from "../../types";
import { api } from "../../lib/api";
import { appStoreActions } from "../../store/appStore";
import { useI18n } from "../../i18n";
import { useTheme, type ThemePreference } from "../../theme";

interface PreferencesTabProps {
  form: AppSettings;
  onPatchForm: (updater: (prev: AppSettings) => AppSettings) => void;
}

export const PreferencesTab: React.FC<PreferencesTabProps> = ({
  form,
  onPatchForm,
}) => {
  const { t, locale, setLocale, locales } = useI18n();
  const { theme, setTheme } = useTheme();
  const [testingNotif, setTestingNotif] = useState(false);

  const themeOptions: Array<{
    value: ThemePreference;
    label: string;
    icon: React.ReactNode;
  }> = [
    {
      value: "dark",
      label: t("settings.theme.dark"),
      icon: <Moon className="w-3.5 h-3.5" />,
    },
    {
      value: "light",
      label: t("settings.theme.light"),
      icon: <Sun className="w-3.5 h-3.5" />,
    },
    {
      value: "system",
      label: t("settings.theme.system"),
      icon: <Monitor className="w-3.5 h-3.5" />,
    },
  ];

  const handleTestNotification = async () => {
    if (testingNotif) return;
    setTestingNotif(true);
    try {
      await api.sendTestNotification();
      appStoreActions.pushToast({
        type: "success",
        text: t("settings.notifications.testSentToast"),
      });
    } catch (err) {
      appStoreActions.pushToast({
        type: "error",
        text: t("settings.notifications.testFailedToast", {
          error: String(err),
        }),
      });
    } finally {
      setTestingNotif(false);
    }
  };

  return (
    <>
      {/* Interface & Master Language */}
      <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle flex items-center justify-between gap-4 flex-wrap">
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
        <div className="inline-flex items-center p-0.5 rounded-lg bg-canvas border border-line shrink-0">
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

      {/* Appearance Theme */}
      <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle flex items-center justify-between gap-4 flex-wrap">
        <div className="flex items-center gap-2.5 min-w-0">
          <Palette className="w-4 h-4 text-violet-400 shrink-0" />
          <div>
            <p className="text-[13px] font-medium text-slate-100">
              {t("settings.theme.label")}
            </p>
            <p className="text-[11px] text-slate-500 mt-0.5">
              {t("settings.theme.desc")}
            </p>
          </div>
        </div>
        <div className="inline-flex items-center p-0.5 rounded-lg bg-canvas border border-line shrink-0">
          {themeOptions.map((opt) => {
            const active = theme === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                onClick={() => setTheme(opt.value)}
                aria-pressed={active}
                className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-md text-[12px] font-medium transition-colors cursor-pointer ${
                  active
                    ? "bg-indigo-500/25 text-indigo-100 border border-indigo-400/35"
                    : "text-slate-400 hover:text-slate-200 border border-transparent"
                }`}
              >
                {opt.icon}
                <span>{opt.label}</span>
              </button>
            );
          })}
        </div>
      </div>

      {/* Concurrency & Timeout */}
      <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle grid grid-cols-1 sm:grid-cols-2 gap-4">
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
            className="w-full h-9 bg-field text-slate-100 text-[13px] px-3 rounded-xl border border-line focus:outline-none focus:border-emerald-500/60"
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
            className="w-full h-9 bg-field text-slate-100 text-[13px] px-3 rounded-xl border border-line focus:outline-none focus:border-indigo-500/60"
          />
        </div>
      </div>

      {/* External IDE & CLI Path */}
      <div className="p-4 rounded-xl bg-tint-subtle border border-line-subtle grid grid-cols-1 sm:grid-cols-2 gap-4">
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
            className="w-full h-9 bg-field text-slate-100 text-[12.5px] font-mono px-3 rounded-xl border border-line focus:outline-none focus:border-indigo-500/60"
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
            className="w-full h-9 bg-field text-slate-100 text-[12.5px] font-mono px-3 rounded-xl border border-line focus:outline-none focus:border-indigo-500/60"
          />
        </div>
      </div>

      {/* Auto-Resume Interrupted Work Toggle Switch */}
      <button
        type="button"
        role="switch"
        aria-checked={Boolean(form.autoResumeInterrupted)}
        onClick={() =>
          onPatchForm((prev) => ({
            ...prev,
            autoResumeInterrupted: !prev.autoResumeInterrupted,
          }))
        }
        className="w-full text-left flex items-center justify-between gap-4 p-4 rounded-xl bg-tint-subtle hover:bg-tint border border-line-subtle transition-colors cursor-pointer"
      >
        <div className="flex items-center gap-2.5 min-w-0">
          <RotateCw className="w-4 h-4 text-emerald-400 shrink-0" />
          <div>
            <p className="text-[13px] font-medium text-slate-100">
              {t("settings.autoResume.label")}
            </p>
            <p className="text-[11px] text-slate-500 mt-0.5 leading-relaxed">
              {t("settings.autoResume.desc")}
            </p>
          </div>
        </div>
        <span
          className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors ${
            form.autoResumeInterrupted ? "bg-emerald-500" : "bg-tint-strong"
          }`}
        >
          <span
            className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white transition-transform ${
              form.autoResumeInterrupted
                ? "translate-x-[18px]"
                : "translate-x-[3px]"
            }`}
          />
        </span>
      </button>

      {/* Native Notifications Row + Test Button */}
      <div className="flex items-center justify-between gap-4 p-4 rounded-xl bg-tint-subtle border border-line-subtle">
        <div className="flex items-center gap-2.5 min-w-0 flex-1">
          <Bell className="w-4 h-4 text-indigo-400 shrink-0" />
          <div className="min-w-0">
            <p className="text-[13px] font-medium text-slate-100">
              {t("settings.notifications.label")}
            </p>
            <p className="text-[11px] text-slate-500 mt-0.5 leading-relaxed">
              {t("settings.notifications.desc")}
            </p>
          </div>
        </div>
        <div className="flex items-center gap-3 shrink-0">
          <button
            type="button"
            disabled={testingNotif}
            onClick={() => void handleTestNotification()}
            className="px-2.5 py-1 rounded-lg text-[11.5px] font-medium text-slate-200 bg-tint hover:bg-tint-strong border border-line disabled:opacity-45 transition-colors cursor-pointer"
          >
            {t("settings.notifications.testBtn")}
          </button>
          <button
            type="button"
            role="switch"
            aria-label={t("settings.notifications.label")}
            aria-checked={form.notificationsEnabled}
            onClick={() =>
              onPatchForm((prev) => ({
                ...prev,
                notificationsEnabled: !prev.notificationsEnabled,
              }))
            }
            className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors cursor-pointer ${
              form.notificationsEnabled ? "bg-indigo-500" : "bg-tint-strong"
            }`}
          >
            <span
              className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white transition-transform ${
                form.notificationsEnabled
                  ? "translate-x-[18px]"
                  : "translate-x-[3px]"
              }`}
            />
          </button>
        </div>
      </div>
    </>
  );
};
