import type { Project } from "../types";

/**
 * Case-insensitively filter projects across name, path, and optional description.
 */
export function filterProjects(projects: Project[], query: string): Project[] {
  const q = query.trim().toLowerCase();
  if (!q) return projects;
  return projects.filter(
    (p) =>
      p.name.toLowerCase().includes(q) ||
      p.path.toLowerCase().includes(q) ||
      (p.description ?? "").toLowerCase().includes(q)
  );
}
