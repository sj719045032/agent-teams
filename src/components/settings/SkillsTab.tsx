import React, { useState } from "react";
import {
  FilePlus2,
  FolderOpen,
  RefreshCw,
  Sparkles,
} from "lucide-react";
import type { SkillTarget } from "../../types";
import { api } from "../../lib/api";
import { appStoreActions, useAppStore } from "../../store/appStore";
import { useI18n } from "../../i18n";

const TARGET_LABEL_KEY: Record<SkillTarget, "settings.skills.targetMaster" | "settings.skills.targetWorker" | "settings.skills.targetBoth"> = {
  master: "settings.skills.targetMaster",
  worker: "settings.skills.targetWorker",
  both: "settings.skills.targetBoth",
};

export const SkillsTab: React.FC = () => {
  const { t } = useI18n();
  const skills = useAppStore((s) => s.skills);
  const [reloading, setReloading] = useState(false);
  const [scaffoldingId, setScaffoldingId] = useState<string | null>(null);

  const customSkills = skills.filter((s) => s.source !== "builtin");
  const builtinSkills = skills.filter((s) => s.source === "builtin");

  const handleOpenSkillsDir = async () => {
    try {
      await api.openSkillsDir();
    } catch (err) {
      appStoreActions.pushToast({
        type: "error",
        text: t("settings.skills.openDirFailedToast", {
          error: String(err),
        }),
      });
    }
  };

  const handleReloadSkills = async () => {
    if (reloading) return;
    setReloading(true);
    try {
      const nextSkills = await api.reloadSkills();
      appStoreActions.setSkills(nextSkills);
      const nextCustom = nextSkills.filter((s) => s.source !== "builtin").length;
      const nextBuiltin = nextSkills.length - nextCustom;
      appStoreActions.pushToast({
        type: "success",
        text: t("settings.skills.reloadedToast", {
          builtin: nextBuiltin,
          custom: nextCustom,
        }),
      });
    } catch (err) {
      appStoreActions.pushToast({
        type: "error",
        text: t("settings.skills.reloadFailedToast", {
          error: String(err),
        }),
      });
    } finally {
      setReloading(false);
    }
  };

  const handleCreateOverride = async (skillId: string) => {
    if (scaffoldingId) return;
    setScaffoldingId(skillId);
    try {
      const res = await api.createSkillOverride(skillId);
      appStoreActions.pushToast({
        type: "success",
        text: res.created
          ? t("settings.skills.overrideCreatedToast", { path: res.path })
          : t("settings.skills.overrideExistsToast", { path: res.path }),
      });
    } catch (err) {
      appStoreActions.pushToast({
        type: "error",
        text: t("settings.skills.overrideFailedToast", {
          error: String(err),
        }),
      });
    } finally {
      setScaffoldingId(null);
    }
  };

  return (
    <div className="space-y-5">
      {/* Top Directory & Actions Banner */}
      <div className="p-4 rounded-xl bg-white/[0.025] border border-white/[0.07] flex items-center justify-between gap-4 flex-wrap">
        <div className="flex items-start gap-2.5 min-w-0 flex-1">
          <Sparkles className="w-4 h-4 text-violet-400 shrink-0 mt-0.5" />
          <div className="min-w-0">
            <p className="text-[13px] font-medium text-slate-100">
              {t("settings.skills.dirTitle")}
            </p>
            <p className="text-[11px] text-slate-400 mt-0.5 leading-relaxed">
              {t("settings.skills.dirDesc")}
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
            {t("settings.skills.openDirBtn")}
          </button>
          <button
            type="button"
            disabled={reloading}
            onClick={() => void handleReloadSkills()}
            className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[12px] font-medium text-indigo-200 bg-indigo-500/15 hover:bg-indigo-500/25 border border-indigo-400/25 disabled:opacity-50 transition-colors cursor-pointer"
          >
            <RefreshCw
              className={`w-3.5 h-3.5 ${reloading ? "animate-spin" : ""}`}
            />
            {reloading
              ? t("settings.skills.reloadingBtn")
              : t("settings.skills.reloadBtn")}
          </button>
        </div>
      </div>

      {/* Custom User Skills */}
      <div className="space-y-2.5">
        <div className="flex items-center gap-2">
          <h4 className="text-[12px] font-semibold text-slate-200">
            {t("settings.skills.customSectionTitle")}
          </h4>
          <span className="px-1.5 py-0.5 rounded-md text-[10.5px] font-mono bg-violet-500/15 text-violet-300 border border-violet-400/20">
            {customSkills.length}
          </span>
        </div>

        {customSkills.length === 0 ? (
          <div className="p-4 rounded-xl bg-white/[0.015] border border-dashed border-white/[0.09] text-center">
            <p className="text-[12.5px] font-medium text-slate-300">
              {t("settings.skills.customEmptyTitle")}
            </p>
            <p className="text-[11px] text-slate-500 mt-1 leading-relaxed max-w-[460px] mx-auto">
              {t("settings.skills.customEmptyHint")}
            </p>
          </div>
        ) : (
          <div className="space-y-2">
            {customSkills.map((skill) => (
              <div
                key={skill.id}
                className="px-3.5 py-2.5 rounded-xl bg-violet-500/[0.04] border border-violet-400/20 flex items-center justify-between gap-3"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="font-mono text-[12px] font-semibold text-violet-300">
                      {skill.cmd}
                    </span>
                    <span className="text-[12.5px] font-medium text-slate-100">
                      {skill.label}
                    </span>
                    <span className="px-1.5 py-0.5 rounded text-[10px] font-medium bg-white/[0.06] text-slate-300 border border-white/[0.08] leading-none">
                      {t(TARGET_LABEL_KEY[skill.target])}
                    </span>
                  </div>
                  <p className="text-[11.5px] text-slate-400 mt-1 leading-relaxed">
                    {skill.desc}
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => void handleOpenSkillsDir()}
                  className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-slate-300 hover:text-white bg-white/[0.04] hover:bg-white/[0.09] border border-white/[0.08] transition-colors cursor-pointer shrink-0"
                >
                  <FolderOpen className="w-3.5 h-3.5 text-slate-400" />
                  {t("settings.skills.openDirBtn")}
                </button>
              </div>
            ))}
          </div>
        )}
      </div>

      {/* Built-in Core Skills */}
      <div className="space-y-2.5">
        <div className="flex items-center justify-between gap-2 flex-wrap">
          <div className="flex items-center gap-2">
            <h4 className="text-[12px] font-semibold text-slate-200">
              {t("settings.skills.builtinSectionTitle")}
            </h4>
            <span className="px-1.5 py-0.5 rounded-md text-[10.5px] font-mono bg-indigo-500/15 text-indigo-300 border border-indigo-400/20">
              {builtinSkills.length}
            </span>
          </div>
          <span className="text-[11px] text-slate-500">
            {t("settings.skills.builtinSectionHint")}
          </span>
        </div>

        <div className="space-y-2">
          {builtinSkills.map((skill) => {
            const busy = scaffoldingId === skill.id;
            return (
              <div
                key={skill.id}
                className="px-3.5 py-2.5 rounded-xl bg-white/[0.025] border border-white/[0.07] hover:border-white/[0.12] transition-colors flex items-center justify-between gap-3"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="font-mono text-[12px] font-semibold text-indigo-300">
                      {skill.cmd}
                    </span>
                    <span className="text-[12.5px] font-medium text-slate-100">
                      {skill.label}
                    </span>
                    <span className="px-1.5 py-0.5 rounded text-[10px] font-medium bg-white/[0.05] text-slate-400 border border-white/[0.07] leading-none">
                      {skill.categoryLabel}
                    </span>
                  </div>
                  <p className="text-[11.5px] text-slate-400 mt-1 leading-relaxed">
                    {skill.desc}
                  </p>
                </div>
                <button
                  type="button"
                  disabled={scaffoldingId !== null}
                  onClick={() => void handleCreateOverride(skill.id)}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11.5px] font-medium text-slate-200 bg-white/[0.04] hover:bg-indigo-500/15 hover:text-indigo-200 hover:border-indigo-400/30 border border-white/[0.08] disabled:opacity-50 transition-colors cursor-pointer shrink-0"
                >
                  <FilePlus2 className="w-3.5 h-3.5" />
                  {busy
                    ? t("settings.skills.overridingBtn")
                    : t("settings.skills.overrideBtn")}
                </button>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
};
