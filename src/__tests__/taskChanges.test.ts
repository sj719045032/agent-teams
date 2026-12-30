import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import {
  TaskChangesPanel,
  isRawDiffTruncated,
  normalizeChangedStatus,
  parseChangedFiles,
} from "../components/TaskChangesPanel";

describe("parseChangedFiles", () => {
  it("returns empty array for empty or whitespace-only diff text", () => {
    expect(parseChangedFiles("")).toEqual([]);
    expect(parseChangedFiles("   \n\t\n")).toEqual([]);
  });

  it("parses added, modified, deleted, and renamed files with exact line counts", () => {
    const rawDiff = [
      "diff --git a/src/newFile.ts b/src/newFile.ts",
      "new file mode 100644",
      "index 0000000..1234567",
      "--- /dev/null",
      "+++ b/src/newFile.ts",
      "@@ -0,0 +1,3 @@",
      "+export const a = 1;",
      "+export const b = 2;",
      "+export const c = a + b;",
      "",
      "diff --git a/src/app.ts b/src/app.ts",
      "index 1111111..2222222 100644",
      "--- a/src/app.ts",
      "+++ b/src/app.ts",
      "@@ -10,4 +10,5 @@ export function run() {",
      "   const x = 1;",
      "-  return x;",
      "+  const y = 2;",
      "+  return x + y;",
      " }",
      "",
      "diff --git a/src/old.ts b/src/old.ts",
      "deleted file mode 100644",
      "index 3333333..0000000",
      "--- a/src/old.ts",
      "+++ /dev/null",
      "@@ -1,2 +0,0 @@",
      "-const legacy = true;",
      "-export default legacy;",
      "",
      "diff --git a/src/legacyName.ts b/src/cleanName.ts",
      "similarity index 92%",
      "rename from src/legacyName.ts",
      "rename to src/cleanName.ts",
      "index 4444444..5555555 100644",
      "--- a/src/legacyName.ts",
      "+++ b/src/cleanName.ts",
      "@@ -1,2 +1,2 @@",
      "-export const name = 'legacy';",
      "+export const name = 'clean';",
    ].join("\n");

    const parsed = parseChangedFiles(rawDiff);
    expect(parsed).toHaveLength(4);

    expect(parsed[0]).toMatchObject({
      path: "src/newFile.ts",
      status: "added",
      additions: 3,
      deletions: 0,
    });
    expect(parsed[0].patch).toContain("diff --git a/src/newFile.ts b/src/newFile.ts");

    expect(parsed[1]).toMatchObject({
      path: "src/app.ts",
      status: "modified",
      additions: 2,
      deletions: 1,
    });

    expect(parsed[2]).toMatchObject({
      path: "src/old.ts",
      status: "deleted",
      additions: 0,
      deletions: 2,
    });

    expect(parsed[3]).toMatchObject({
      path: "src/cleanName.ts",
      status: "renamed",
      additions: 1,
      deletions: 1,
    });
  });

  it("handles binary files, CRLF line endings, and paths with spaces", () => {
    const rawDiff = [
      "diff --git a/assets/logo dark.png b/assets/logo dark.png",
      "new file mode 100644",
      "Binary files /dev/null and b/assets/logo dark.png differ",
      'diff --git "a/docs/my guide.md" "b/docs/my guide.md"',
      "--- \"a/docs/my guide.md\"",
      "+++ \"b/docs/my guide.md\"",
      "@@ -1 +1,2 @@",
      " # Guide",
      "+Added line",
    ].join("\r\n");

    const parsed = parseChangedFiles(rawDiff);
    expect(parsed).toHaveLength(2);
    expect(parsed[0]).toMatchObject({
      path: "assets/logo dark.png",
      status: "added",
      additions: 0,
      deletions: 0,
    });
    expect(parsed[1]).toMatchObject({
      path: "docs/my guide.md",
      status: "modified",
      additions: 1,
      deletions: 0,
    });
  });

  it("does not miscount --- / +++ headers or lines beginning with +++ / --- inside diff headers", () => {
    const rawDiff = [
      "diff --git a/src/math.ts b/src/math.ts",
      "--- a/src/math.ts",
      "+++ b/src/math.ts",
      "@@ -1,3 +1,3 @@",
      " const a = 1;",
      "---",
      "+++",
      "-const b = 2;",
      "+const b = 3;",
    ].join("\n");

    const parsed = parseChangedFiles(rawDiff);
    expect(parsed).toHaveLength(1);
    // `---` and `+++` inside hunk without trailing space count as deletion/addition; header `--- a/...` / `+++ b/...` do not.
    expect(parsed[0].additions).toBe(2);
    expect(parsed[0].deletions).toBe(2);
  });

  it("normalizes git short status codes cleanly", () => {
    expect(normalizeChangedStatus("A")).toBe("added");
    expect(normalizeChangedStatus("??")).toBe("added");
    expect(normalizeChangedStatus("D")).toBe("deleted");
    expect(normalizeChangedStatus("R100")).toBe("renamed");
    expect(normalizeChangedStatus("M")).toBe("modified");
  });

  it("detects raw diff truncation without false-positives on code identifiers", () => {
    expect(
      isRawDiffTruncated("+  truncated: boolean;\n+  if (res.truncated) return;")
    ).toBe(false);
    expect(
      isRawDiffTruncated("diff --git a/a.ts b/a.ts\n... [Diff 过大，已截断，仅显示前 300KB]")
    ).toBe(true);
    expect(isRawDiffTruncated("x".repeat(295_000))).toBe(true);
  });
});

