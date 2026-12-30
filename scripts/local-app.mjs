#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import {
  DEFAULT_REPO_ROOT,
  buildVerificationGateSteps,
  formatCommand,
  getCargoTargetDirectory,
  readWorkspaceMetadata,
  runCommand,
  runVerificationGate,
  tryCapture,
} from "./lib/workflow-utils.mjs";

const TARGET_ALIASES = {
  native: "",
  aarch64: "aarch64-apple-darwin",
  arm64: "aarch64-apple-darwin",
  "aarch64-apple-darwin": "aarch64-apple-darwin",
  x64: "x86_64-apple-darwin",
  x86_64: "x86_64-apple-darwin",
  intel: "x86_64-apple-darwin",
  "x86_64-apple-darwin": "x86_64-apple-darwin",
};

export function resolveLocalTargetTriple(targetArg = "native", arch = process.arch) {
  const raw = String(targetArg || "native").trim().toLowerCase();
  if (!raw || raw === "native") {
    return "";
  }
  if (raw === "host") {
    if (arch === "arm64") return "aarch64-apple-darwin";
    if (arch === "x64") return "x86_64-apple-darwin";
    throw new Error(`Unsupported macOS host architecture: ${arch}`);
  }
  if (raw in TARGET_ALIASES) {
    return TARGET_ALIASES[raw];
  }
  throw new Error(
    `Unknown target "${targetArg}". Supported: native, host, aarch64-apple-darwin, x86_64-apple-darwin (or aliases arm64, x64).`,
  );
}

export function resolveBuiltAppPath({
  targetDirectory,
  targetTriple = "",
  productName = "Baton",
  explicitAppPath = "",
}) {
  if (explicitAppPath) {
    return path.resolve(explicitAppPath);
  }
  const parts = targetTriple
    ? [targetDirectory, targetTriple, "release", "bundle", "macos", `${productName}.app`]
    : [targetDirectory, "release", "bundle", "macos", `${productName}.app`];
  return path.join(...parts);
}

export function buildLocalTauriBuildArgs({
  targetTriple = "",
  bundles = "app",
} = {}) {
  const args = ["tauri", "build"];
  if (bundles) {
    args.push("--bundles", bundles);
  }
  if (targetTriple) {
    args.push("--target", targetTriple);
  }
  args.push(
    "--config",
    JSON.stringify({ bundle: { createUpdaterArtifacts: false } }),
  );
  return args;
}

export function parseArgs(argv) {
  const opts = {
    target: "native",
    bundles: "app",
    appPath: "",
    installPath: "",
    skipChecks: false,
    skipClippy: false,
    skipBuild: false,
    noRestart: false,
    noXattr: false,
    quitTimeout: 10,
    dryRun: false,
    runChecks: false,
    help: false,
  };

  const requireValue = (flag, i) => {
    if (i + 1 >= argv.length || argv[i + 1].startsWith("--")) {
      throw new Error(`Option ${flag} requires a value.`);
    }
    return argv[i + 1];
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    switch (arg) {
      case "-h":
      case "--help":
        opts.help = true;
        break;
      case "--target":
        opts.target = requireValue(arg, i);
        i += 1;
        break;
      case "--bundles":
        opts.bundles = requireValue(arg, i);
        i += 1;
        break;
      case "--app-path":
        opts.appPath = requireValue(arg, i);
        i += 1;
        break;
      case "--install-path":
        opts.installPath = requireValue(arg, i);
        i += 1;
        break;
      case "--quit-timeout": {
        const raw = requireValue(arg, i);
        const parsed = Number(raw);
        if (!Number.isFinite(parsed) || parsed <= 0) {
          throw new Error(`--quit-timeout must be a positive number of seconds (got "${raw}").`);
        }
        opts.quitTimeout = parsed;
        i += 1;
        break;
      }
      case "--skip-checks":
        opts.skipChecks = true;
        break;
      case "--skip-clippy":
        opts.skipClippy = true;
        break;
      case "--skip-build":
        opts.skipBuild = true;
        break;
      case "--no-restart":
        opts.noRestart = true;
        break;
      case "--no-xattr":
        opts.noXattr = true;
        break;
      case "--dry-run":
        opts.dryRun = true;
        break;
      case "--run-checks":
        opts.runChecks = true;
        break;
      default:
        throw new Error(`Unknown option: ${arg}. Run with --help for usage.`);
    }
  }
  return opts;
}

