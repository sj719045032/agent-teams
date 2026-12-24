import { DiffFile } from "@git-diff-view/core";
import { describe, expect, it } from "vitest";

/**
 * Pure mirror of the diff-splitting & hunk-sanitizing contract in
 * `src/components/DiffViewer.tsx` (kept separate to avoid touching UI files
 * owned by parallel workstreams, while verifying real `@git-diff-view/core`
 * parsing behavior across all edge cases).
 */
const HUNK_HEADER_RE = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/;

function splitRawDiffByFile(rawDiff: string): Map<string, string> {
  const map = new Map<string, string>();
  if (!rawDiff.trim()) return map;
  let currentPath: string | null = null;
  let buf: string[] = [];

  for (const line of rawDiff.split("\n")) {
    if (line.startsWith("diff --git ")) {
      if (currentPath && buf.length > 0) {
        map.set(currentPath, buf.join("\n"));
      }
      const match = line.match(/ b\/(.+)$/);
      currentPath = match ? match[1].replace(/^"|"$/g, "") : line;
      buf = [line];
    } else if (currentPath) {
      buf.push(line);
    }
  }
  if (currentPath && buf.length > 0) {
    map.set(currentPath, buf.join("\n"));
  }
  return map;
}

function buildSafeDiffPatch(
  patch: string,
  filePath: string
): {
  cleanPatch: string | null;
  isBinary: boolean;
  truncated: boolean;
} {
  const isBinary =
    /^Binary files /m.test(patch) || /^GIT binary patch$/m.test(patch);
  if (isBinary) {
    return { cleanPatch: null, isBinary: true, truncated: false };
  }

  const lines = patch.split("\n");
  const hunks: string[] = [];
  let cur: string[] | null = null;
  let truncated = false;

  for (const rawLine of lines) {
    const line = rawLine.replace(/\r$/, "");
    if (HUNK_HEADER_RE.test(line)) {
      if (cur) {
        while (cur.length > 1 && cur[cur.length - 1] === "") cur.pop();
        if (cur.length > 1) hunks.push(cur.join("\n"));
      }
      cur = [line];
      continue;
    }
    if (!cur) continue;

    if (
      line.startsWith("+") ||
      line.startsWith("-") ||
      line.startsWith(" ") ||
      line.startsWith("\\")
    ) {
      cur.push(line);
    } else if (line === "") {
      cur.push("");
    } else {
      truncated = true;
      break;
    }
  }

  if (cur) {
    while (cur.length > 1 && cur[cur.length - 1] === "") cur.pop();
    if (cur.length > 1) hunks.push(cur.join("\n"));
  }

  if (hunks.length === 0) {
    return { cleanPatch: null, isBinary: false, truncated };
  }

  const cleanPatch = `--- a/${filePath}\n+++ b/${filePath}\n${hunks.join("\n")}`;
  return { cleanPatch, isBinary: false, truncated };
}

function parseWithGitDiffViewCore(filePath: string, cleanPatch: string, lang = "typescript") {
  const file = DiffFile.createInstance({
    oldFile: { fileName: filePath, fileLang: lang },
    newFile: { fileName: filePath, fileLang: lang },
    hunks: [cleanPatch],
  });
  file.initRaw();
  file.buildSplitDiffLines();
  file.buildUnifiedDiffLines();
  return file;
}

