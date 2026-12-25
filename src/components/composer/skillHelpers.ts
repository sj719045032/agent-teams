import type { Project, SkillCategory, SkillDef, Task } from "../../types";

export interface SkillGroup {
  category: SkillCategory;
  label: string;
  items: SkillDef[];
}

export type DirectDiffResolution =
  | { kind: "project"; projectId: string }
  | { kind: "task"; taskId: string };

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
 * Resolves a single unambiguous project or task target for zero-latency `/diff` opening.
 * Returns `null` if the user included extra natural-language instructions or no unique target matches,
 * allowing seamless fallback to Master `open_diff_view` + summary.
 */
export function resolveDirectDiffTarget(
  rawInput: string,
  projects: Project[],
  activeTasks: Task[]
): DirectDiffResolution | null {
  const trimmed = rawInput.trim();
  if (!trimmed) {
    if (projects.length === 1) {
      return { kind: "project", projectId: projects[0].id };
    }
    return null;
  }

  // Match `@projectName` (exact single token, no trailing question)
  const atProjectMatch = trimmed.match(/^@([^\s@]+)$/);
  if (atProjectMatch) {
    const name = atProjectMatch[1].toLowerCase();
    const matched = projects.find((p) => p.name.toLowerCase() === name);
    if (matched) {
      return { kind: "project", projectId: matched.id };
    }
    return null;
  }

  // Match bare project name with no extra words
  const bareProject = projects.find(
    (p) => p.name.toLowerCase() === trimmed.toLowerCase()
  );
  if (bareProject) {
    return { kind: "project", projectId: bareProject.id };
  }

  // Match task mention inserted by `@task`: `「title」` / `「title」(proj)` / `"title"` / `"title" (proj)`
  const zhTaskMatch = trimmed.match(/^「([^」]+)」(?:\(([^)]+)\))?$/);
  const enTaskMatch = trimmed.match(/^"([^"]+)"(?:\s*\(([^)]+)\))?$/);
  const taskMatch = zhTaskMatch ?? enTaskMatch;
  if (taskMatch) {
    const title = taskMatch[1].trim();
    const projHint = taskMatch[2]?.trim().toLowerCase();
    const candidates = activeTasks.filter(
      (t) =>
        t.title === title &&
        (!projHint || t.projectName.toLowerCase() === projHint)
    );
    if (candidates.length === 1) {
      return { kind: "task", taskId: candidates[0].id };
    }
  }

  return null;
}

/**
 * Parses a clean leading skill tag (`[/cmd] ...`) from a persisted user message for badge rendering.
 */
export function parseLeadingSkillTag(
  content: string
): { cmd: string; body: string } | null {
  const match = content.match(/^\[(\/[a-zA-Z0-9_-]+)\]\s*([\s\S]*)$/);
  if (!match) return null;
  return {
    cmd: match[1],
    body: match[2],
  };
}
