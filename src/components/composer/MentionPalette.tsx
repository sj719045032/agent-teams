import React from "react";
import { useI18n } from "../../i18n";
import { formatTaskProjectLabel } from "../../store/appStore";
import {
  isTaskError,
  isTaskRunning,
  isTaskStopped,
  isTaskWaitingInput,
} from "../../utils/status";
import { MENTION_VISUAL_CONFIG } from "./MentionChip";
import type {
  MentionEntityKind,
  MentionPaletteEntry,
  MentionPaletteGroup,
} from "./mentionHelpers";

interface MentionPaletteProps {
  groups: MentionPaletteGroup[];
  activeIdx: number;
  onHoverIdx: (idx: number) => void;
  onSelect: (entry: MentionPaletteEntry) => void;
  onExpandGroup?: (kind: MentionEntityKind) => void;
}

/**
 * Grouped `@` candidate list aligned with structured MentionChip icons and semantic colors.
 * Groups in active-first order: Active Teams -> Active Tasks -> Projects (by recency).
 */
export const MentionPalette: React.FC<MentionPaletteProps> = React.memo(
  ({ groups, activeIdx, onHoverIdx, onSelect, onExpandGroup }) => {
    const { t } = useI18n();

    const groupTitle = (kind: MentionEntityKind): string => {
      switch (kind) {
        case "project":
          return t("composer.mentionGroupProjects");
        case "team":
          return t("composer.mentionGroupTeams");
        case "task":
          return t("composer.mentionGroupTasks");
      }
    };

    let flatIdx = 0;

    return (
      <>
        {groups.map((group) => (
          <div key={group.kind} className="mb-1 last:mb-0">
            <div className="px-2.5 pt-1.5 pb-1 text-[10.5px] font-medium tracking-wide text-slate-500 select-none">
              {groupTitle(group.kind)}
            </div>
            {group.items.map((entry) => {
              const idx = flatIdx++;
              const active = idx === activeIdx;
              const visual = MENTION_VISUAL_CONFIG[entry.kind];
              const Icon = visual.icon;

              if (entry.kind === "project") {
                return (
                  <button
                    key={entry.key}
                    type="button"
                    data-palette-active={active ? "true" : undefined}
                    onMouseEnter={() => onHoverIdx(idx)}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      onSelect(entry);
                    }}
                    className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
                      active
                        ? "bg-indigo-500/20 text-slate-100"
                        : "text-slate-300 hover:bg-tint"
                    }`}
                  >
                    <div className="flex items-center gap-2 min-w-0">
                      <Icon
                        className={`w-3.5 h-3.5 shrink-0 ${visual.paletteIcon}`}
                      />
                      <span className="text-[12.5px] font-medium text-slate-100 shrink-0">
                        {entry.project.name}
                      </span>
                      {entry.project.description && (
                        <span className="text-[11px] text-slate-400 truncate">
                          {entry.project.description}
                        </span>
                      )}
                    </div>
                    <span
                      className={`text-[10px] px-1.5 py-0.5 rounded border leading-none shrink-0 ${visual.paletteBadge}`}
                    >
                      {t("composer.badgeProject")}
                    </span>
                  </button>
                );
              }

              if (entry.kind === "team") {
                const { team, members } = entry.teamDetail;
                const memberPreview = members
                  .slice(0, 3)
                  .map((m) => `@${m.memberName || m.id.slice(0, 6)}`)
                  .join(" ");
                return (
                  <button
                    key={entry.key}
                    type="button"
                    data-palette-active={active ? "true" : undefined}
                    onMouseEnter={() => onHoverIdx(idx)}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      onSelect(entry);
                    }}
                    className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
                      active
                        ? "bg-indigo-500/20 text-slate-100"
                        : "text-slate-300 hover:bg-tint"
                    }`}
                  >
                    <div className="flex items-center gap-2 min-w-0">
                      <Icon
                        className={`w-3.5 h-3.5 shrink-0 ${visual.paletteIcon}`}
                      />
                      <span className="text-[12.5px] font-medium text-slate-100 truncate">
                        {team.title}
                      </span>
                      {memberPreview && (
                        <span className="text-[11px] font-mono text-slate-400 truncate hidden sm:inline">
                          {memberPreview}
                        </span>
                      )}
                    </div>
                    <span
                      className={`text-[10px] px-1.5 py-0.5 rounded border leading-none shrink-0 ${visual.paletteBadge}`}
                    >
                      {t("composer.badgeTeam")}
                    </span>
                  </button>
                );
              }

              const statusDot = isTaskRunning(entry.task)
                ? "bg-sky-400"
                : isTaskWaitingInput(entry.task)
                ? "bg-amber-400"
                : isTaskError(entry.task)
                ? "bg-rose-400"
                : isTaskStopped(entry.task)
                ? "bg-slate-400"
                : "bg-teal-400";

              return (
                <button
                  key={entry.key}
                  type="button"
                  data-palette-active={active ? "true" : undefined}
                  onMouseEnter={() => onHoverIdx(idx)}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    onSelect(entry);
                  }}
                  className={`w-full flex items-center justify-between gap-3 px-2.5 py-2 rounded-lg text-left transition-colors cursor-pointer ${
                    active
                      ? "bg-indigo-500/20 text-slate-100"
                      : "text-slate-300 hover:bg-tint"
                  }`}
                >
                  <div className="flex items-center gap-2 min-w-0">
                    <Icon
                      className={`w-3.5 h-3.5 shrink-0 ${visual.paletteIcon}`}
                    />
                    <span
                      className={`w-1.5 h-1.5 rounded-full shrink-0 ${statusDot}`}
                    />
                    <span className="text-[12.5px] text-slate-100 truncate">
                      {entry.task.title}
                    </span>
                    <span className="text-[11px] text-slate-400 shrink-0">
                      ·{" "}
                      {formatTaskProjectLabel(
                        entry.task,
                        t("common.generalWorkspace")
                      )}
                    </span>
                  </div>
                  <span
                    className={`text-[10px] px-1.5 py-0.5 rounded border leading-none shrink-0 ${visual.paletteBadge}`}
                  >
                    {t("composer.badgeTask")}
                  </span>
                </button>
              );
            })}
            {group.totalCount > group.items.length && (
              <button
                type="button"
                onMouseDown={(e) => {
                  e.preventDefault();
                  onExpandGroup?.(group.kind);
                }}
                className="w-full text-left px-2.5 py-1.5 text-[11px] text-indigo-300/85 hover:text-indigo-200 hover:bg-tint rounded-lg transition-colors cursor-pointer"
              >
                {t("composer.mentionMoreItems", {
                  count: group.totalCount - group.items.length,
                })}
              </button>
            )}
          </div>
        ))}
      </>
    );
  }
);
