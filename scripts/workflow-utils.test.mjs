import { describe, expect, it, vi } from "vitest";
import {
  buildGitWithTokenArgs,
  buildVerificationGateSteps,
  extractCargoPackageField,
  formatCommand,
  parseGitHubRepoFromRemote,
  resolveGitHubEnv,
  resolvePreferredGhUser,
  runVerificationGate,
} from "./lib/workflow-utils.mjs";

describe("workflow-utils", () => {
  it("builds full AGENTS.md verification gate steps with toggles", () => {
    const full = buildVerificationGateSteps();
    expect(full.map((s) => `${s.cmd} ${s.args.join(" ")}`)).toEqual([
      "pnpm exec tsc --noEmit",
      "pnpm test",
      "node src/i18n/verify.ts",
      "pnpm build",
      "cargo test --workspace",
      "cargo clippy --workspace",
    ]);
    expect(full[4].envOverrides).toEqual({ RUSTFLAGS: "-D warnings" });

    const minimal = buildVerificationGateSteps({
      includeBuild: false,
      includeClippy: false,
    });
    expect(minimal.map((s) => `${s.cmd} ${s.args.join(" ")}`)).toEqual([
      "pnpm exec tsc --noEmit",
      "pnpm test",
      "node src/i18n/verify.ts",
      "cargo test --workspace",
    ]);
  });

  it("executes verification gate steps in order via injected runner", () => {
    const calls = [];
    const runner = vi.fn((cmd, args, opts) => {
      calls.push({ cmd, args, rustflags: opts.env.RUSTFLAGS });
      return "";
    });
    const logger = { log: vi.fn() };

    runVerificationGate({ cwd: "/tmp/repo", runner, logger });
    expect(calls).toHaveLength(6);
    expect(calls[0]).toEqual({
      cmd: "pnpm",
      args: ["exec", "tsc", "--noEmit"],
      rustflags: process.env.RUSTFLAGS,
    });
    expect(calls[4]).toEqual({
      cmd: "cargo",
      args: ["test", "--workspace"],
      rustflags: "-D warnings",
    });
    expect(calls[5]).toEqual({
      cmd: "cargo",
      args: ["clippy", "--workspace"],
      rustflags: process.env.RUSTFLAGS,
    });
  });

  it("resolves GitHub token for sj719045032 without switching active gh account", () => {
    const repoInfo = parseGitHubRepoFromRemote(
      "https://github.com/sj719045032/agent-teams.git",
    );
    expect(resolvePreferredGhUser(repoInfo, "", {})).toBe("sj719045032");
    expect(
      resolvePreferredGhUser(repoInfo, "", { RELEASE_GH_USER: "custom-user" }),
    ).toBe("custom-user");
    expect(resolvePreferredGhUser(repoInfo, "explicit-user", {})).toBe(
      "explicit-user",
    );

    const captureFn = vi.fn((cmd, args) => {
      if (
        cmd === "gh" &&
        args.join(" ") === "auth token --user sj719045032"
      ) {
        return "gho_isolated_token\n";
      }
      return null;
    });
    const logger = { log: vi.fn(), warn: vi.fn() };

    const ghEnv = resolveGitHubEnv(repoInfo, "", {
      captureFn,
      env: {},
      logger,
    });

    expect(ghEnv.GH_TOKEN).toBe("gho_isolated_token");
    expect(ghEnv.GIT_TERMINAL_PROMPT).toBe("0");
    // Must only inspect token via `gh auth token --user ...`, never `gh auth switch`
    expect(captureFn).toHaveBeenCalledTimes(1);
    expect(captureFn).toHaveBeenCalledWith("gh", [
      "auth",
      "token",
      "--user",
      "sj719045032",
    ]);
  });

  it("fails when explicit --gh-user has no keyring token instead of silently falling back", () => {
    const repoInfo = parseGitHubRepoFromRemote(
      "https://github.com/sj719045032/agent-teams.git",
    );
    const captureFn = vi.fn(() => null);
    const logger = { log: vi.fn(), warn: vi.fn() };

    expect(() =>
      resolveGitHubEnv(repoInfo, "missing-user", {
        captureFn,
        env: {},
        logger,
      }),
    ).toThrow(/Failed to obtain gh token for specified user "missing-user"/);
  });

  it("builds git args that clear inherited credential helpers and rewrite SSH remotes to HTTPS", () => {
    const args = buildGitWithTokenArgs(["push", "origin", "main:main"]);
    expect(args).toEqual([
      "-c",
      "credential.helper=",
      "-c",
      'credential.helper=!f() { echo username=x-access-token; echo password="$GH_TOKEN"; }; f',
      "-c",
      "url.https://github.com/.insteadOf=git@github.com:",
      "-c",
      "url.https://github.com/.insteadOf=ssh://git@github.com/",
      "push",
      "origin",
      "main:main",
    ]);
  });

  it("extracts fields from [package] section only and formats commands safely", () => {
    const toml = `
[workspace]
name = "wrong"

[package]
name = "agent-teams"
version = "0.1.4"
`;
    expect(extractCargoPackageField(toml, "name")).toBe("agent-teams");
    expect(extractCargoPackageField(toml, "version")).toBe("0.1.4");
    expect(
      formatCommand("cargo", ["test", "--workspace"], {
        RUSTFLAGS: "-D warnings",
      }),
    ).toBe("RUSTFLAGS='-D warnings' cargo test --workspace");
  });
});
