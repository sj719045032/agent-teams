import type { DiffResult } from "../../types";

export const ChangedFileStatus = {
  Added: "added",
  Deleted: "deleted",
  Modified: "modified",
  Renamed: "renamed",
} as const;
export type ChangedFileStatus =
  (typeof ChangedFileStatus)[keyof typeof ChangedFileStatus];

export interface ChangedFileSummary {
  path: string;
  additions: number;
  deletions: number;
  status: ChangedFileStatus;
  patch: string;
}

function unquoteGitPath(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2) {
    return trimmed
      .slice(1, -1)
      .replace(/\\"/g, '"')
      .replace(/\\\\/g, "\\");
  }
  return trimmed;
}

function extractPathFromDiffGitHeader(headerLine: string): {
  oldPath: string;
  newPath: string;
} {
  // Handle quoted form: diff --git "a/foo bar" "b/foo bar"
  const quoted = headerLine.match(/^diff --git "a\/(.+?)" "b\/(.+)"$/);
  if (quoted) {
    return {
      oldPath: unquoteGitPath(`"${quoted[1]}"`),
      newPath: unquoteGitPath(`"${quoted[2]}"`),
    };
  }
  // Standard form: diff --git a/<old> b/<new>
  const rest = headerLine.slice("diff --git ".length);
  const sepIdx = rest.lastIndexOf(" b/");
  if (sepIdx > 2 && rest.startsWith("a/")) {
    return {
      oldPath: rest.slice(2, sepIdx),
      newPath: rest.slice(sepIdx + 3),
    };
  }
  const fallback = rest.replace(/^a\//, "").trim();
  return { oldPath: fallback, newPath: fallback };
}

/**
 * Pure unified-diff parser extracting per-file path, status, line stats, and patch slice.
 */
export function parseChangedFiles(diffText: string): ChangedFileSummary[] {
  if (!diffText || !diffText.trim()) return [];

  const lines = diffText.replace(/\r\n/g, "\n").split("\n");
  const sections: string[][] = [];
  let current: string[] | null = null;

  for (const line of lines) {
    if (line.startsWith("diff --git ")) {
      if (current) sections.push(current);
      current = [line];
    } else if (current) {
      current.push(line);
    }
  }
  if (current) sections.push(current);

  const results: ChangedFileSummary[] = [];

  for (const section of sections) {
    const header = section[0];
    const { oldPath: headerOld, newPath: headerNew } =
      extractPathFromDiffGitHeader(header);

    let isNewFile = false;
    let isDeletedFile = false;
    let isRenamed = false;
    let renameTo: string | null = null;
    let minusPath: string | null = null;
    let plusPath: string | null = null;
    let additions = 0;
    let deletions = 0;
    let inHunk = false;

    for (let i = 1; i < section.length; i++) {
      const line = section[i];

      if (!inHunk) {
        if (line.startsWith("new file mode ")) {
          isNewFile = true;
          continue;
        }
        if (line.startsWith("deleted file mode ")) {
          isDeletedFile = true;
          continue;
        }
        if (line.startsWith("rename from ")) {
          isRenamed = true;
          continue;
        }
        if (line.startsWith("rename to ")) {
          isRenamed = true;
          renameTo = unquoteGitPath(line.slice("rename to ".length));
          continue;
        }
        if (line.startsWith("--- ")) {
          const p = unquoteGitPath(line.slice(4).trim());
          if (p === "/dev/null") {
            isNewFile = true;
          } else {
            minusPath = p.replace(/^a\//, "");
          }
          continue;
        }
        if (line.startsWith("+++ ")) {
          const p = unquoteGitPath(line.slice(4).trim());
          if (p === "/dev/null") {
            isDeletedFile = true;
          } else {
            plusPath = p.replace(/^b\//, "");
          }
          continue;
        }
        if (line.startsWith("@@ ")) {
          inHunk = true;
          continue;
        }
      } else {
        if (line.startsWith("@@ ")) {
          continue;
        }
        if (line.startsWith("+") && !line.startsWith("+++ ")) {
          additions++;
        } else if (line.startsWith("-") && !line.startsWith("--- ")) {
          deletions++;
        }
      }
    }

    const status: ChangedFileStatus = isNewFile
      ? ChangedFileStatus.Added
      : isDeletedFile
      ? ChangedFileStatus.Deleted
      : isRenamed || (headerOld !== headerNew && !isNewFile && !isDeletedFile)
      ? ChangedFileStatus.Renamed
      : ChangedFileStatus.Modified;

    const path =
      renameTo ||
      (status === ChangedFileStatus.Deleted
        ? minusPath || headerOld
        : plusPath || headerNew || minusPath || headerOld);

    // Trim trailing blank lines from patch slice for clean display
    let end = section.length;
    while (end > 1 && section[end - 1] === "") end--;

    results.push({
      path,
      additions,
      deletions,
      status,
      patch: section.slice(0, end).join("\n"),
    });
  }

  return results;
}

export function normalizeChangedStatus(raw: string): ChangedFileStatus {
  const s = raw.trim().toLowerCase();
  if (s === "added" || s === "a" || s === "??" || s === "untracked" || s === "new") {
    return "added";
  }
  if (s === "deleted" || s === "d" || s === "removed") {
    return "deleted";
  }
  if (s === "renamed" || s.startsWith("r")) {
    return "renamed";
  }
  return "modified";
}

export function buildDisplayFiles(diff: DiffResult): ChangedFileSummary[] {
  const parsed = parseChangedFiles(diff.rawDiff || "");
  if (diff.files.length === 0) return parsed;

  const parsedByPath = new Map<string, ChangedFileSummary>();
  for (const item of parsed) {
    parsedByPath.set(item.path, item);
  }

  const seen = new Set<string>();
  const merged: ChangedFileSummary[] = [];

  for (const f of diff.files) {
    const p = parsedByPath.get(f.path);
    seen.add(f.path);
    merged.push({
      path: f.path,
      additions: f.additions > 0 || !p ? f.additions : p.additions,
      deletions: f.deletions > 0 || !p ? f.deletions : p.deletions,
      status: f.status
        ? normalizeChangedStatus(f.status)
        : p?.status ?? "modified",
      patch: p?.patch ?? "",
    });
  }

  for (const p of parsed) {
    if (!seen.has(p.path)) {
      merged.push(p);
    }
  }

  return merged;
}

export function isRawDiffTruncated(rawDiff: string): boolean {
  return rawDiff.includes("[Diff 过大，已截断") || rawDiff.length >= 295_000;
}

export function splitPathParts(filePath: string): { dir: string; name: string } {
  const idx = filePath.lastIndexOf("/");
  if (idx === -1) return { dir: "", name: filePath };
  return {
    dir: filePath.slice(0, idx + 1),
    name: filePath.slice(idx + 1),
  };
}

export function resolveDiffBaseline(
  isolationType?: string,
  baseBranch?: string | null
): string {
  if (isolationType === "direct") return "HEAD";
  const trimmed = baseBranch?.trim();
  return trimmed || "HEAD";
}
