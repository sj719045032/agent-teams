import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUpRight,
  BookmarkPlus,
  LayoutTemplate,
  Pencil,
  Plus,
  Search,
  Star,
  Trash2,
  X,
} from "lucide-react";
import type { Project, SkillDef } from "../../types";
import { useI18n } from "../../i18n";
import { appStoreActions } from "../../store/appStore";
import type { ComposerMention } from "./mentionHelpers";
import { SkillIcon } from "./SkillIcon";
import {
  ComposerTemplateForm,
  EMPTY_TEMPLATE_FORM,
  type TemplateDraftFormState,
} from "./ComposerTemplateForm";
import {
  buildPromptTemplateApplication,
  deleteCustomPromptTemplate,
  loadCustomPromptTemplates,
  loadPinnedTemplateIds,
  loadRecentTemplateIds,
  recordRecentTemplateUse,
  resolvePromptTemplates,
  togglePinnedTemplateId,
  upsertCustomPromptTemplate,
  type AppliedTemplatePlan,
  type PromptTemplate,
  type PromptTemplateFilter,
} from "../../utils/promptTemplates";

interface ComposerTemplateMenuProps {
  projects: Project[];
  skills: SkillDef[];
  currentMentions: ComposerMention[];
  currentDraftText: string;
  currentSkillId: string | null;
  disabled?: boolean;
  onApplyTemplate: (plan: AppliedTemplatePlan) => void;
}

