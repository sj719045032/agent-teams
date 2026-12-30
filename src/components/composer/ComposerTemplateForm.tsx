import React from "react";
import { useI18n } from "../../i18n";
import type { PromptTemplateCategory } from "../../utils/promptTemplates";

export interface TemplateDraftFormState {
  editingId?: string;
  title: string;
  description: string;
  prompt: string;
  category: PromptTemplateCategory;
  needsProject: boolean;
  autoSend: boolean;
  skillId: string | null;
}

export const EMPTY_TEMPLATE_FORM: TemplateDraftFormState = {
  title: "",
  description: "",
  prompt: "",
  category: "custom",
  needsProject: false,
  autoSend: false,
  skillId: null,
};

interface ComposerTemplateFormProps {
  form: TemplateDraftFormState;
  onChange: React.Dispatch<React.SetStateAction<TemplateDraftFormState>>;
  onSubmit: (e: React.FormEvent) => void;
  onCancel: () => void;
}

export const ComposerTemplateForm: React.FC<ComposerTemplateFormProps> = ({
  form,
  onChange,
  onSubmit,
  onCancel,
}) => {
  const { t } = useI18n();

  return (
    <form onSubmit={onSubmit} className="p-3.5 space-y-2.5 bg-panel">
      <div className="grid grid-cols-3 gap-2">
        <div className="col-span-2 space-y-1">
          <label className="text-[11px] text-slate-400">
            {t("composer.templates.formNameLabel")}
          </label>
          <input
            type="text"
            value={form.title}
            onChange={(e) =>
              onChange((prev) => ({ ...prev, title: e.target.value }))
            }
            placeholder={t("composer.templates.formNamePlaceholder")}
            className="w-full px-2.5 py-1.5 rounded-lg bg-field border border-line text-[12px] text-slate-100 placeholder:text-slate-500 focus:outline-none focus:border-indigo-400/50"
            autoFocus
          />
        </div>
        <div className="space-y-1">
          <label className="text-[11px] text-slate-400">
            {t("composer.templates.formCategoryLabel")}
          </label>
          <select
            value={form.category}
            onChange={(e) =>
              onChange((prev) => ({
                ...prev,
                category: e.target.value as PromptTemplateCategory,
              }))
            }
            className="w-full px-2 py-1.5 rounded-lg bg-field border border-line text-[12px] text-slate-200 focus:outline-none focus:border-indigo-400/50"
          >
            <option value="custom">
              {t("composer.templates.filterCustom")}
            </option>
            <option value="build">{t("composer.templates.filterBuild")}</option>
            <option value="inspect">
              {t("composer.templates.filterInspect")}
            </option>
            <option value="ops">{t("composer.templates.filterOps")}</option>
          </select>
        </div>
      </div>

      <div className="space-y-1">
        <label className="text-[11px] text-slate-400">
          {t("composer.templates.formDescLabel")}
        </label>
        <input
          type="text"
          value={form.description}
          onChange={(e) =>
            onChange((prev) => ({ ...prev, description: e.target.value }))
          }
          placeholder={t("composer.templates.formDescPlaceholder")}
          className="w-full px-2.5 py-1.5 rounded-lg bg-field border border-line text-[12px] text-slate-100 placeholder:text-slate-500 focus:outline-none focus:border-indigo-400/50"
        />
      </div>

      <div className="space-y-1">
        <label className="text-[11px] text-slate-400">
          {t("composer.templates.formPromptLabel")}
        </label>
        <textarea
          rows={3}
          value={form.prompt}
          onChange={(e) =>
            onChange((prev) => ({ ...prev, prompt: e.target.value }))
          }
          placeholder={t("composer.templates.formPromptPlaceholder")}
          className="w-full resize-none px-2.5 py-1.5 rounded-lg bg-field border border-line text-[12px] text-slate-100 placeholder:text-slate-500 focus:outline-none focus:border-indigo-400/50"
        />
      </div>

      <div className="flex flex-col gap-1.5 text-[11.5px] text-slate-300">
        <label className="inline-flex items-center gap-2 cursor-pointer">
          <input
            type="checkbox"
            checked={form.needsProject}
            onChange={(e) =>
              onChange((prev) => ({ ...prev, needsProject: e.target.checked }))
            }
            className="rounded border-line accent-indigo-500"
          />
          <span>{t("composer.templates.formNeedsProject")}</span>
        </label>
        <label className="inline-flex items-center gap-2 cursor-pointer">
          <input
            type="checkbox"
            checked={form.autoSend}
            onChange={(e) =>
              onChange((prev) => ({ ...prev, autoSend: e.target.checked }))
            }
            className="rounded border-line accent-indigo-500"
          />
          <span>{t("composer.templates.formAutoSend")}</span>
        </label>
      </div>

      <div className="pt-1 flex items-center justify-end gap-1.5">
        <button
          type="button"
          onClick={onCancel}
          className="px-2.5 py-1 rounded-lg text-[11.5px] text-slate-400 hover:text-slate-100 hover:bg-tint cursor-pointer"
        >
          {t("common.actions.cancel")}
        </button>
        <button
          type="submit"
          disabled={!form.title.trim() || !form.prompt.trim()}
          className="px-3 py-1 rounded-lg text-[11.5px] font-medium text-white bg-indigo-600 hover:bg-indigo-500 disabled:opacity-45 cursor-pointer"
        >
          {t("common.actions.save")}
        </button>
      </div>
    </form>
  );
};
