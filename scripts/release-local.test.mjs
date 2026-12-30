import { describe, expect, it } from "vitest";
import {
  buildReleaseAssetNames,
  buildReleasePlan,
  buildUpdaterManifest,
  extractCargoPackageVersion,
  formatDefaultReleaseNotes,
  parseArgs,
  parseGitHubRepoFromRemote,
  parseGitHubRepoFromUpdaterEndpoint,
  resolveTargetSpecs,
  validateReleaseBranch,
  validateVersions,
} from "./release-local.mjs";

describe("release-local helpers", () => {
  it("parses GitHub owner/repo from https and ssh remotes", () => {
    expect(
      parseGitHubRepoFromRemote("https://github.com/sj719045032/agent-teams.git"),
    ).toEqual({
      owner: "sj719045032",
      repo: "agent-teams",
      slug: "sj719045032/agent-teams",
    });

    expect(
      parseGitHubRepoFromRemote("git@github.com:sj719045032/agent-teams.git"),
    ).toEqual({
      owner: "sj719045032",
      repo: "agent-teams",
      slug: "sj719045032/agent-teams",
    });

    expect(
      parseGitHubRepoFromRemote("ssh://git@github.com/sj719045032/agent-teams"),
    ).toEqual({
      owner: "sj719045032",
      repo: "agent-teams",
      slug: "sj719045032/agent-teams",
    });

    expect(() => parseGitHubRepoFromRemote("https://gitlab.com/foo/bar.git")).toThrow();
  });

  it("resolves host, all, and aliased macOS target specs", () => {
    expect(resolveTargetSpecs("host", "arm64").map((t) => t.triple)).toEqual([
      "aarch64-apple-darwin",
    ]);
    expect(resolveTargetSpecs("host", "x64").map((t) => t.triple)).toEqual([
      "x86_64-apple-darwin",
    ]);
    expect(resolveTargetSpecs("all").map((t) => t.triple)).toEqual([
      "aarch64-apple-darwin",
      "x86_64-apple-darwin",
    ]);
    expect(resolveTargetSpecs("arm64,x64,aarch64").map((t) => t.triple)).toEqual([
      "aarch64-apple-darwin",
      "x86_64-apple-darwin",
    ]);
    expect(() => resolveTargetSpecs("linux-x64")).toThrow();
  });

  it("extracts version from [package] section only in Cargo.toml", () => {
    const toml = `
[workspace]
version = "9.9.9"

[package]
name = "agent-teams"
version = "0.1.2"

[dependencies]
serde = { version = "1.0" }
`;
    expect(extractCargoPackageVersion(toml)).toBe("0.1.2");
  });

  it("validates version consistency across workspace files and tag", () => {
    expect(
      validateVersions({
        packageVersion: "0.1.2",
        tauriVersion: "0.1.2",
        tauriCargoVersion: "0.1.2",
        coreCargoVersion: "0.1.2",
        tag: "",
      }),
    ).toEqual({ version: "0.1.2", tag: "v0.1.2" });

    expect(() =>
      validateVersions({
        packageVersion: "0.1.2",
        tauriVersion: "0.1.1",
        tauriCargoVersion: "0.1.2",
        coreCargoVersion: "0.1.2",
        tag: "v0.1.2",
      }),
    ).toThrow(/Version mismatch/);

    expect(() =>
      validateVersions({
        packageVersion: "0.1.2",
        tauriVersion: "0.1.2",
        tauriCargoVersion: "0.1.2",
        coreCargoVersion: "0.1.2",
        tag: "v0.1.3",
      }),
    ).toThrow(/does not match/);
  });

  it("builds deterministic asset names and Tauri v2 updater latest.json", () => {
    const [armSpec, intelSpec] = resolveTargetSpecs("all");
    expect(buildReleaseAssetNames("Baton", "0.1.2", armSpec)).toEqual({
      dmgName: "Baton_0.1.2_aarch64.dmg",
      tarName: "Baton_aarch64.app.tar.gz",
      sigName: "Baton_aarch64.app.tar.gz.sig",
    });
    expect(buildReleaseAssetNames("Baton", "0.1.2", intelSpec)).toEqual({
      dmgName: "Baton_0.1.2_x64.dmg",
      tarName: "Baton_x64.app.tar.gz",
      sigName: "Baton_x64.app.tar.gz.sig",
    });

    const manifest = buildUpdaterManifest({
      version: "0.1.2",
      notes: "Baton v0.1.2 notes",
      pubDate: "2026-12-28T13:30:00.000Z",
      repoSlug: "sj719045032/agent-teams",
      tag: "v0.1.2",
      artifacts: [
        {
          updaterPlatform: "darwin-aarch64",
          tarName: "Baton_aarch64.app.tar.gz",
          signature: "sig-arm64\n",
        },
        {
          updaterPlatform: "darwin-x86_64",
          tarName: "Baton_x64.app.tar.gz",
          signature: "sig-x64",
        },
      ],
    });

    expect(manifest).toEqual({
      version: "0.1.2",
      notes: "Baton v0.1.2 notes",
      pub_date: "2026-12-28T13:30:00.000Z",
      platforms: {
        "darwin-aarch64": {
          signature: "sig-arm64",
          url: "https://github.com/sj719045032/agent-teams/releases/download/v0.1.2/Baton_aarch64.app.tar.gz",
        },
        "darwin-x86_64": {
          signature: "sig-x64",
          url: "https://github.com/sj719045032/agent-teams/releases/download/v0.1.2/Baton_x64.app.tar.gz",
        },
      },
    });
  });

  it("formats default release notes and parses CLI flags", () => {
    const specs = resolveTargetSpecs("all");
    const notes = formatDefaultReleaseNotes({
      productName: "Baton",
      tag: "v0.1.2",
      targetSpecs: specs,
      commits: ["feat: dynamic concurrency", "fix: plan mode"],
    });
    expect(notes).toContain("Baton v0.1.2 (macOS: Apple Silicon (arm64) & Intel (x86_64)):");
    expect(notes).toContain("- feat: dynamic concurrency");

    const parsed = parseArgs([
      "--targets",
      "all",
      "--tag",
      "v0.1.2",
      "--gh-user",
      "sj719045032",
      "--install-targets",
      "--dry-run",
    ]);
    expect(parsed.targets).toBe("all");
    expect(parsed.tag).toBe("v0.1.2");
    expect(parsed.ghUser).toBe("sj719045032");
    expect(parsed.installTargets).toBe(true);
    expect(parsed.dryRun).toBe(true);
  });

  it("supports --push-main, --branch, --skip-push-main, --plan, and branch guard", () => {
    const publishOpts = parseArgs([
      "--push-main",
      "--create-tag",
      "--branch",
      "main",
      "--plan",
      "--skip-clippy",
    ]);
    expect(publishOpts.pushMain).toBe(true);
    expect(publishOpts.createTag).toBe(true);
    expect(publishOpts.branch).toBe("main");
    expect(publishOpts.plan).toBe(true);
    expect(publishOpts.dryRun).toBe(true);
    expect(publishOpts.skipClippy).toBe(true);

    const overridden = parseArgs(["--push-main", "--skip-push-main"]);
    expect(overridden.pushMain).toBe(false);

    expect(
      validateReleaseBranch({ currentBranch: "main", expectedBranch: "main" }),
    ).toBe("main");
    expect(() =>
      validateReleaseBranch({
        currentBranch: "feat/foo",
        expectedBranch: "main",
      }),
    ).toThrow(/expected "main"/);
    expect(() =>
      validateReleaseBranch({ currentBranch: "HEAD", expectedBranch: "main" }),
    ).toThrow(/detached HEAD/);
  });

  it("infers GitHub repo from updater endpoint and generates full online release plan", () => {
    expect(
      parseGitHubRepoFromUpdaterEndpoint({
        plugins: {
          updater: {
            endpoints: [
              "https://github.com/sj719045032/agent-teams/releases/latest/download/latest.json",
            ],
          },
        },
      }),
    ).toEqual({
      owner: "sj719045032",
      repo: "agent-teams",
      slug: "sj719045032/agent-teams",
    });

    const plan = buildReleasePlan({
      opts: parseArgs(["--push-main", "--create-tag", "--plan"]),
      repoInfo: {
        owner: "sj719045032",
        repo: "agent-teams",
        slug: "sj719045032/agent-teams",
      },
      productName: "Baton",
      version: "0.1.4",
      tag: "v0.1.4",
      targetSpecs: resolveTargetSpecs("host", "arm64"),
      preferredGhUser: "sj719045032",
      updaterEnabled: true,
    });

    expect(plan.map((s) => s.title)).toEqual([
      "Verification gate",
      "Git branch & tag sync (isolated credentials)",
      "Signed macOS build (updater enabled)",
      "Artifact staging & updater manifest",
      "GitHub Release (Publish Latest)",
    ]);
    expect(plan[1].commands.join("\n")).toContain("gh auth token --user sj719045032");
    expect(plan[1].commands.join("\n")).toContain("push origin main:main");
    expect(plan[3].commands).toContain("stage latest.json");
  });
});