export const ComposerTemplateMenu: React.FC<ComposerTemplateMenuProps> = ({
  projects,
  skills,
  currentMentions,
  currentDraftText,
  currentSkillId,
  disabled = false,
  onApplyTemplate,
}) => {
  const { t, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<PromptTemplateFilter>("all");
  const [activeIdx, setActiveIdx] = useState(0);
  const [selectedProjectId, setSelectedProjectId] = useState<string>("");
  const [customTemplates, setCustomTemplates] = useState<PromptTemplate[]>(() =>
    loadCustomPromptTemplates()
  );
  const [pinnedIds, setPinnedIds] = useState<string[]>(() =>
    loadPinnedTemplateIds()
  );
  const [recentIds, setRecentIds] = useState<string[]>(() =>
    loadRecentTemplateIds()
  );
  const [formOpen, setFormOpen] = useState(false);
  const [form, setForm] = useState<TemplateDraftFormState>(EMPTY_TEMPLATE_FORM);

  const containerRef = useRef<HTMLDivElement>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const existingProjectMentionId = useMemo(
    () => currentMentions.find((m) => m.kind === "project")?.id ?? "",
    [currentMentions]
  );

  useEffect(() => {
    if (!open) return;
    setCustomTemplates(loadCustomPromptTemplates());
    setPinnedIds(loadPinnedTemplateIds());
    setRecentIds(loadRecentTemplateIds());
    setSelectedProjectId((prev) => {
      if (existingProjectMentionId) return existingProjectMentionId;
      if (prev && projects.some((p) => p.id === prev)) return prev;
      return projects.length === 1 ? projects[0].id : "";
    });
    requestAnimationFrame(() => {
      searchInputRef.current?.focus();
    });
  }, [open, existingProjectMentionId, projects]);

  useEffect(() => {
    if (!open) return;
    const onMouseDown = (e: MouseEvent) => {
      if (
        containerRef.current &&
        !containerRef.current.contains(e.target as Node)
      ) {
        setOpen(false);
        setFormOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        if (formOpen) {
          setFormOpen(false);
        } else {
          setOpen(false);
        }
      }
    };
    document.addEventListener("mousedown", onMouseDown);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("mousedown", onMouseDown);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open, formOpen]);

  const templates = useMemo(
    () =>
      resolvePromptTemplates(locale, {
        customTemplates,
        pinnedIds,
        recentIds,
        category: filter,
        query,
      }),
    [locale, customTemplates, pinnedIds, recentIds, filter, query]
  );

  useEffect(() => {
    setActiveIdx(0);
  }, [filter, query, open]);

  const targetProject = useMemo(
    () => projects.find((p) => p.id === selectedProjectId) ?? null,
    [projects, selectedProjectId]
  );

  const skillCmdById = useMemo(() => {
    const map = new Map<string, string>();
    for (const s of skills) map.set(s.id.toLowerCase(), s.cmd);
    return map;
  }, [skills]);

  const handleSelectTemplate = (tpl: PromptTemplate, forceEdit = false) => {
    setRecentIds(recordRecentTemplateUse(tpl.id));
    const plan = buildPromptTemplateApplication(tpl, {
      currentMentions,
      targetProject: tpl.needsProject ? targetProject : null,
      availableSkills: skills,
      forceEdit,
      replaceProjectMentions: Boolean(tpl.needsProject),
    });
    setOpen(false);
    setFormOpen(false);
    onApplyTemplate(plan);
  };

  const handleOpenCreateForm = (fromDraft: boolean) => {
    const draft = currentDraftText.trim();
    setForm({
      ...EMPTY_TEMPLATE_FORM,
      prompt: fromDraft ? draft : "",
      title: fromDraft ? draft.slice(0, 22) : "",
      skillId: fromDraft ? currentSkillId : null,
      needsProject: fromDraft
        ? currentMentions.some((m) => m.kind === "project")
        : false,
    });
    setFormOpen(true);
  };

  const handleOpenEditForm = (tpl: PromptTemplate) => {
    setForm({
      editingId: tpl.id,
      title: tpl.title,
      description: tpl.description,
      prompt: tpl.prompt,
      category: tpl.category,
      needsProject: Boolean(tpl.needsProject),
      autoSend: Boolean(tpl.autoSend),
      skillId: tpl.skillId ?? null,
    });
    setFormOpen(true);
  };

  const handleSaveForm = (e: React.FormEvent) => {
    e.preventDefault();
    if (!form.title.trim() || !form.prompt.trim()) return;
    const next = upsertCustomPromptTemplate({
      id: form.editingId,
      title: form.title,
      description: form.description,
      prompt: form.prompt,
      category: form.category,
      skillId: form.skillId,
      needsProject: form.needsProject,
      autoSend: form.autoSend,
    });
    setCustomTemplates(next);
    setFormOpen(false);
    setForm(EMPTY_TEMPLATE_FORM);
    appStoreActions.pushToast({
      type: "success",
      text: t("composer.templates.savedToast"),
    });
  };

  const handleDeleteCustom = (id: string) => {
    setCustomTemplates(deleteCustomPromptTemplate(id));
    setPinnedIds(loadPinnedTemplateIds());
    setRecentIds(loadRecentTemplateIds());
    appStoreActions.pushToast({
      type: "info",
      text: t("composer.templates.deletedToast"),
    });
  };

  const handleTogglePin = (id: string) => {
    setPinnedIds(togglePinnedTemplateId(id));
  };

  const safeIdx =
    templates.length > 0 ? Math.min(activeIdx, templates.length - 1) : 0;

  useEffect(() => {
    if (!open || formOpen || templates.length === 0) return;
    const activeEl = listRef.current?.querySelector<HTMLElement>(
      '[data-template-active="true"]'
    );
    activeEl?.scrollIntoView({ block: "nearest" });
  }, [open, formOpen, safeIdx, templates.length]);

  const handleSearchKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (templates.length === 0) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActiveIdx((i) => (i + 1) % templates.length);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActiveIdx((i) => (i - 1 + templates.length) % templates.length);
    } else if (e.key === "Enter") {
      e.preventDefault();
      const chosen = templates[safeIdx] ?? templates[0];
      if (chosen) handleSelectTemplate(chosen, e.shiftKey);
    }
  };

  const categoryTabs: Array<{
    key: PromptTemplateFilter;
    label: string;
    count?: number;
  }> = [
    { key: "all", label: t("composer.templates.filterAll") },
    {
      key: "pinned",
      label: t("composer.templates.filterPinned"),
      count: pinnedIds.length || undefined,
    },
    { key: "build", label: t("composer.templates.filterBuild") },
    { key: "inspect", label: t("composer.templates.filterInspect") },
    { key: "ops", label: t("composer.templates.filterOps") },
    {
      key: "custom",
      label: t("composer.templates.filterCustom"),
      count: customTemplates.length || undefined,
    },
  ];

  return (
    <div ref={containerRef} className="relative">
      <button
        type="button"
        data-testid="composer-templates-trigger"
        disabled={disabled}
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        title={t("composer.templatesMenuTitle")}
        className={`group inline-flex items-center gap-1.5 px-2 py-1 rounded-md text-[11.5px] transition-colors cursor-pointer disabled:opacity-35 ${
          open
            ? "text-indigo-200 bg-indigo-500/20 border border-indigo-400/35"
            : "text-slate-400 hover:text-indigo-200 hover:bg-tint border border-transparent"
        }`}
      >
        <LayoutTemplate className="w-3.5 h-3.5 shrink-0" />
        <span className="hidden sm:inline">{t("composer.templatesMenu")}</span>
      </button>

      {open && (
        <div
          data-testid="composer-templates-popover"
          className="absolute bottom-full left-0 mb-2 z-30 w-[468px] max-w-[92vw] rounded-2xl bg-card border border-indigo-400/30 shadow-[0_18px_50px_rgba(0,0,0,0.72)] overflow-hidden"
        >
          {/* Header */}
          <div className="px-3.5 py-2.5 border-b border-line-subtle bg-card-header flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 min-w-0">
              <LayoutTemplate className="w-3.5 h-3.5 text-indigo-400 shrink-0" />
              <span className="text-[12px] font-semibold text-slate-100 truncate">
                {formOpen
                  ? form.editingId
                    ? t("composer.templates.formEditTitle")
                    : t("composer.templates.formCreateTitle")
                  : t("composer.templates.header")}
              </span>
            </div>
            <div className="flex items-center gap-1 shrink-0">
              {!formOpen && currentDraftText.trim().length > 0 && (
                <button
                  type="button"
                  data-testid="composer-templates-save-draft"
                  onClick={() => handleOpenCreateForm(true)}
                  title={t("composer.templates.saveDraftTitle")}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-emerald-200 bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/25 cursor-pointer"
                >
                  <BookmarkPlus className="w-3 h-3" />
                  <span>{t("composer.templates.saveDraftBtn")}</span>
                </button>
              )}
              {!formOpen ? (
                <button
                  type="button"
                  data-testid="composer-templates-new-btn"
                  onClick={() => handleOpenCreateForm(false)}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium text-indigo-200 bg-indigo-500/18 hover:bg-indigo-500/28 border border-indigo-400/30 cursor-pointer"
                >
                  <Plus className="w-3 h-3" />
                  <span>{t("composer.templates.newBtn")}</span>
                </button>
              ) : (
                <button
                  type="button"
                  onClick={() => setFormOpen(false)}
                  className="p-1 rounded-md text-slate-400 hover:text-slate-100 hover:bg-tint cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              )}
            </div>
          </div>

          {formOpen ? (
            <ComposerTemplateForm
              form={form}
              onChange={setForm}
              onSubmit={handleSaveForm}
              onCancel={() => setFormOpen(false)}
            />
          ) : (
            <>
              {/* Search + Category Filter Tabs */}
              <div className="px-3 pt-2 pb-1.5 border-b border-line-subtle bg-panel space-y-2">
                <div className="flex items-center gap-2 px-2.5 py-1 rounded-lg bg-tint border border-line-subtle focus-within:border-indigo-400/45 transition-colors">
                  <Search className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                  <input
                    ref={searchInputRef}
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                    onKeyDown={handleSearchKeyDown}
                    placeholder={t("composer.templates.searchPlaceholder")}
                    className="w-full bg-transparent text-[12px] text-slate-200 placeholder:text-slate-500 focus:outline-none"
                  />
                  {query && (
                    <button
                      type="button"
                      onClick={() => setQuery("")}
                      className="p-0.5 rounded text-slate-500 hover:text-slate-200 cursor-pointer"
                    >
                      <X className="w-3 h-3" />
                    </button>
                  )}
                </div>

                <div className="flex items-center gap-1 flex-wrap">
                  {categoryTabs.map((tab) => {
                    const active = filter === tab.key;
                    return (
                      <button
                        key={tab.key}
                        type="button"
                        onClick={() => setFilter(tab.key)}
                        className={`px-2 py-0.5 rounded-md text-[11px] font-medium transition-colors cursor-pointer ${
                          active
                            ? "bg-indigo-500/22 text-indigo-100 border border-indigo-400/35"
                            : "text-slate-400 hover:text-slate-200 hover:bg-tint border border-transparent"
                        }`}
                      >
                        {tab.label}
                        {tab.count ? (
                          <span className="ml-1 text-[10px] opacity-75 tabular-nums">
                            {tab.count}
                          </span>
                        ) : null}
                      </button>
                    );
                  })}
                </div>

                {projects.length > 0 && (
                  <div className="flex items-center gap-1.5 overflow-x-auto pb-0.5">
                    <span className="text-[10.5px] text-slate-500 shrink-0">
                      {t("composer.templates.targetProjectLabel")}:
                    </span>
                    <button
                      type="button"
                      onClick={() => setSelectedProjectId("")}
                      className={`px-1.5 py-0.5 rounded text-[10.5px] shrink-0 transition-colors cursor-pointer ${
                        !selectedProjectId
                          ? "bg-tint-strong text-slate-200 border border-line"
                          : "text-slate-500 hover:text-slate-300 hover:bg-tint border border-transparent"
                      }`}
                    >
                      {t("composer.templates.targetProjectNone")}
                    </button>
                    {projects.map((p) => {
                      const active = selectedProjectId === p.id;
                      return (
                        <button
                          key={p.id}
                          type="button"
                          onClick={() => setSelectedProjectId(p.id)}
                          className={`px-1.5 py-0.5 rounded text-[10.5px] font-mono shrink-0 max-w-[120px] truncate transition-colors cursor-pointer ${
                            active
                              ? "bg-emerald-500/18 text-emerald-200 border border-emerald-400/35"
                              : "text-slate-400 hover:text-slate-200 hover:bg-tint border border-transparent"
                          }`}
                          title={p.name}
                        >
                          @{p.name}
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>

              {/* Template Rows */}
              <div
                ref={listRef}
                className="max-h-[300px] overflow-y-auto p-1.5 space-y-0.5"
              >
                {templates.length === 0 ? (
                  <div className="py-8 px-4 text-center text-[12px] text-slate-500">
                    {filter === "pinned"
                      ? t("composer.templates.emptyPinned")
                      : filter === "custom"
                      ? t("composer.templates.emptyCustom")
                      : t("composer.templates.emptySearch")}
                  </div>
                ) : (
                  templates.map((tpl, idx) => {
                    const active = idx === safeIdx;
                    const skillCmd = tpl.skillId
                      ? skillCmdById.get(tpl.skillId.toLowerCase())
                      : undefined;
                    return (
                      <div
                        key={tpl.id}
                        data-testid={`template-row-${tpl.id}`}
                        data-template-active={active ? "true" : undefined}
                        onMouseEnter={() => setActiveIdx(idx)}
                        onClick={(e) => handleSelectTemplate(tpl, e.shiftKey)}
                        title={
                          tpl.autoSend
                            ? t("composer.templates.hintSendOrEdit")
                            : t("composer.templates.hintFill")
                        }
                        className={`group flex items-start justify-between gap-2 px-2.5 py-2 rounded-xl transition-colors cursor-pointer ${
                          active
                            ? "bg-indigo-500/16 text-slate-100"
                            : "hover:bg-tint text-slate-200"
                        }`}
                      >
                        <div className="flex items-start gap-2 min-w-0 flex-1">
                          <SkillIcon
                            icon={tpl.icon}
                            className="w-3.5 h-3.5 mt-0.5"
                          />
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1.5 flex-wrap">
                              <span className="text-[12.5px] font-medium text-slate-100 truncate">
                                {tpl.title}
                              </span>
                              {skillCmd && (
                                <span className="px-1 py-0.2 rounded bg-indigo-500/16 border border-indigo-400/25 font-mono text-[10px] text-indigo-300 leading-none">
                                  {skillCmd}
                                </span>
                              )}
                              {tpl.source === "custom" && (
                                <span className="px-1 py-0.2 rounded bg-violet-500/15 border border-violet-400/25 text-[10px] text-violet-300 leading-none">
                                  {t("composer.templates.customBadge")}
                                </span>
                              )}
                            </div>
                            <p className="text-[11px] text-slate-400 line-clamp-1 mt-0.5">
                              {tpl.description || tpl.prompt}
                            </p>
                          </div>
                        </div>

                        <div
                          className="flex items-center gap-0.5 shrink-0 pt-0.5"
                          onClick={(e) => e.stopPropagation()}
                        >
                          <span
                            className={`inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[10px] font-medium mr-0.5 ${
                              tpl.autoSend
                                ? "bg-emerald-500/14 text-emerald-300 border border-emerald-400/25"
                                : "bg-tint text-slate-400 border border-line-subtle"
                            }`}
                          >
                            {tpl.autoSend
                              ? t("composer.templates.autoSendBadge")
                              : t("composer.templates.fillBadge")}
                            {tpl.autoSend && (
                              <ArrowUpRight className="w-2.5 h-2.5" />
                            )}
                          </span>

                          <button
                            type="button"
                            data-testid={`template-pin-${tpl.id}`}
                            onClick={() => handleTogglePin(tpl.id)}
                            title={
                              tpl.pinned
                                ? t("composer.templates.unpinTitle")
                                : t("composer.templates.pinTitle")
                            }
                            className={`p-1 rounded-md transition-colors cursor-pointer ${
                              tpl.pinned
                                ? "text-amber-400 hover:bg-amber-500/15"
                                : "text-slate-500 opacity-70 group-hover:opacity-100 hover:text-amber-300 hover:bg-tint-strong"
                            }`}
                          >
                            <Star
                              className={`w-3 h-3 ${
                                tpl.pinned ? "fill-current" : ""
                              }`}
                            />
                          </button>

                          {tpl.source === "custom" && (
                            <>
                              <button
                                type="button"
                                onClick={() => handleOpenEditForm(tpl)}
                                title={t("composer.templates.editTitle")}
                                className="p-1 rounded-md text-slate-500 opacity-70 group-hover:opacity-100 hover:text-slate-100 hover:bg-tint-strong cursor-pointer"
                              >
                                <Pencil className="w-3 h-3" />
                              </button>
                              <button
                                type="button"
                                onClick={() => handleDeleteCustom(tpl.id)}
                                title={t("composer.templates.deleteTitle")}
                                className="p-1 rounded-md text-slate-500 opacity-70 group-hover:opacity-100 hover:text-rose-300 hover:bg-rose-500/15 cursor-pointer"
                              >
                                <Trash2 className="w-3 h-3" />
                              </button>
                            </>
                          )}
                        </div>
                      </div>
                    );
                  })
                )}
              </div>

              {/* Footer hint */}
              <div className="px-3 py-1.5 border-t border-line-subtle bg-panel text-[10px] font-mono text-slate-500">
                {t("composer.templates.footerKeyHint")}
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
};