function printHelp() {
  console.log(`Baton Local Test, Build, Install & Graceful Restart Script (macOS)

Usage:
  node scripts/local-app.mjs [options]
  pnpm run app:local -- [options]

Workflow:
  1. Run pre-flight verification gate (tsc, vitest, i18n, frontend build, cargo test, clippy)
  2. Build local macOS .app bundle (unsigned updater mode, fast default --bundles app)
  3. Validate built Baton.app bundle integrity (Info.plist, executable, size)
  4. Gracefully quit running Baton, atomically replace /Applications/Baton.app, clear quarantine
  5. Relaunch /Applications/Baton.app and verify startup

Options:
  --target <spec>         Build target: native (default), host, aarch64-apple-darwin,
                          x86_64-apple-darwin (aliases: arm64, x64)
  --bundles <list>        Tauri bundle formats (default: app; e.g. app,dmg or all)
  --app-path <path>       Override source .app bundle path (useful with --skip-build)
  --install-path <path>   Override install target path (default: /Applications/Baton.app)
  --quit-timeout <sec>    Graceful quit wait timeout in seconds (default: 10)
  --skip-checks           Skip pre-flight verification gate
  --skip-clippy           Skip \`cargo clippy --workspace\` in verification gate
  --skip-build            Reuse existing .app bundle instead of running \`pnpm tauri build\`
  --no-restart            Replace installed app without relaunching
  --no-xattr              Skip \`xattr -cr <install-path>\`
  --dry-run               Validate paths & print execution plan without building or modifying the app
  --run-checks            Execute read-only verification gate even during --dry-run
  -h, --help              Show this help message
`);
}