describe("DiffViewer diff parsing & @git-diff-view/core contract", () => {
  it("handles empty, whitespace-only, and hunkless metadata patches gracefully", () => {
    expect(splitRawDiffByFile("").size).toBe(0);
    expect(splitRawDiffByFile("   \n\t\n").size).toBe(0);

    const renameOnlyPatch = [
      "diff --git a/src/old.ts b/src/new.ts",
      "similarity index 100%",
      "rename from src/old.ts",
      "rename to src/new.ts",
    ].join("\n");

    const split = splitRawDiffByFile(renameOnlyPatch);
    expect(Array.from(split.keys())).toEqual(["src/new.ts"]);

    const parsed = buildSafeDiffPatch(split.get("src/new.ts")!, "src/new.ts");
    expect(parsed).toEqual({
      cleanPatch: null,
      isBinary: false,
      truncated: false,
    });
  });

  it("strips trailing blank lines from hunks and preserves ---/+++ headers for @git-diff-view/core", () => {
    const patchWithTrailingBlanks = [
      "diff --git a/src/math.ts b/src/math.ts",
      "index 1111111..2222222 100644",
      "--- a/src/math.ts",
      "+++ b/src/math.ts",
      "@@ -1,3 +1,4 @@",
      " export function add(a: number, b: number) {",
      "-  return a + b;",
      "+  // guarded addition",
      "+  return a + b;",
      " }",
      "",
      "",
    ].join("\n");

    const parsed = buildSafeDiffPatch(patchWithTrailingBlanks, "src/math.ts");
    expect(parsed.isBinary).toBe(false);
    expect(parsed.truncated).toBe(false);
    expect(parsed.cleanPatch).not.toBeNull();
    expect(parsed.cleanPatch!.startsWith("--- a/src/math.ts\n+++ b/src/math.ts\n")).toBe(true);
    expect(parsed.cleanPatch!.endsWith("\n")).toBe(false);

    const diffFile = parseWithGitDiffViewCore("src/math.ts", parsed.cleanPatch!);
    expect(diffFile.additionLength).toBe(2);
    expect(diffFile.deletionLength).toBe(1);
    expect(diffFile.splitLineLength).toBeGreaterThan(0);
    expect(diffFile.unifiedLineLength).toBeGreaterThan(0);
  });

  it("detects 300KB truncation trailers and keeps the valid prefix parseable", () => {
    const truncatedPatch = [
      "diff --git a/src/big.ts b/src/big.ts",
      "index 0000000..1111111 100644",
      "--- a/src/big.ts",
      "+++ b/src/big.ts",
      "@@ -1,2 +1,3 @@",
      " const a = 1;",
      "+const b = 2;",
      " export { a };",
      "... [diff truncated at 300KB] ...",
    ].join("\n");

    const parsed = buildSafeDiffPatch(truncatedPatch, "src/big.ts");
    expect(parsed.isBinary).toBe(false);
    expect(parsed.truncated).toBe(true);
    expect(parsed.cleanPatch).not.toBeNull();
    expect(parsed.cleanPatch).not.toContain("300KB");

    const diffFile = parseWithGitDiffViewCore("src/big.ts", parsed.cleanPatch!);
    expect(diffFile.additionLength).toBe(1);
    expect(diffFile.deletionLength).toBe(0);
  });

  it("detects both 'Binary files' and 'GIT binary patch' markers", () => {
    const standardBinary = [
      "diff --git a/assets/icon.png b/assets/icon.png",
      "index 1234567..89abcde 100644",
      "Binary files a/assets/icon.png and b/assets/icon.png differ",
    ].join("\n");

    const gitBinaryPatch = [
      "diff --git a/assets/logo.icns b/assets/logo.icns",
      "new file mode 100644",
      "index 0000000..1234567",
      "GIT binary patch",
      "literal 4",
      "LcmZQzU|<0R002M$",
    ].join("\n");

    expect(buildSafeDiffPatch(standardBinary, "assets/icon.png")).toEqual({
      cleanPatch: null,
      isBinary: true,
      truncated: false,
    });

    expect(buildSafeDiffPatch(gitBinaryPatch, "assets/logo.icns")).toEqual({
      cleanPatch: null,
      isBinary: true,
      truncated: false,
    });
  });

  it("splits multi-file raw diffs including CRLF, no-newline marker, and spaced paths", () => {
    const multiFileDiff = [
      "diff --git a/src/a.ts b/src/a.ts",
      "index 111..222 100644",
      "--- a/src/a.ts",
      "+++ b/src/a.ts",
      "@@ -1 +1,2 @@",
      " export const a = 1;\r",
      "+export const b = 2;\r",
      "\\ No newline at end of file",
      "diff --git a/assets/img.png b/assets/img.png",
      "Binary files a/assets/img.png and b/assets/img.png differ",
      "diff --git a/docs/my guide.md b/docs/my guide.md",
      "new file mode 100644",
      "--- /dev/null",
      "+++ b/docs/my guide.md",
      "@@ -0,0 +1,2 @@",
      "+# Title",
      "+Body line",
    ].join("\n");

    const byFile = splitRawDiffByFile(multiFileDiff);
    expect(Array.from(byFile.keys())).toEqual([
      "src/a.ts",
      "assets/img.png",
      "docs/my guide.md",
    ]);

    const parsedA = buildSafeDiffPatch(byFile.get("src/a.ts")!, "src/a.ts");
    expect(parsedA.cleanPatch).not.toBeNull();
    expect(parsedA.cleanPatch).not.toContain("\r");
    const coreA = parseWithGitDiffViewCore("src/a.ts", parsedA.cleanPatch!, "typescript");
    expect(coreA.additionLength).toBe(1);

    const parsedImg = buildSafeDiffPatch(byFile.get("assets/img.png")!, "assets/img.png");
    expect(parsedImg.isBinary).toBe(true);

    const parsedDoc = buildSafeDiffPatch(
      byFile.get("docs/my guide.md")!,
      "docs/my guide.md"
    );
    expect(parsedDoc.cleanPatch).not.toBeNull();
    const coreDoc = parseWithGitDiffViewCore(
      "docs/my guide.md",
      parsedDoc.cleanPatch!,
      "markdown"
    );
    expect(coreDoc.additionLength).toBe(2);
    expect(coreDoc.deletionLength).toBe(0);
  });

  it("handles multiple hunks in a single file with interior and trailing blank lines", () => {
    const multiHunkPatch = [
      "diff --git a/src/store/appStore.ts b/src/store/appStore.ts",
      "index aaaaaaa..bbbbbbb 100644",
      "--- a/src/store/appStore.ts",
      "+++ b/src/store/appStore.ts",
      "@@ -1,3 +1,4 @@",
      " const x = 1;",
      "+const y = 2;",
      " export { x };",
      "",
      "@@ -20,3 +21,3 @@",
      " function reset() {",
      "-  return false;",
      "+  return true;",
      " }",
      "",
    ].join("\n");

    const parsed = buildSafeDiffPatch(multiHunkPatch, "src/store/appStore.ts");
    expect(parsed.isBinary).toBe(false);
    expect(parsed.truncated).toBe(false);
    expect(parsed.cleanPatch).not.toBeNull();

    const diffFile = parseWithGitDiffViewCore("src/store/appStore.ts", parsed.cleanPatch!);
    expect(diffFile.additionLength).toBe(2);
    expect(diffFile.deletionLength).toBe(1);
    expect(diffFile.unifiedLineLength).toBeGreaterThan(0);
    expect(diffFile.splitLineLength).toBeGreaterThan(0);
  });
});
