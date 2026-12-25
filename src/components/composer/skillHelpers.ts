import type { SkillCategory, SkillDef } from "../../types";

export interface SkillGroup {
  category: SkillCategory;
  label: string;
  items: SkillDef[];
}

const CATEGORY_ORDER: SkillCategory[] = [
  "orchestrate",
  "inspect",
  "ship",
  "workspace",
];

/**
 * Matches skills against command slug, localized label/description, category label, or bilingual aliases.
 */
export function filterSkills(skills: SkillDef[], query: string): SkillDef[] {
  const q = query.trim().toLowerCase();
  if (!q) return skills;
  const scored: Array<{ skill: SkillDef; score: number }> = [];
  for (const s of skills) {
    const slug = s.cmd.startsWith("/")
      ? s.cmd.slice(1).toLowerCase()
      : s.cmd.toLowerCase();
    let score = 0;
    if (slug === q) score = 5;
    else if (slug.startsWith(q)) score = 4;
    else if (s.aliases.some((a) => a.toLowerCase() === q)) score = 3;
    else if (
      slug.includes(q) ||
      s.label.toLowerCase().includes(q) ||
      s.aliases.some((a) => a.toLowerCase().includes(q))
    ) {
      score = 2;
    } else if (
      s.desc.toLowerCase().includes(q) ||
      s.categoryLabel.toLowerCase().includes(q)
    ) {
      score = 1;
    }
    if (score > 0) {
      scored.push({ skill: s, score });
    }
  }
  scored.sort((a, b) => b.score - a.score);
  return scored.map((x) => x.skill);
}

/**
 * Groups skills into workflow categories while preserving deterministic category ordering.
 */
export function groupSkills(skills: SkillDef[]): SkillGroup[] {
  const map = new Map<SkillCategory, SkillGroup>();
  for (const skill of skills) {
    let group = map.get(skill.category);
    if (!group) {
      group = {
        category: skill.category,
        label: skill.categoryLabel,
        items: [],
      };
      map.set(skill.category, group);
    }
    group.items.push(skill);
  }
  const ordered: SkillGroup[] = [];
  for (const cat of CATEGORY_ORDER) {
    const g = map.get(cat);
    if (g && g.items.length > 0) {
      ordered.push(g);
    }
  }
  for (const [cat, g] of map) {
    if (!CATEGORY_ORDER.includes(cat) && g.items.length > 0) {
      ordered.push(g);
    }
  }
  return ordered;
}

/**
 * Parses a clean leading skill tag (`[/cmd] ...` or bare `/cmd ...`) from a persisted
 * user message for badge rendering. Never misparses Unix file paths like `/Users/foo`.
 */
export function parseLeadingSkillTag(
  content: string
): { cmd: string; body: string } | null {
  const trimmed = content.trimStart();
  const bracketed = trimmed.match(/^\[(\/[a-zA-Z0-9_-]+)\]\s*([\s\S]*)$/);
  if (bracketed) {
    return {
      cmd: bracketed[1],
      body: bracketed[2],
    };
  }
  const bare = trimmed.match(/^(\/[a-zA-Z][a-zA-Z0-9_-]*)(?:\s+([\s\S]*)|$)/);
  if (bare) {
    return {
      cmd: bare[1],
      body: bare[2] ?? "",
    };
  }
  return null;
}