function sleepMs(ms) {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

export function parsePids(output, selfPid = process.pid) {
  return String(output || "")
    .split(/\r?\n/)
    .map((line) => Number.parseInt(line.trim(), 10))
    .filter((pid) => Number.isInteger(pid) && pid > 0 && pid !== selfPid);
}

export function findRunningAppPids(installPath, { captureFn = tryCapture } = {}) {
  const execPrefix = `${path.resolve(installPath)}/Contents/MacOS/`;
  const raw = captureFn("pgrep", ["-f", execPrefix]);
  return parsePids(raw);
}

export function verifyAppBundle(
  appPath,
  {
    fallbackBinaryName = "agent-teams",
    captureFn = tryCapture,
    runner = runCommand,
    fsModule = fs,
  } = {},
) {
  const resolved = path.resolve(appPath);
  if (!fsModule.existsSync(resolved) || !fsModule.statSync(resolved).isDirectory()) {
    throw new Error(`Built app bundle not found: ${resolved}`);
  }

  const infoPlist = path.join(resolved, "Contents", "Info.plist");
  if (!fsModule.existsSync(infoPlist)) {
    throw new Error(`Missing Info.plist in app bundle: ${infoPlist}`);
  }

  runner("plutil", ["-lint", infoPlist], { capture: true });

  const plistExecutable = captureFn("/usr/libexec/PlistBuddy", [
    "-c",
    "Print :CFBundleExecutable",
    infoPlist,
  ])?.trim();
  const executableName = plistExecutable || fallbackBinaryName;
  const executablePath = path.join(resolved, "Contents", "MacOS", executableName);

  if (!fsModule.existsSync(executablePath)) {
    throw new Error(`App main executable not found: ${executablePath}`);
  }
  fsModule.accessSync(executablePath, fsModule.constants.X_OK);

  const bundleVersion =
    captureFn("/usr/libexec/PlistBuddy", [
      "-c",
      "Print :CFBundleShortVersionString",
      infoPlist,
    ])?.trim() || "";
  const sizeLine = captureFn("du", ["-sh", resolved])?.trim() || "";

  return {
    appPath: resolved,
    infoPlist,
    executableName,
    executablePath,
    bundleVersion,
    sizeSummary: sizeLine.split(/\s+/)[0] || "",
  };
}

export function gracefulQuitApp({
  installPath,
  productName = "Baton",
  identifier = "com.tinystone.baton",
  timeoutSec = 10,
  captureFn = tryCapture,
  sleepFn = sleepMs,
  killFn = (pid, signal) => process.kill(pid, signal),
  logger = console,
}) {
  const resolvedInstall = path.resolve(installPath);
  const initialPids = findRunningAppPids(resolvedInstall, { captureFn });
  const isDefaultApplicationsTarget =
    resolvedInstall === path.resolve("/Applications", `${productName}.app`);

  if (initialPids.length === 0 && !isDefaultApplicationsTarget) {
    logger.log(`ℹ️  No running process detected for ${resolvedInstall}.`);
    return { stopped: false, forced: false };
  }

  if (initialPids.length > 0) {
    logger.log(
      `🛑 Gracefully quitting ${productName} (PID: ${initialPids.join(", ")})...`,
    );
  } else {
    logger.log(`🛑 Checking running ${productName} (${identifier}) for graceful quit...`);
  }

  // Ask macOS app to quit gracefully via AppleScript (handles unsaved state / clean shutdown)
  const appleScript = isDefaultApplicationsTarget
    ? `if application id "${identifier}" is running then tell application id "${identifier}" to quit`
    : `tell application "${resolvedInstall.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}" to quit`;
  captureFn("osascript", ["-e", appleScript]);

  const deadline = Date.now() + timeoutSec * 1000;
  let remaining = findRunningAppPids(resolvedInstall, { captureFn });
  while (remaining.length > 0 && Date.now() < deadline) {
    sleepFn(250);
    remaining = findRunningAppPids(resolvedInstall, { captureFn });
  }

  if (remaining.length === 0) {
    if (initialPids.length > 0) {
      logger.log(`✅ ${productName} exited gracefully.`);
    }
    return { stopped: initialPids.length > 0, forced: false };
  }

  logger.warn(
    `⚠️  ${productName} did not exit within ${timeoutSec}s (PID: ${remaining.join(", ")}); sending SIGTERM...`,
  );
  for (const pid of remaining) {
    try {
      killFn(pid, "SIGTERM");
    } catch {
      // Process may have exited between check and kill
    }
  }

  const termDeadline = Date.now() + 3000;
  remaining = findRunningAppPids(resolvedInstall, { captureFn });
  while (remaining.length > 0 && Date.now() < termDeadline) {
    sleepFn(200);
    remaining = findRunningAppPids(resolvedInstall, { captureFn });
  }

  if (remaining.length === 0) {
    logger.log(`✅ ${productName} terminated after SIGTERM.`);
    return { stopped: true, forced: true };
  }

  logger.warn(
    `⚠️  ${productName} still alive after SIGTERM (PID: ${remaining.join(", ")}); sending SIGKILL...`,
  );
  for (const pid of remaining) {
    try {
      killFn(pid, "SIGKILL");
    } catch {
      // Ignore ESRCH
    }
  }
  sleepFn(500);
  return { stopped: true, forced: true };
}

export function replaceAppBundleAtomic({
  sourceAppPath,
  installPath,
  copyFn = (src, dest) => runCommand("ditto", [src, dest]),
  verifyFn = null,
  clearQuarantine = true,
  xattrFn = (target) => tryCapture("xattr", ["-cr", target]),
  fsModule = fs,
  logger = console,
}) {
  const src = path.resolve(sourceAppPath);
  const dest = path.resolve(installPath);
  if (src === dest) {
    throw new Error(`Source and install path must differ: ${dest}`);
  }
  if (!fsModule.existsSync(src)) {
    throw new Error(`Source app bundle does not exist: ${src}`);
  }

  const parentDir = path.dirname(dest);
  const baseName = path.basename(dest);
  fsModule.mkdirSync(parentDir, { recursive: true });

  const suffix = `${process.pid}.${Date.now()}`;
  const stagePath = path.join(parentDir, `.${baseName}.staging.${suffix}`);
  const backupPath = path.join(parentDir, `.${baseName}.backup.${suffix}`);

  let movedExistingToBackup = false;
  let installed = false;

  try {
    logger.log(`📦 Staging bundle into ${stagePath}...`);
    copyFn(src, stagePath);

    if (verifyFn) {
      verifyFn(stagePath);
    }

    if (fsModule.existsSync(dest)) {
      fsModule.renameSync(dest, backupPath);
      movedExistingToBackup = true;
    }

    fsModule.renameSync(stagePath, dest);
    installed = true;

    if (movedExistingToBackup) {
      fsModule.rmSync(backupPath, { recursive: true, force: true });
    }
  } catch (err) {
    if (!installed && movedExistingToBackup && fsModule.existsSync(backupPath)) {
      try {
        if (fsModule.existsSync(dest)) {
          fsModule.rmSync(dest, { recursive: true, force: true });
        }
        fsModule.renameSync(backupPath, dest);
        logger.warn(`↩️  Restored previous app bundle at ${dest} after failed replacement.`);
      } catch (restoreErr) {
        logger.error(
          `❌ Failed to restore backup bundle (${backupPath}): ${restoreErr instanceof Error ? restoreErr.message : String(restoreErr)}`,
        );
      }
    }
    throw err;
  } finally {
    if (fsModule.existsSync(stagePath)) {
      fsModule.rmSync(stagePath, { recursive: true, force: true });
    }
  }

  if (clearQuarantine) {
    const res = xattrFn(dest);
    if (res === null) {
      logger.warn(`⚠️  xattr -cr ${dest} returned non-zero (continuing).`);
    }
  }

  logger.log(`✅ Installed ${dest}`);
  return { installPath: dest };
}

export function buildExecutionPlan({
  opts,
  metadata,
  targetTriple,
  sourceAppPath,
  installPath,
}) {
  const sections = [];

  if (!opts.skipChecks) {
    const gateSteps = buildVerificationGateSteps({
      includeBuild: true,
      includeClippy: !opts.skipClippy,
    });
    sections.push({
      title: "Verification gate",
      commands: gateSteps.map((s) =>
        formatCommand(s.cmd, s.args, s.envOverrides),
      ),
    });
  } else {
    sections.push({
      title: "Verification gate",
      commands: ["(skipped via --skip-checks)"],
    });
  }

  if (!opts.skipBuild) {
    const buildArgs = buildLocalTauriBuildArgs({
      targetTriple,
      bundles: opts.bundles,
    });
    sections.push({
      title: "Local Tauri macOS build",
      commands: [formatCommand("pnpm", buildArgs)],
    });
  } else {
    sections.push({
      title: "Local Tauri macOS build",
      commands: [`(skipped via --skip-build; reusing ${sourceAppPath})`],
    });
  }

  sections.push({
    title: "Bundle integrity verification",
    commands: [
      `plutil -lint ${JSON.stringify(path.join(sourceAppPath, "Contents", "Info.plist"))}`,
      `verify executable ${path.join(sourceAppPath, "Contents", "MacOS", metadata.binaryName)}`,
    ],
  });

  const installCommands = [
    `graceful quit ${metadata.productName} (${metadata.identifier}, timeout ${opts.quitTimeout}s)`,
    `atomic ditto ${sourceAppPath} -> ${installPath}`,
  ];
  if (!opts.noXattr) {
    installCommands.push(formatCommand("xattr", ["-cr", installPath]));
  }
  sections.push({
    title: "Replace installed app",
    commands: installCommands,
  });

  if (!opts.noRestart) {
    sections.push({
      title: "Graceful relaunch",
      commands: [formatCommand("open", ["-a", installPath])],
    });
  } else {
    sections.push({
      title: "Graceful relaunch",
      commands: ["(skipped via --no-restart)"],
    });
  }

  return sections;
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }

  if (process.platform !== "darwin") {
    throw new Error(
      `Local macOS app build & restart must run on macOS (current platform: ${process.platform}).`,
    );
  }

  const repoRoot = DEFAULT_REPO_ROOT;
  const metadata = readWorkspaceMetadata(repoRoot);
  const targetTriple = resolveLocalTargetTriple(opts.target);
  const targetDirectory = getCargoTargetDirectory(repoRoot);
  const sourceAppPath = resolveBuiltAppPath({
    targetDirectory,
    targetTriple,
    productName: metadata.productName,
    explicitAppPath: opts.appPath,
  });
  const installPath = path.resolve(
    opts.installPath || path.join("/Applications", `${metadata.productName}.app`),
  );

  console.log(`\n🛠️  ${metadata.productName} Local Build, Install & Restart`);
  console.log(`   Version:      ${metadata.packageVersion}`);
  console.log(`   Target:       ${targetTriple || `native (${process.arch})`}`);
  console.log(`   Source .app:  ${sourceAppPath}`);
  console.log(`   Install path: ${installPath}`);
  console.log(
    `   Mode:         ${opts.dryRun ? "DRY RUN (no build/install/restart mutations)" : "BUILD + INSTALL + RESTART"}\n`,
  );

  if (opts.dryRun) {
    const plan = buildExecutionPlan({
      opts,
      metadata,
      targetTriple,
      sourceAppPath,
      installPath,
    });
    for (const [idx, section] of plan.entries()) {
      console.log(`${idx + 1}. ${section.title}`);
      for (const line of section.commands) {
        console.log(`   - ${line}`);
      }
    }
    if (opts.runChecks && !opts.skipChecks) {
      runVerificationGate({
        cwd: repoRoot,
        includeBuild: true,
        includeClippy: !opts.skipClippy,
      });
    }
    console.log(
      `\n✅ Dry run complete. No changes were made to ${installPath} and running ${metadata.productName} was not interrupted.`,
    );
    return;
  }

  if (!opts.skipChecks) {
    runVerificationGate({
      cwd: repoRoot,
      includeBuild: true,
      includeClippy: !opts.skipClippy,
    });
  } else {
    console.log("⏭️  --skip-checks enabled: skipping pre-flight verification gate.");
  }

  if (!opts.skipBuild) {
    const buildArgs = buildLocalTauriBuildArgs({
      targetTriple,
      bundles: opts.bundles,
    });
    console.log(`\n🔨 Building ${metadata.productName} (${formatCommand("pnpm", buildArgs)})...`);
    runCommand("pnpm", buildArgs, { cwd: repoRoot });
  } else {
    console.log(`\n⏭️  --skip-build enabled: reusing ${sourceAppPath}`);
  }

  console.log("\n🔎 Verifying built app bundle...");
  const verified = verifyAppBundle(sourceAppPath, {
    fallbackBinaryName: metadata.binaryName,
  });
  console.log(
    `   OK: ${verified.appPath} (exec: ${verified.executableName}, version: ${verified.bundleVersion || metadata.packageVersion}, size: ${verified.sizeSummary || "unknown"})`,
  );

  console.log("\n🔄 Replacing installed app...");
  gracefulQuitApp({
    installPath,
    productName: metadata.productName,
    identifier: metadata.identifier,
    timeoutSec: opts.quitTimeout,
  });

  replaceAppBundleAtomic({
    sourceAppPath: verified.appPath,
    installPath,
    verifyFn: (stagedPath) =>
      verifyAppBundle(stagedPath, { fallbackBinaryName: metadata.binaryName }),
    clearQuarantine: !opts.noXattr,
  });

  if (!opts.noRestart) {
    console.log(`\n🚀 Relaunching ${installPath}...`);
    runCommand("open", ["-a", installPath], { cwd: repoRoot });

    const deadline = Date.now() + 3000;
    let startedPids = findRunningAppPids(installPath);
    while (startedPids.length === 0 && Date.now() < deadline) {
      sleepMs(250);
      startedPids = findRunningAppPids(installPath);
    }
    if (startedPids.length > 0) {
      console.log(
        `✅ ${metadata.productName} is running (PID: ${startedPids.join(", ")}).`,
      );
    } else {
      console.log(
        `ℹ️  Launch requested via \`open -a ${installPath}\` (process still starting).`,
      );
    }
  } else {
    console.log("\n⏭️  --no-restart enabled: skipped app relaunch.");
  }

  console.log(`\n🎉 Local install complete: ${installPath}`);
}

const isDirectRun =
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;

if (isDirectRun) {
  try {
    main();
  } catch (err) {
    console.error(
      `\n❌ Local build & restart failed: ${err instanceof Error ? err.message : String(err)}`,
    );
    process.exit(1);
  }
}
