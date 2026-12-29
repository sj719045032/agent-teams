import React from "react";
import type { SkillDef } from "../../types";
import { useI18n } from "../../i18n";
import { SkillIcon } from "./SkillIcon";
import { MentionPalette } from "./MentionPalette";
import type {
  MentionCategoryFilter,
  MentionEntityKind,
  MentionPaletteGroup,
} from "./mentionHelpers";
import type { ComposerPaletteItem } from "./useComposerPalette";

interface SlashSkillGroup {
  category: string;
  label: string;
  items: SkillDef[];
}

interface ComposerPalettePopupProps {
  mode: "slash" | "mention";
  paletteListRef: React.RefObject<HTMLDivElement | null>;
  safePaletteIdx: number;
  onHoverIdx: (idx: number) => void;
  onSelect: (item: ComposerPaletteItem) => void;
  showSkillCategories: boolean;
  filteredSlashSkills: SkillDef[];
  groupedSlashSkills: SlashSkillGroup[];
  allMentionGroups: MentionPaletteGroup[];
  mentionGroups: MentionPaletteGroup[];
  mentionFilter: MentionCategoryFilter;
  onMentionFilterChange: (filter: MentionCategoryFilter) => void;
}

export const ComposerPalettePopup: React.FC<ComposerPalettePopupProps> = ({
  mode,
  paletteListRef,
  safePaletteIdx,
  onHoverIdx,
  onSelect,
  showSkillCategories,
  filteredSlashSkills,
  groupedSlashSkills,
  allMentionGroups,
  mentionGroups,
  mentionFilter,
  onMentionFilterChange,
}) => {
  const { t } = useI18n();

  const renderSlashSkillRow = (skill: SkillDef, idx: number) => {
    const active = idx === safePaletteIdx;
    const wsLabel = skill.projectName
      ? `${t("composer.skillSourceWorkspace")} · ${skill.projectName}`
      : t("composer.skillSourceWorkspace");

    return (
      <button
        key={skill.id}
        type="button"
        data-palette-active={active ? "true" : undefined}
        onMouseEnter={() => onHoverIdx(idx)}
        onMouseDown={(e) => {
          e.preventDefault();
          onSelect({ kind: "slash", key: skill.id, skill });
        }}
        className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
          active
            ? "bg-indigo-500/20 text-slate-100"
            : "text-slate-300 hover:bg-tint"
        }`}
      >
        <div className="flex items-center gap-2.5 min-w-0">
          <SkillIcon icon={skill.icon} />
          <span className="font-mono text-[12px] font-semibold text-indigo-300 shrink-0">
            {skill.cmd}
          </span>
          <span className="text-[12.5px] font-medium truncate">
            {skill.label}
          </span>
        </div>
        <div className="flex items-center gap-2 min-w-0 max-w-[52%] justify-end">
          <span className="text-[11px] text-slate-400 truncate">
            {skill.desc}
          </span>
          {skill.source === "user" && (
            <span className="px-1.5 py-0.5 rounded text-[10px] font-medium bg-violet-500/12 text-violet-300/90 border border-violet-400/20 shrink-0 leading-none">
              {t("composer.skillSourceUser")}
            </span>
          )}
          {skill.source === "workspace" && (
            <span
              title={wsLabel}
              className="px-1.5 py-0.5 rounded text-[10px] font-medium bg-emerald-500/12 text-emerald-300/90 border border-emerald-400/20 shrink-0 max-w-[140px] truncate leading-none"
            >
              {wsLabel}
            </span>
          )}
        </div>
      </button>
    );
  };

  return (
    <div className="absolute bottom-full left-0 right-0 mb-2 z-20 rounded-xl bg-card-header border border-indigo-400/30 shadow-[0_14px_40px_rgba(0,0,0,0.65)] overflow-hidden">
      <div className="px-3 py-1.5 border-b border-line-subtle flex items-center justify-between gap-2 text-[11px] text-slate-400">
        <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
          <span>
            {mode === "slash"
              ? t("composer.paletteSlashHeader")
              : t("composer.paletteMentionHeader")}
          </span>
          {mode === "mention" && allMentionGroups.length >= 2 && (
            <div className="inline-flex items-center gap-1 ml-1">
              {(
                [
                  {
                    id: "all" as const,
                    label: t("composer.mentionFilterAll"),
                    count: allMentionGroups.reduce(
                      (sum, g) => sum + g.totalCount,
                      0
                    ),
                  },
                  ...allMentionGroups.map((g) => ({
                    id: g.kind as MentionCategoryFilter,
                    label:
                      g.kind === "team"
                        ? t("composer.badgeTeam")
                        : g.kind === "task"
                        ? t("composer.badgeTask")
                        : t("composer.badgeProject"),
                    count: g.totalCount,
                  })),
                ] as Array<{
                  id: MentionCategoryFilter;
                  label: string;
                  count: number;
                }>
              ).map((tab) => {
                const activeTab = mentionFilter === tab.id;
                return (
                  <button
                    key={tab.id}
                    type="button"
                    onMouseDown={(e) => {
                      e.preventDefault();
                      onMentionFilterChange(tab.id);
                    }}
                    className={`px-1.5 py-0.5 rounded text-[10px] leading-none transition-colors cursor-pointer ${
                      activeTab
                        ? "bg-indigo-500/25 text-indigo-200 border border-indigo-400/40"
                        : "text-slate-400 hover:text-slate-200 hover:bg-tint border border-transparent"
                    }`}
                  >
                    {tab.label}
                    <span className="ml-0.5 opacity-70">{tab.count}</span>
                  </button>
                );
              })}
            </div>
          )}
        </div>
        <span className="font-mono text-[10px] text-slate-500 shrink-0">
          {mode === "mention"
            ? t("composer.paletteMentionKeyHint")
            : t("composer.paletteKeyHint")}
        </span>
      </div>
      <div ref={paletteListRef} className="max-h-80 overflow-y-auto p-1">
        {mode === "slash" ? (
          showSkillCategories ? (
            (() => {
              let flatIdx = 0;
              return groupedSlashSkills.map((group) => (
                <div key={group.category} className="mb-1 last:mb-0">
                  <div className="px-2.5 pt-1.5 pb-1 text-[10.5px] font-medium tracking-wide text-slate-500 select-none">
                    {group.label}
                  </div>
                  {group.items.map((skill) =>
                    renderSlashSkillRow(skill, flatIdx++)
                  )}
                </div>
              ));
            })()
          ) : (
            filteredSlashSkills.map((skill, idx) =>
              renderSlashSkillRow(skill, idx)
            )
          )
        ) : (
          <MentionPalette
            groups={mentionGroups}
            activeIdx={safePaletteIdx}
            onHoverIdx={onHoverIdx}
            onSelect={onSelect}
            onExpandGroup={(kind: MentionEntityKind) =>
              onMentionFilterChange(kind)
            }
          />
        )}
      </div>
    </div>
  );
};
