import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
  buildExecutionPlan,
  buildLocalTauriBuildArgs,
  gracefulQuitApp,
  parseArgs,
  parsePids,
  replaceAppBundleAtomic,
  resolveBuiltAppPath,
  resolveLocalTargetTriple,
} from "./local-app.mjs";

describe("local-app helpers", () => {
  it("resolves target triples and built .app paths", () => {
    expect(resolveLocalTargetTriple("native")).toBe("");
    expect(resolveLocalTargetTriple("host", "arm64")).toBe(
      "aarch64-apple-darwin",
    );
    expect(resolveLocalTargetTriple("host", "x64")).toBe("x86_64-apple-darwin");
    expect(resolveLocalTargetTriple("arm64")).toBe("aarch64-apple-darwin");
    expect(resolveLocalTargetTriple("intel")).toBe("x86_64-apple-darwin");
    expect(() => resolveLocalTargetTriple("linux-x64")).toThrow();

    expect(
      resolveBuiltAppPath({
        targetDirectory: "/tmp/cargo-target",
        targetTriple: "",
        productName: "Baton",
      }),
    ).toBe("/tmp/cargo-target/release/bundle/macos/Baton.app");

    expect(
      resolveBuiltAppPath({
        targetDirectory: "/tmp/cargo-target",
        targetTriple: "aarch64-apple-darwin",
        productName: "Baton",
      }),
    ).toBe(
      "/tmp/cargo-target/aarch64-apple-darwin/release/bundle/macos/Baton.app",
    );

    expect(
      resolveBuiltAppPath({
        targetDirectory: "/tmp/cargo-target",
        explicitAppPath: "/custom/MyBaton.app",
      }),
    ).toBe("/custom/MyBaton.app");
  });

  it("builds unsigned local tauri build arguments", () => {
    expect(buildLocalTauriBuildArgs()).toEqual([
      "tauri",
      "build",
      "--bundles",
      "app",
      "--config",
      '{"bundle":{"createUpdaterArtifacts":false}}',
    ]);

    expect(
      buildLocalTauriBuildArgs({
        targetTriple: "aarch64-apple-darwin",
        bundles: "app,dmg",
      }),
    ).toEqual([
      "tauri",
      "build",
      "--bundles",
      "app,dmg",
      "--target",
      "aarch64-apple-darwin",
      "--config",
      '{"bundle":{"createUpdaterArtifacts":false}}',
    ]);
  });

  it("parses CLI flags and validates --quit-timeout", () => {
    const parsed = parseArgs([
      "--target",
      "arm64",
      "--bundles",
      "all",
      "--install-path",
      "/Applications/Baton.app",
      "--quit-timeout",
      "15",
      "--skip-clippy",
      "--no-restart",
      "--dry-run",
    ]);
    expect(parsed).toMatchObject({
      target: "arm64",
      bundles: "all",
      installPath: "/Applications/Baton.app",
      quitTimeout: 15,
      skipClippy: true,
      noRestart: true,
      dryRun: true,
    });

    expect(() => parseArgs(["--quit-timeout", "0"])).toThrow(
      /--quit-timeout must be a positive number/,
    );
    expect(() => parseArgs(["--unknown-flag"])).toThrow(/Unknown option/);
  });

  it("parses PIDs while excluding self PID", () => {
    expect(parsePids("101\n202\n303\n", 202)).toEqual([101, 303]);
    expect(parsePids("", 100)).toEqual([]);
  });

  it("gracefully quits running app via AppleScript without forcing when it exits promptly", () => {
    let pollCount = 0;
    const captureFn = vi.fn((cmd) => {
      if (cmd === "pgrep") {
        pollCount += 1;
        return pollCount === 1 ? "4242\n" : "";
      }
      return "";
    });
    const killFn = vi.fn();
    const logger = { log: vi.fn(), warn: vi.fn() };

    const result = gracefulQuitApp({
      installPath: "/Applications/Baton.app",
      productName: "Baton",
      identifier: "com.tinystone.baton",
      timeoutSec: 2,
      captureFn,
      sleepFn: vi.fn(),
      killFn,
      logger,
    });

    expect(result).toEqual({ stopped: true, forced: false });
    expect(killFn).not.toHaveBeenCalled();
    expect(captureFn).toHaveBeenCalledWith(
      "osascript",
      expect.arrayContaining([
        "-e",
        'if application id "com.tinystone.baton" is running then tell application id "com.tinystone.baton" to quit',
      ]),
    );
  });

  it("replaces an existing app bundle atomically and rolls back on failure", () => {
    const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "baton-local-app-"));
    try {
      const srcApp = path.join(tmpRoot, "src", "Baton.app");
      const destApp = path.join(tmpRoot, "Applications", "Baton.app");
      fs.mkdirSync(path.join(srcApp, "Contents"), { recursive: true });
      fs.writeFileSync(path.join(srcApp, "Contents", "version.txt"), "new-v2");
      fs.mkdirSync(path.join(destApp, "Contents"), { recursive: true });
      fs.writeFileSync(path.join(destApp, "Contents", "version.txt"), "old-v1");

      const copyRecursive = (src, dst) =>
        fs.cpSync(src, dst, { recursive: true });
      const xattrFn = vi.fn(() => "");
      const logger = { log: vi.fn(), warn: vi.fn(), error: vi.fn() };

      // 1. Failing verification must leave old bundle untouched and clean up stage
      expect(() =>
        replaceAppBundleAtomic({
          sourceAppPath: srcApp,
          installPath: destApp,
          copyFn: copyRecursive,
          verifyFn: () => {
            throw new Error("corrupt staged bundle");
          },
          xattrFn,
          logger,
        }),
      ).toThrow(/corrupt staged bundle/);
      expect(
        fs.readFileSync(path.join(destApp, "Contents", "version.txt"), "utf8"),
      ).toBe("old-v1");

      // 2. Successful replacement swaps in new bundle and clears quarantine
      replaceAppBundleAtomic({
        sourceAppPath: srcApp,
        installPath: destApp,
        copyFn: copyRecursive,
        verifyFn: (staged) => {
          if (!fs.existsSync(path.join(staged, "Contents", "version.txt"))) {
            throw new Error("missing file");
          }
        },
        xattrFn,
        logger,
      });

      expect(
        fs.readFileSync(path.join(destApp, "Contents", "version.txt"), "utf8"),
      ).toBe("new-v2");
      expect(xattrFn).toHaveBeenCalledWith(destApp);

      // No leftover staging or backup folders
      const entries = fs.readdirSync(path.join(tmpRoot, "Applications"));
      expect(entries).toEqual(["Baton.app"]);
    } finally {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    }
  });

  it("builds a complete dry-run execution plan", () => {
    const plan = buildExecutionPlan({
      opts: parseArgs(["--dry-run"]),
      metadata: {
        productName: "Baton",
        identifier: "com.tinystone.baton",
        binaryName: "agent-teams",
      },
      targetTriple: "",
      sourceAppPath: "/tmp/target/release/bundle/macos/Baton.app",
      installPath: "/Applications/Baton.app",
    });

    expect(plan.map((s) => s.title)).toEqual([
      "Verification gate",
      "Local Tauri macOS build",
      "Bundle integrity verification",
      "Replace installed app",
      "Graceful relaunch",
    ]);
    expect(plan[0].commands).toContain("cargo clippy --workspace");
    expect(plan[4].commands).toEqual(["open -a /Applications/Baton.app"]);
  });
});
