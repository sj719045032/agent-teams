import { useEffect, useMemo, useRef, useState } from "react";
import type { Project, SkillDef, Task, TeamDetail } from "../../types";
import { filterSkills, groupSkills } from "./skillHelpers";
import {
  buildMentionPaletteGroups,
  flattenMentionGroups,
  type ComposerMention,
  type MentionCategoryFilter,
  type MentionPaletteEntry,
} from "./mentionHelpers";

export type ComposerPaletteItem =
  | { kind: "slash"; key: string; skill: SkillDef }
  | MentionPaletteEntry;

interface UseComposerPaletteParams {
  input: string;
  selectedSkill: SkillDef | null;
  skills: SkillDef[];
  projects: Project[];
  activeTeams: TeamDetail[];
  activeTasks: Task[];
  mentions: ComposerMention[];
}

export function useComposerPalette({
  input,
  selectedSkill,
  skills,
  projects,
  activeTeams,
  activeTasks,
  mentions,
}: UseComposerPaletteParams) {
  const [paletteIdx, setPaletteIdx] = useState(0);
  const [mentionFilter, setMentionFilter] =
    useState<MentionCategoryFilter>("all");
  const [paletteDismissedFor, setPaletteDismissedFor] = useState<string | null>(
    null
  );
  const paletteListRef = useRef<HTMLDivElement>(null);

  const triggerMatch = useMemo(() => {
    if (paletteDismissedFor === input) return null;
    if (!selectedSkill) {
      const slashMatch = input.match(/^\/([^\s/]*)$/);
      if (slashMatch) {
        return {
          mode: "slash" as const,
          query: slashMatch[1].toLowerCase(),
          start: 0,
        };
      }
    }
    const mentionMatch = input.match(/(^|\s)@([^\s@]*)$/);
    if (mentionMatch) {
      const start = input.length - mentionMatch[2].length - 1;
      return {
        mode: "mention" as const,
        query: mentionMatch[2].toLowerCase(),
        start,
      };
    }
    return null;
  }, [input, paletteDismissedFor, selectedSkill]);

  const filteredSlashSkills = useMemo(() => {
    if (!triggerMatch || triggerMatch.mode !== "slash") return [];
    return filterSkills(skills, triggerMatch.query);
  }, [triggerMatch, skills]);

  const showSkillCategories = filteredSlashSkills.length > 6;

  const groupedSlashSkills = useMemo(() => {
    if (!showSkillCategories) return [];
    return groupSkills(filteredSlashSkills);
  }, [showSkillCategories, filteredSlashSkills]);

  const allMentionGroups = useMemo(() => {
    if (!triggerMatch || triggerMatch.mode !== "mention") return [];
    return buildMentionPaletteGroups({
      projects,
      teams: activeTeams,
      tasks: activeTasks,
      query: triggerMatch.query,
      selectedMentions: mentions,
      categoryFilter: "all",
    });
  }, [triggerMatch, projects, activeTeams, activeTasks, mentions]);

  const mentionGroups = useMemo(() => {
    if (!triggerMatch || triggerMatch.mode !== "mention") return [];
    if (mentionFilter === "all") return allMentionGroups;
    return buildMentionPaletteGroups({
      projects,
      teams: activeTeams,
      tasks: activeTasks,
      query: triggerMatch.query,
      selectedMentions: mentions,
      categoryFilter: mentionFilter,
    });
  }, [
    triggerMatch,
    mentionFilter,
    allMentionGroups,
    projects,
    activeTeams,
    activeTasks,
    mentions,
  ]);

  const paletteItems = useMemo<ComposerPaletteItem[]>(() => {
    if (!triggerMatch) return [];
    if (triggerMatch.mode === "slash") {
      if (!showSkillCategories) {
        return filteredSlashSkills.map((skill) => ({
          kind: "slash" as const,
          key: skill.id,
          skill,
        }));
      }
      const flat: ComposerPaletteItem[] = [];
      for (const group of groupedSlashSkills) {
        for (const skill of group.items) {
          flat.push({ kind: "slash", key: skill.id, skill });
        }
      }
      return flat;
    }
    return flattenMentionGroups(mentionGroups);
  }, [
    triggerMatch,
    showSkillCategories,
    filteredSlashSkills,
    groupedSlashSkills,
    mentionGroups,
  ]);

  useEffect(() => {
    setPaletteIdx(0);
  }, [triggerMatch?.mode, triggerMatch?.query, mentionFilter]);

  useEffect(() => {
    if (triggerMatch?.mode !== "mention" || triggerMatch.query) {
      setMentionFilter("all");
    }
  }, [triggerMatch?.mode, triggerMatch?.query]);

  const paletteOpen = Boolean(triggerMatch && paletteItems.length > 0);
  const safePaletteIdx =
    paletteItems.length > 0 ? Math.min(paletteIdx, paletteItems.length - 1) : 0;

  useEffect(() => {
    if (!triggerMatch || paletteItems.length === 0) return;
    const listEl = paletteListRef.current;
    if (!listEl) return;
    const activeEl = listEl.querySelector<HTMLElement>(
      '[data-palette-active="true"]'
    );
    activeEl?.scrollIntoView({ block: "nearest" });
  }, [
    safePaletteIdx,
    triggerMatch?.mode,
    triggerMatch?.query,
    paletteItems.length,
  ]);

  return {
    paletteIdx,
    setPaletteIdx,
    safePaletteIdx,
    mentionFilter,
    setMentionFilter,
    paletteDismissedFor,
    setPaletteDismissedFor,
    paletteListRef,
    triggerMatch,
    filteredSlashSkills,
    showSkillCategories,
    groupedSlashSkills,
    allMentionGroups,
    mentionGroups,
    paletteItems,
    paletteOpen,
  };
}