describe("TaskChangesPanel diff scopes and historical fallback", () => {
  it("renders merged_branch badge and changed files instead of empty state", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskChangesPanel, {
          diff: {
            files: [
              {
                path: "src/app.ts",
                status: "M",
                additions: 1380,
                deletions: 215,
              },
            ],
            rawDiff: "",
            totalAdditions: 1380,
            totalDeletions: 215,
            branch: "feat/demo",
            isGitRepo: true,
            scope: "merged_branch",
            baseRef: "main",
          },
          loading: false,
          workdir: "/tmp/wt-demo",
          baseBranch: "main",
          isolationType: "worktree",
        }),
      })
    );
    expect(html).toContain("diff-scope-merged-badge");
    expect(html).toContain("已合入 main · 历史变更");
    expect(html).toContain("+1380");
    expect(html).toContain("-215");
    expect(html).toContain("app.ts");
  });

  it("renders committed_direct badge with baseline reference", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskChangesPanel, {
          diff: {
            files: [
              {
                path: "src/direct.ts",
                status: "A",
                additions: 42,
                deletions: 0,
              },
            ],
            rawDiff: "",
            totalAdditions: 42,
            totalDeletions: 0,
            branch: "main",
            isGitRepo: true,
            scope: "committed_direct",
            baseRef: "abc1234",
          },
          loading: false,
          workdir: "/tmp/repo",
          baseBranch: "main",
          isolationType: "direct",
        }),
      })
    );
    expect(html).toContain("diff-scope-committed-badge");
    expect(html).toContain("已提交至当前分支 · 相对基线 abc1234");
    expect(html).toContain("direct.ts");
  });

  it("renders historical stats notice when live diff is empty but task had recorded changes", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskChangesPanel, {
          diff: {
            files: [],
            rawDiff: "",
            totalAdditions: 0,
            totalDeletions: 0,
            branch: "feat/legacy",
            isGitRepo: true,
            scope: "working",
          },
          loading: false,
          workdir: "/tmp/wt-legacy",
          baseBranch: "main",
          isolationType: "worktree",
          historicalStats: {
            filesCount: 8,
            additions: 1380,
            deletions: 215,
          },
        }),
      })
    );
    expect(html).toContain("8 个文件 +1380 -215");
    expect(html).not.toContain("暂无代码改动。");
  });

  it("renders worktree cleaned notice for cleaned worktrees and standard empty state for zero-diff tasks", () => {
    const cleanedHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskChangesPanel, {
          diff: {
            files: [],
            rawDiff: "",
            totalAdditions: 0,
            totalDeletions: 0,
            branch: "feat/cleaned",
            isGitRepo: true,
            scope: "not_tracked",
          },
          loading: false,
          workdir: "/tmp/repo",
          baseBranch: "main",
          isolationType: "worktree_cleaned",
        }),
      })
    );
    expect(cleanedHtml).toContain("独立 Worktree 已清理并归档");

    const zeroHtml = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(TaskChangesPanel, {
          diff: {
            files: [],
            rawDiff: "",
            totalAdditions: 0,
            totalDeletions: 0,
            branch: "feat/empty",
            isGitRepo: true,
            scope: "working",
          },
          loading: false,
          workdir: "/tmp/wt-empty",
          baseBranch: "main",
          isolationType: "worktree",
        }),
      })
    );
    expect(zeroHtml).toContain("暂无代码改动。");
  });
});
