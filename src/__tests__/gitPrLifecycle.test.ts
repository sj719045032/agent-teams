import { describe, expect, it } from "vitest";
import { buildTargetBranchOptions } from "../components/CreatePrPopover";
import { resolveDiffBaseline } from "../components/TaskChangesPanel";
import { createTranslator } from "../i18n/core";

describe("buildTargetBranchOptions", () => {
  it("puts baseBranch first and deduplicates targetBranches while excluding headBranch", () => {
    expect(
      buildTargetBranchOptions(
        "develop",
        ["main", "develop", "release", "agent/feat-1"],
        "agent/feat-1"
      )
    ).toEqual(["develop", "main", "release"]);
  });

  it("includes baseBranch even when absent from targetBranches", () => {
    expect(
      buildTargetBranchOptions("master", ["develop", "staging"], "agent/fix")
    ).toEqual(["master", "develop", "staging"]);
  });

  it("skips detached HEAD placeholder when real targetBranches exist", () => {
    expect(
      buildTargetBranchOptions("HEAD", ["main", "develop"], "agent/feat")
    ).toEqual(["main", "develop"]);
  });

  it("falls back to baseBranch when no other targetBranches exist", () => {
    expect(buildTargetBranchOptions("HEAD", [], "agent/feat")).toEqual([
      "HEAD",
    ]);
  });
});

describe("Git PR lifecycle i18n copy", () => {
  it("interpolates branch names dynamically without hardcoding main in zh-CN and en-US", () => {
    const tZh = createTranslator("zh-CN");
    const tEn = createTranslator("en-US");

    expect(tZh("artifactDrawer.git.mergeIntoBranch", { branch: "develop" })).toBe(
      "合入 develop"
    );
    expect(tEn("artifactDrawer.git.mergeIntoBranch", { branch: "develop" })).toBe(
      "Merge into develop"
    );
    expect(tZh("artifactDrawer.git.localMergeLabel", { branch: "master" })).toBe(
      "本地合入 master"
    );
    expect(tEn("artifactDrawer.git.localMergeLabel", { branch: "master" })).toBe(
      "Local merge into master"
    );
    expect(tZh("artifactDrawer.git.localMergeWarn", { branch: "master" })).toContain(
      "master"
    );
    expect(tEn("artifactDrawer.git.localMergeWarn", { branch: "master" })).toContain(
      "master"
    );

    expect(tZh("common.actions.viewDiff")).toBe("看改动");
    expect(tEn("common.actions.viewDiff")).toBe("Changes");
    expect(tZh("artifactDrawer.pr.viewPr")).toBe("查看 PR");
    expect(tEn("artifactDrawer.pr.viewPr")).toBe("View PR");
    expect(tZh("artifactDrawer.pr.prMerged")).toBe("PR 已合并");
    expect(tEn("artifactDrawer.pr.prMerged")).toBe("PR Merged");
    expect(tZh("artifactDrawer.pr.cleanAndArchive")).toBe("清理并归档");
    expect(tEn("artifactDrawer.pr.cleanAndArchive")).toBe("Clean & Archive");
    expect(tZh("artifactDrawer.pr.updatePrBtn")).toBe("推送更新");
    expect(tEn("artifactDrawer.pr.updatePrBtn")).toBe("Push Update");
    expect(tZh("artifactDrawer.changes.vsBase", { base: "main" })).toBe(
      "相对 main"
    );
    expect(tEn("artifactDrawer.changes.vsBase", { base: "main" })).toBe(
      "vs main"
    );
  });
});

describe("resolveDiffBaseline", () => {
  it("uses effectiveBaseBranch for worktree/shared tasks and HEAD for direct tasks", () => {
    expect(resolveDiffBaseline("worktree", "main")).toBe("main");
    expect(resolveDiffBaseline("shared", "develop")).toBe("develop");
    expect(resolveDiffBaseline("direct", "main")).toBe("HEAD");
    expect(resolveDiffBaseline("worktree", "")).toBe("HEAD");
    expect(resolveDiffBaseline("worktree", null)).toBe("HEAD");
  });
});
