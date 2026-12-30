#!/usr/bin/env node

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import {
  DEFAULT_REPO_ROOT,
  buildGitWithTokenArgs,
  buildVerificationGateSteps,
  extractCargoPackageVersion,
  formatCommand,
  getCargoTargetDirectory,
  parseGitHubRepoFromRemote,
  readWorkspaceMetadata,
  resolveGitHubEnv,
  resolvePreferredGhUser,
  runCommand,
  runGitWithToken,
  runVerificationGate,
  tryCapture,
} from "./lib/workflow-utils.mjs";

export { extractCargoPackageVersion, parseGitHubRepoFromRemote };

export const DEFAULT_SIGNING_KEY_PATH = path.join(
  os.homedir(),
  ".tauri",
  "agent-teams.key",
);

export const DEFAULT_RELEASE_BRANCH = "main";

export const PLACEHOLDER_RELEASE_BODIES = new Set([
  "",
  "Desktop build for macOS (Apple Silicon & Intel). See release assets below.",
]);

export const MACOS_TARGETS = {
  "aarch64-apple-darwin": {
    triple: "aarch64-apple-darwin",
    dmgArch: "aarch64",
    tarArch: "aarch64",
    updaterPlatform: "darwin-aarch64",
    label: "Apple Silicon (arm64)",
  },
  "x86_64-apple-darwin": {
    triple: "x86_64-apple-darwin",
    dmgArch: "x64",
    tarArch: "x64",
    updaterPlatform: "darwin-x86_64",
    label: "Intel (x86_64)",
  },
};

const TARGET_ALIASES = {
  aarch64: "aarch64-apple-darwin",
  arm64: "aarch64-apple-darwin",
  "aarch64-apple-darwin": "aarch64-apple-darwin",
  x64: "x86_64-apple-darwin",
  x86_64: "x86_64-apple-darwin",
  intel: "x86_64-apple-darwin",
  "x86_64-apple-darwin": "x86_64-apple-darwin",
};

export function hostTargetTriple(arch = process.arch) {
  if (arch === "arm64") return "aarch64-apple-darwin";
  if (arch === "x64") return "x86_64-apple-darwin";
  throw new Error(`Unsupported macOS host architecture: ${arch}`);
}

export function resolveTargetSpecs(targetsArg = "host", arch = process.arch) {
  const raw = String(targetsArg || "host").trim().toLowerCase();
  if (!raw || raw === "host") {
    const triple = hostTargetTriple(arch);
    return [MACOS_TARGETS[triple]];
  }
  if (raw === "all" || raw === "both") {
    return [
      MACOS_TARGETS["aarch64-apple-darwin"],
      MACOS_TARGETS["x86_64-apple-darwin"],
    ];
  }

  const seen = new Set();
  const specs = [];
  for (const part of raw.split(",").map((s) => s.trim()).filter(Boolean)) {
    const triple = TARGET_ALIASES[part];
    if (!triple) {
      throw new Error(
        `Unknown target "${part}". Supported: host, all, aarch64-apple-darwin, x86_64-apple-darwin (or aliases arm64, x64).`,
      );
    }
    if (!seen.has(triple)) {
      seen.add(triple);
      specs.push(MACOS_TARGETS[triple]);
    }
  }
  if (specs.length === 0) {
    throw new Error("At least one macOS build target is required.");
  }
  return specs;
}

export function validateVersions({
  packageVersion,
  tauriVersion,
  tauriCargoVersion,
  coreCargoVersion,
  tag,
  allowTagMismatch = false,
}) {
  const entries = [
    ["package.json", packageVersion],
    ["src-tauri/tauri.conf.json", tauriVersion],
    ["src-tauri/Cargo.toml", tauriCargoVersion],
    ["crates/agent-teams-core/Cargo.toml", coreCargoVersion],
  ];
  for (const [file, ver] of entries) {
    if (!ver || !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(ver)) {
      throw new Error(`Invalid or missing semantic version in ${file}: "${ver}"`);
    }
  }
  const unique = new Set(entries.map(([, v]) => v));
  if (unique.size !== 1) {
    const details = entries.map(([f, v]) => `  - ${f}: ${v}`).join("\n");
    throw new Error(`Version mismatch across workspace files:\n${details}`);
  }
  const version = packageVersion;
  const resolvedTag = tag || `v${version}`;
  if (!allowTagMismatch && resolvedTag !== `v${version}`) {
    throw new Error(
      `Release tag "${resolvedTag}" does not match workspace version "${version}" (expected "v${version}"). Pass --allow-tag-mismatch to override.`,
    );
  }
  return { version, tag: resolvedTag };
}

export function validateReleaseBranch({
  currentBranch,
  expectedBranch = DEFAULT_RELEASE_BRANCH,
}) {
  const actual = String(currentBranch || "").trim();
  const expected = String(expectedBranch || DEFAULT_RELEASE_BRANCH).trim();
  if (!actual || actual === "HEAD") {
    throw new Error(
      `Cannot push release branch from detached HEAD. Checkout "${expected}" first or pass --skip-push-main.`,
    );
  }
  if (actual !== expected) {
    throw new Error(
      `Current git branch is "${actual}", expected "${expected}" for --push-main. Checkout "${expected}", pass --branch ${actual}, or pass --skip-push-main.`,
    );
  }
  return actual;
}

export function parseGitHubRepoFromUpdaterEndpoint(tauriConf) {
  const endpoints = tauriConf?.plugins?.updater?.endpoints;
  if (!Array.isArray(endpoints)) return null;
  for (const endpoint of endpoints) {
    const m = String(endpoint || "").match(
      /^https?:\/\/github\.com\/([^/]+)\/([^/]+)\/releases\//i,
    );
    if (m) {
      return {
        owner: m[1],
        repo: m[2],
        slug: `${m[1]}/${m[2]}`,
      };
    }
  }
  return null;
}

export function buildReleaseAssetNames(productName, version, targetSpec) {
  return {
    dmgName: `${productName}_${version}_${targetSpec.dmgArch}.dmg`,
    tarName: `${productName}_${targetSpec.tarArch}.app.tar.gz`,
    sigName: `${productName}_${targetSpec.tarArch}.app.tar.gz.sig`,
  };
}

export function buildUpdaterManifest({
  version,
  notes,
  pubDate,
  repoSlug,
  tag,
  artifacts,
}) {
  const platforms = {};
  for (const item of artifacts) {
    if (!item.updaterPlatform || !item.tarName || !item.signature) {
      throw new Error(
        `Incomplete updater artifact entry for ${item.updaterPlatform || "unknown"}`,
      );
    }
    platforms[item.updaterPlatform] = {
      signature: item.signature.trim(),
      url: `https://github.com/${repoSlug}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(item.tarName)}`,
    };
  }
  return {
    version,
    notes: String(notes || "").trim(),
    pub_date: pubDate || new Date().toISOString(),
    platforms,
  };
}

export function formatDefaultReleaseNotes({
  productName,
  tag,
  targetSpecs,
  commits = [],
}) {
  const archLabels = targetSpecs.map((t) => t.label).join(" & ");
  const header = `${productName} ${tag} (macOS: ${archLabels}):`;
  const cleanCommits = commits
    .map((c) => String(c || "").trim())
    .filter(Boolean);
  if (cleanCommits.length === 0) {
    return `${header}\n- Local macOS release build. See attached artifacts below.`;
  }
  return [header, ...cleanCommits.map((c) => `- ${c}`)].join("\n");
}

export function parseArgs(argv) {
  const opts = {
    targets: "host",
    tag: "",
    repo: "",
    ghUser: "",
    branch: DEFAULT_RELEASE_BRANCH,
    pushMain: false,
    title: "",
    notes: "",
    notesFile: "",
    signingKey: "",
    draft: false,
    dryRun: false,
    plan: false,
    runChecks: false,
    skipChecks: false,
    skipClippy: false,
    skipBuild: false,
    noUpdater: false,
    createTag: false,
    installTargets: false,
    allowDirty: false,
    allowTagMismatch: false,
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
      case "--targets":
      case "--target":
        opts.targets = requireValue(arg, i);
        i += 1;
        break;
      case "--tag":
        opts.tag = requireValue(arg, i);
        i += 1;
        break;
      case "--repo":
        opts.repo = requireValue(arg, i);
        i += 1;
        break;
      case "--gh-user":
        opts.ghUser = requireValue(arg, i);
        i += 1;
        break;
      case "--branch":
        opts.branch = requireValue(arg, i);
        i += 1;
        break;
      case "--push-main":
        opts.pushMain = true;
        break;
      case "--skip-push-main":
        opts.pushMain = false;
        break;
      case "--title":
        opts.title = requireValue(arg, i);
        i += 1;
        break;
      case "--notes":
        opts.notes = requireValue(arg, i);
        i += 1;
        break;
      case "--notes-file":
        opts.notesFile = requireValue(arg, i);
        i += 1;
        break;
      case "--signing-key":
        opts.signingKey = requireValue(arg, i);
        i += 1;
        break;
      case "--draft":
        opts.draft = true;
        break;
      case "--dry-run":
        opts.dryRun = true;
        break;
      case "--plan":
        opts.plan = true;
        opts.dryRun = true;
        break;
      case "--run-checks":
        opts.runChecks = true;
        break;
      case "--skip-checks":
        opts.skipChecks = true;
        break;
      case "--skip-clippy":
        opts.skipClippy = true;
        break;
      case "--skip-build":
        opts.skipBuild = true;
        break;
      case "--no-updater":
        opts.noUpdater = true;
        break;
      case "--create-tag":
        opts.createTag = true;
        break;
      case "--install-targets":
        opts.installTargets = true;
        break;
      case "--allow-dirty":
        opts.allowDirty = true;
        break;
      case "--allow-tag-mismatch":
        opts.allowTagMismatch = true;
        break;
      default:
        throw new Error(`Unknown option: ${arg}. Run with --help for usage.`);
    }
  }
  return opts;
}

function printHelp() {
  console.log(`Baton Online / Local macOS Release Script

Usage:
  node scripts/release-local.mjs [options]
  pnpm run release:publish -- [options]
  pnpm run release:local -- [options]

Workflow:
  1. Pre-flight validation (4-file version parity, git status/branch, signing key, gh token)
  2. Full verification gate (tsc, vitest, i18n, frontend build, cargo test, clippy)
  3. Push release branch (when --push-main) & create/push tag using isolated gh token
     (e.g. sj719045032; never switches global active gh account)
  4. Signed Tauri macOS build & artifact staging (.dmg, .app.tar.gz, .sig, latest.json)
  5. Create/update & publish GitHub Release

Options:
  --targets <spec>        Build targets: host (default), all, aarch64-apple-darwin,
                          x86_64-apple-darwin, or comma-separated list
  --install-targets       Auto-run \`rustup target add\` for missing Rust targets
  --push-main             Verify current branch matches --branch and push to origin
                          using isolated repo-owner/gh-user token before tagging & releasing
  --skip-push-main        Disable --push-main (useful when overriding preset npm scripts)
  --branch <name>         Release branch name for --push-main (default: main)
  --tag <vX.Y.Z>          Release tag (default: v<version> from tauri.conf.json)
  --create-tag            Create annotated git tag & push to origin if missing
  --repo <owner/repo>     Override GitHub repository (default: parsed from origin)
  --gh-user <username>    GitHub CLI account for token lookup without changing active gh user
                          (default: auto-matched to repo owner, e.g. sj719045032)
  --title <title>         Release title (default: "Baton <tag>")
  --notes <markdown>      Release notes body
  --notes-file <path>     Read release notes from file
  --signing-key <path>    Tauri updater private key path (default: ~/.tauri/agent-teams.key)
  --no-updater            Build without updater artifacts or latest.json
  --draft                 Upload assets and keep GitHub Release in draft state
  --dry-run               Build & stage artifacts + latest.json locally without touching GitHub
  --plan                  Fast preflight dry-run: validate versions & print full pipeline plan
                          without building binaries or touching GitHub
  --run-checks            Execute read-only verification gate during --plan
  --skip-checks           Skip pre-flight verification gate
  --skip-clippy           Skip \`cargo clippy --workspace\` in verification gate
  --skip-build            Reuse existing bundles in target/<triple>/release/bundle/
  --allow-dirty           Allow running with uncommitted git changes
  --allow-tag-mismatch    Allow --tag different from v<version>
  -h, --help              Show this help message
`);
}

function inspectSigningConfig(opts, tauriConf, { strict = true } = {}) {
  if (opts.noUpdater) {
    console.log("ℹ️  --no-updater enabled: skipping updater signature & latest.json.");
    return { enabled: false, envOverrides: {}, source: "disabled" };
  }

  const password = process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? "";

  if (process.env.TAURI_SIGNING_PRIVATE_KEY && !opts.signingKey) {
    console.log("🔐 Using TAURI_SIGNING_PRIVATE_KEY from environment.");
    return {
      enabled: true,
      envOverrides: {
        TAURI_SIGNING_PRIVATE_KEY: process.env.TAURI_SIGNING_PRIVATE_KEY,
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password,
      },
      source: "env:TAURI_SIGNING_PRIVATE_KEY",
    };
  }

  const candidatePath =
    opts.signingKey ||
    process.env.TAURI_SIGNING_PRIVATE_KEY_PATH ||
    DEFAULT_SIGNING_KEY_PATH;

  let keyExists = false;
  try {
    keyExists = fs.existsSync(candidatePath);
  } catch {
    keyExists = false;
  }

  if (!keyExists) {
    if (!strict) {
      console.log(
        `⚠️  Signing key not accessible at "${candidatePath}" (plan mode continues; required for real signed release unless --no-updater).`,
      );
      return {
        enabled: true,
        envOverrides: {},
        source: `missing:${candidatePath}`,
      };
    }
    throw new Error(
      `Tauri updater signing key not found at "${candidatePath}".\n` +
        `Provide --signing-key <path>, set TAURI_SIGNING_PRIVATE_KEY, or pass --no-updater to build without auto-update manifests.`,
    );
  }

  let keyContent = "";
  try {
    keyContent = fs.readFileSync(candidatePath, "utf8").trim();
  } catch (err) {
    if (!strict) {
      console.log(
        `⚠️  Signing key at "${candidatePath}" is not readable in current environment (plan mode continues).`,
      );
      return {
        enabled: true,
        envOverrides: {},
        source: `unreadable:${candidatePath}`,
      };
    }
    throw err;
  }

  if (!keyContent) {
    throw new Error(`Signing key file is empty: ${candidatePath}`);
  }

  // Verify matching .pub file against tauri.conf.json pubkey when available
  const pubPath = `${candidatePath}.pub`;
  const configuredPubkey = tauriConf?.plugins?.updater?.pubkey?.trim();
  if (configuredPubkey && fs.existsSync(pubPath)) {
    const localPubkey = fs.readFileSync(pubPath, "utf8").trim();
    if (localPubkey !== configuredPubkey) {
      throw new Error(
        `Public key mismatch!\n` +
          `  ${pubPath} does not match plugins.updater.pubkey in src-tauri/tauri.conf.json.`,
      );
    }
    console.log(
      `🔐 Verified signing keypair (${candidatePath}) matches tauri.conf.json pubkey.`,
    );
  } else {
    console.log(`🔐 Using signing key file: ${candidatePath}`);
  }

  return {
    enabled: true,
    envOverrides: {
      TAURI_SIGNING_PRIVATE_KEY: keyContent,
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password,
    },
    source: candidatePath,
  };
}

function ensureRustTargetsInstalled(targetSpecs, installTargets) {
  const installedRaw = runCommand("rustup", ["target", "list", "--installed"], {
    capture: true,
  });
  const installed = new Set(
    installedRaw
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean),
  );

  for (const spec of targetSpecs) {
    if (installed.has(spec.triple)) continue;
    if (installTargets) {
      console.log(`📦 Installing missing Rust target: ${spec.triple}`);
      runCommand("rustup", ["target", "add", spec.triple]);
    } else {
      throw new Error(
        `Rust target "${spec.triple}" is not installed.\n` +
          `Run \`rustup target add ${spec.triple}\` or re-run with --install-targets.`,
      );
    }
  }
}

function resolveReleaseNotes({
  opts,
  productName,
  tag,
  targetSpecs,
  existingBody,
  repoRoot,
}) {
  if (opts.notesFile) {
    return fs.readFileSync(path.resolve(opts.notesFile), "utf8").trim();
  }
  if (opts.notes) {
    return opts.notes.trim();
  }
  const trimmedExisting = String(existingBody || "").trim();
  if (trimmedExisting && !PLACEHOLDER_RELEASE_BODIES.has(trimmedExisting)) {
    return trimmedExisting;
  }

  // Generate notes from commits between previous tag and current tag/HEAD
  const tagsRaw = tryCapture(
    "git",
    ["tag", "--list", "v*", "--sort=-v:refname"],
    { cwd: repoRoot },
  );
  const allTags = (tagsRaw || "")
    .split(/\r?\n/)
    .map((s) => s.trim())
    .filter(Boolean);
  const prevTag = allTags.find((t) => t !== tag);
  const targetRef = tryCapture(
    "git",
    ["rev-parse", "-q", "--verify", `refs/tags/${tag}`],
    { cwd: repoRoot },
  )
    ? tag
    : "HEAD";
  const range = prevTag ? `${prevTag}..${targetRef}` : targetRef;
  const logRaw = tryCapture(
    "git",
    ["log", range, "--no-merges", "--pretty=format:%s"],
    { cwd: repoRoot },
  );
  const commits = (logRaw || "")
    .split(/\r?\n/)
    .map((s) => s.trim())
    .filter((s) => s && !/^chore\(release\):/i.test(s));

  return formatDefaultReleaseNotes({ productName, tag, targetSpecs, commits });
}

function findSingleFile(dir, matcher, description) {
  if (!fs.existsSync(dir)) {
    throw new Error(
      `Expected output directory does not exist for ${description}: ${dir}`,
    );
  }
  const matches = fs
    .readdirSync(dir)
    .filter((name) => matcher(name))
    .map((name) => path.join(dir, name));
  if (matches.length === 0) {
    throw new Error(`Could not find ${description} in ${dir}`);
  }
  if (matches.length > 1) {
    throw new Error(
      `Found multiple candidates for ${description} in ${dir}: ${matches.join(", ")}`,
    );
  }
  return matches[0];
}

function collectAndStageArtifacts({
  targetDirectory,
  targetSpecs,
  productName,
  version,
  tag,
  updaterEnabled,
}) {
  const stagingDir = path.join(targetDirectory, "release-staging", tag);
  fs.rmSync(stagingDir, { recursive: true, force: true });
  fs.mkdirSync(stagingDir, { recursive: true });

  const uploadedFiles = [];
  const updaterEntries = [];

  for (const spec of targetSpecs) {
    const bundleDir = path.join(targetDirectory, spec.triple, "release", "bundle");
    const dmgDir = path.join(bundleDir, "dmg");
    const macosDir = path.join(bundleDir, "macos");
    const names = buildReleaseAssetNames(productName, version, spec);

    const dmgSrc = findSingleFile(
      dmgDir,
      (name) => name.endsWith(".dmg"),
      `DMG installer (${spec.triple})`,
    );
    const dmgDest = path.join(stagingDir, names.dmgName);
    fs.copyFileSync(dmgSrc, dmgDest);
    uploadedFiles.push(dmgDest);

    if (updaterEnabled) {
      const tarSrc = findSingleFile(
        macosDir,
        (name) => name.endsWith(".app.tar.gz"),
        `updater tarball (${spec.triple})`,
      );
      const sigSrc = findSingleFile(
        macosDir,
        (name) => name.endsWith(".app.tar.gz.sig"),
        `updater signature (${spec.triple})`,
      );

      const tarDest = path.join(stagingDir, names.tarName);
      const sigDest = path.join(stagingDir, names.sigName);
      fs.copyFileSync(tarSrc, tarDest);
      fs.copyFileSync(sigSrc, sigDest);
      uploadedFiles.push(tarDest, sigDest);

      const signature = fs.readFileSync(sigSrc, "utf8").trim();
      if (!signature) {
        throw new Error(`Empty signature file: ${sigSrc}`);
      }
      updaterEntries.push({
        updaterPlatform: spec.updaterPlatform,
        tarName: names.tarName,
        signature,
      });
    }
  }

  return { stagingDir, uploadedFiles, updaterEntries };
}

export function buildReleasePlan({
  opts,
  repoInfo,
  productName,
  version,
  tag,
  targetSpecs,
  preferredGhUser,
  updaterEnabled,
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

  const gitSteps = [
    `resolve isolated GH_TOKEN via \`gh auth token --user ${preferredGhUser}\` (global active gh account untouched)`,
  ];
  if (opts.pushMain) {
    gitSteps.push(
      `verify current branch === "${opts.branch}"`,
      formatCommand(
        "git",
        buildGitWithTokenArgs(["push", "origin", `${opts.branch}:${opts.branch}`]),
      ),
    );
  } else {
    gitSteps.push(`(branch push skipped; pass --push-main to push "${opts.branch}")`);
  }
  if (opts.createTag) {
    gitSteps.push(
      `ensure annotated tag ${tag} and push to origin via isolated GH_TOKEN`,
    );
  } else {
    gitSteps.push(`verify tag ${tag} exists locally and on origin`);
  }
  sections.push({
    title: "Git branch & tag sync (isolated credentials)",
    commands: gitSteps,
  });

  if (!opts.skipBuild) {
    const buildCommands = targetSpecs.map((spec) => {
      const args = ["tauri", "build", "--target", spec.triple];
      if (!updaterEnabled) {
        args.push(
          "--config",
          JSON.stringify({ bundle: { createUpdaterArtifacts: false } }),
        );
      }
      return formatCommand("pnpm", args);
    });
    sections.push({
      title: `Signed macOS build (${updaterEnabled ? "updater enabled" : "no-updater"})`,
      commands: buildCommands,
    });
  } else {
    sections.push({
      title: "Signed macOS build",
      commands: ["(skipped via --skip-build; reusing existing bundle outputs)"],
    });
  }

  const expectedAssets = [];
  for (const spec of targetSpecs) {
    const names = buildReleaseAssetNames(productName, version, spec);
    expectedAssets.push(names.dmgName);
    if (updaterEnabled) {
      expectedAssets.push(names.tarName, names.sigName);
    }
  }
  if (updaterEnabled) {
    expectedAssets.push("latest.json");
  }
  sections.push({
    title: "Artifact staging & updater manifest",
    commands: expectedAssets.map((name) => `stage ${name}`),
  });

  sections.push({
    title: `GitHub Release (${opts.draft ? "Draft" : "Publish Latest"})`,
    commands: [
      `gh release create/upload ${tag} --repo ${repoInfo.slug} --clobber (${expectedAssets.length} asset(s))`,
      opts.draft
        ? `gh release edit ${tag} --repo ${repoInfo.slug} (keep Draft)`
        : `gh release edit ${tag} --repo ${repoInfo.slug} --draft=false --latest`,
    ],
  });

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
      `Local macOS release must run on macOS (current platform: ${process.platform}).`,
    );
  }

  const repoRoot = DEFAULT_REPO_ROOT;
  const metadata = readWorkspaceMetadata(repoRoot);
  const { version, tag } = validateVersions({
    packageVersion: metadata.packageVersion,
    tauriVersion: metadata.tauriVersion,
    tauriCargoVersion: metadata.tauriCargoVersion,
    coreCargoVersion: metadata.coreCargoVersion,
    tag: opts.tag,
    allowTagMismatch: opts.allowTagMismatch,
  });

  const productName = metadata.productName;
  const targetSpecs = resolveTargetSpecs(opts.targets);

  let repoInfo;
  if (opts.repo) {
    repoInfo = parseGitHubRepoFromRemote(`https://github.com/${opts.repo}.git`);
  } else {
    const originUrl = tryCapture("git", ["remote", "get-url", "origin"], {
      cwd: repoRoot,
    })?.trim();
    if (originUrl) {
      repoInfo = parseGitHubRepoFromRemote(originUrl);
    } else if (opts.plan) {
      repoInfo = parseGitHubRepoFromUpdaterEndpoint(metadata.tauriConf);
      if (!repoInfo) {
        throw new Error(
          "Unable to resolve GitHub repository from git origin or tauri.conf.json. Pass --repo <owner/repo>.",
        );
      }
      console.log(
        `ℹ️  Git origin unavailable in current environment; inferred repo ${repoInfo.slug} from tauri.conf.json (plan mode).`,
      );
    } else {
      const remoteUrl = runCommand("git", ["remote", "get-url", "origin"], {
        cwd: repoRoot,
        capture: true,
      }).trim();
      repoInfo = parseGitHubRepoFromRemote(remoteUrl);
    }
  }

  const preferredGhUser = resolvePreferredGhUser(repoInfo, opts.ghUser);

  console.log(`\n🚀 ${productName} Release Pipeline`);
  console.log(`   Repo:      ${repoInfo.slug}`);
  console.log(`   GH User:   ${preferredGhUser} (isolated token; global active gh untouched)`);
  console.log(`   Version:   ${version} (tag: ${tag})`);
  console.log(
    `   Push Main: ${opts.pushMain ? `yes (branch: ${opts.branch})` : "no"}`,
  );
  console.log(
    `   Targets:   ${targetSpecs.map((t) => `${t.triple} [${t.label}]`).join(", ")}`,
  );
  console.log(
    `   Mode:      ${opts.plan ? "PLAN DRY RUN (no build, no git/GitHub mutations)" : opts.dryRun ? "LOCAL BUILD DRY RUN (no git/GitHub mutations)" : opts.draft ? "DRAFT RELEASE" : "PUBLISH LATEST"}\n`,
  );

  // Git working tree & branch pre-flight
  const gitStatusRaw = tryCapture("git", ["status", "--porcelain"], {
    cwd: repoRoot,
  });
  if (gitStatusRaw === null) {
    if (!opts.plan) {
      runCommand("git", ["status", "--porcelain"], { cwd: repoRoot, capture: true });
    } else {
      console.log("ℹ️  Skipping git status/branch check in --plan mode (git metadata unavailable in current environment).");
    }
  } else {
    const dirty = gitStatusRaw.trim();
    if (!opts.allowDirty && dirty) {
      throw new Error(
        `Working tree has uncommitted changes. Commit/stash them first or pass --allow-dirty.\n${dirty}`,
      );
    }
    if (opts.pushMain) {
      const currentBranch = tryCapture(
        "git",
        ["rev-parse", "--abbrev-ref", "HEAD"],
        { cwd: repoRoot },
      )?.trim();
      if (opts.plan) {
        if (currentBranch && currentBranch !== opts.branch) {
          console.log(
            `⚠️  Current branch is "${currentBranch}" (real --push-main requires "${opts.branch}").`,
          );
        }
      } else {
        validateReleaseBranch({
          currentBranch,
          expectedBranch: opts.branch,
        });
        console.log(`🌿 Verified release branch: ${currentBranch}`);
      }
    }
  }

  const signing = inspectSigningConfig(opts, metadata.tauriConf, {
    strict: !opts.plan,
  });

  if (opts.plan) {
    const plan = buildReleasePlan({
      opts,
      repoInfo,
      productName,
      version,
      tag,
      targetSpecs,
      preferredGhUser,
      updaterEnabled: signing.enabled,
    });
    console.log("");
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
      "\n✅ Plan dry run complete. No builds, git pushes, or GitHub Release changes were made.",
    );
    return;
  }

  if (!opts.skipBuild) {
    ensureRustTargetsInstalled(targetSpecs, opts.installTargets);
  }

  // Fail-fast on GitHub auth before running long verification & build steps
  let ghEnv = null;
  let existingRelease = null;
  if (!opts.dryRun) {
    ghEnv = resolveGitHubEnv(repoInfo, opts.ghUser);

    const existingJson = tryCapture(
      "gh",
      [
        "release",
        "view",
        tag,
        "--repo",
        repoInfo.slug,
        "--json",
        "tagName,name,isDraft,body,url",
      ],
      { cwd: repoRoot, env: ghEnv },
    );
    if (existingJson) {
      existingRelease = JSON.parse(existingJson);
      console.log(
        `📦 Found existing GitHub Release for ${tag} (${existingRelease.isDraft ? "Draft" : "Published"}): ${existingRelease.url}`,
      );
    }
  }

  // 1. Run full verification gate BEFORE any git push / tag / release mutation
  if (!opts.skipChecks) {
    runVerificationGate({
      cwd: repoRoot,
      includeBuild: true,
      includeClippy: !opts.skipClippy,
    });
  } else {
    console.log("⏭️  --skip-checks enabled: skipping pre-flight verification gate.");
  }

  // 2. Push release branch & ensure/push release tag (isolated credentials, never switches global gh)
  if (!opts.dryRun) {
    if (opts.pushMain) {
      console.log(
        `\n⬆️  Pushing branch "${opts.branch}" to origin (account: ${preferredGhUser})...`,
      );
      runGitWithToken(["push", "origin", `${opts.branch}:${opts.branch}`], {
        cwd: repoRoot,
        ghEnv,
      });
    }

    const localTagExists = Boolean(
      tryCapture("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], {
        cwd: repoRoot,
      }),
    );
    if (!localTagExists) {
      if (!opts.createTag) {
        throw new Error(
          `Git tag "${tag}" does not exist locally. Create it first or pass --create-tag.`,
        );
      }
      console.log(`🏷️  Creating annotated git tag ${tag}...`);
      runCommand("git", ["tag", "-a", tag, "-m", `Release ${tag}`], {
        cwd: repoRoot,
      });
    } else if (opts.pushMain && !opts.allowTagMismatch) {
      const headSha = tryCapture("git", ["rev-parse", "HEAD"], {
        cwd: repoRoot,
      })?.trim();
      const tagSha = tryCapture("git", ["rev-list", "-n", "1", tag], {
        cwd: repoRoot,
      })?.trim();
      if (headSha && tagSha && headSha !== tagSha) {
        throw new Error(
          `Existing local tag "${tag}" points to ${tagSha.slice(0, 8)}, not HEAD (${headSha.slice(0, 8)}). Update the tag or pass --allow-tag-mismatch.`,
        );
      }
    }

    const remoteTag = runGitWithToken(
      ["ls-remote", "--tags", "origin", `refs/tags/${tag}`],
      { cwd: repoRoot, ghEnv, capture: true },
    ).trim();
    if (!remoteTag) {
      if (!opts.createTag) {
        throw new Error(
          `Git tag "${tag}" is not pushed to origin yet. Push it or pass --create-tag.`,
        );
      }
      console.log(`⬆️  Pushing tag ${tag} to origin...`);
      runGitWithToken(["push", "origin", tag], { cwd: repoRoot, ghEnv });
    }
  } else if (opts.pushMain) {
    console.log(
      `\n⏭️  --dry-run enabled: skipping \`git push origin ${opts.branch}\` and tag sync.`,
    );
  }

  // 3. Signed Tauri macOS build
  if (!opts.skipBuild) {
    for (const spec of targetSpecs) {
      console.log(
        `\n🔨 Building ${productName} for ${spec.triple} (${spec.label})...`,
      );
      const buildArgs = ["tauri", "build", "--target", spec.triple];
      if (!signing.enabled) {
        buildArgs.push(
          "--config",
          JSON.stringify({ bundle: { createUpdaterArtifacts: false } }),
        );
      }
      runCommand("pnpm", buildArgs, {
        cwd: repoRoot,
        env: { ...process.env, ...signing.envOverrides },
      });
    }
  } else {
    console.log("\n⏭️  --skip-build enabled: reusing existing bundle outputs.");
  }

  // 4. Stage release artifacts & generate latest.json
  const targetDirectory = getCargoTargetDirectory(repoRoot);
  const { stagingDir, uploadedFiles, updaterEntries } =
    collectAndStageArtifacts({
      targetDirectory,
      targetSpecs,
      productName,
      version,
      tag,
      updaterEnabled: signing.enabled,
    });

  const releaseTitle = opts.title || `${productName} ${tag}`;
  const releaseNotes = resolveReleaseNotes({
    opts,
    productName,
    tag,
    targetSpecs,
    existingBody: existingRelease?.body,
    repoRoot,
  });

  if (signing.enabled) {
    const manifest = buildUpdaterManifest({
      version,
      notes: releaseNotes,
      pubDate: new Date().toISOString(),
      repoSlug: repoInfo.slug,
      tag,
      artifacts: updaterEntries,
    });
    const manifestPath = path.join(stagingDir, "latest.json");
    fs.writeFileSync(
      manifestPath,
      `${JSON.stringify(manifest, null, 2)}\n`,
      "utf8",
    );
    uploadedFiles.push(manifestPath);
  }

  console.log(`\n📁 Staged release artifacts in ${stagingDir}:`);
  for (const filePath of uploadedFiles) {
    const sizeMb = (fs.statSync(filePath).size / (1024 * 1024)).toFixed(2);
    console.log(`   - ${path.basename(filePath)} (${sizeMb} MB)`);
  }

  if (opts.dryRun) {
    console.log("\n📝 Release notes preview:\n" + releaseNotes);
    console.log(
      "\n✅ Dry run complete. No git push or GitHub Release changes were made.",
    );
    return;
  }

  // 5. Create/upload & publish GitHub Release
  const notesTempPath = path.join(stagingDir, ".release-notes.md");
  fs.writeFileSync(notesTempPath, `${releaseNotes}\n`, "utf8");

  try {
    if (!existingRelease) {
      console.log(`\n📝 Creating Draft GitHub Release ${tag}...`);
      runCommand(
        "gh",
        [
          "release",
          "create",
          tag,
          "--repo",
          repoInfo.slug,
          "--draft",
          "--title",
          releaseTitle,
          "--notes-file",
          notesTempPath,
        ],
        { cwd: repoRoot, env: ghEnv },
      );
    }

    console.log(
      `\n⬆️  Uploading ${uploadedFiles.length} asset(s) to GitHub Release ${tag}...`,
    );
    runCommand(
      "gh",
      [
        "release",
        "upload",
        tag,
        ...uploadedFiles,
        "--repo",
        repoInfo.slug,
        "--clobber",
      ],
      { cwd: repoRoot, env: ghEnv },
    );

    const editArgs = [
      "release",
      "edit",
      tag,
      "--repo",
      repoInfo.slug,
      "--title",
      releaseTitle,
      "--notes-file",
      notesTempPath,
    ];
    if (!opts.draft) {
      editArgs.push("--draft=false", "--latest");
      console.log(`\n🎉 Publishing GitHub Release ${tag} as Latest...`);
    } else {
      console.log(`\n💾 Updating Draft GitHub Release ${tag}...`);
    }
    runCommand("gh", editArgs, { cwd: repoRoot, env: ghEnv });

    const finalJson = runCommand(
      "gh",
      [
        "release",
        "view",
        tag,
        "--repo",
        repoInfo.slug,
        "--json",
        "url,isDraft,assets",
      ],
      { cwd: repoRoot, env: ghEnv, capture: true },
    );
    const finalRelease = JSON.parse(finalJson);
    console.log(
      `\n✅ Release ${tag} ready (${finalRelease.isDraft ? "Draft" : "Published"}): ${finalRelease.url}`,
    );
    console.log(
      `   Assets (${finalRelease.assets.length}): ${finalRelease.assets.map((a) => a.name).join(", ")}`,
    );
  } finally {
    fs.rmSync(notesTempPath, { force: true });
  }
}

const isDirectRun =
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;

if (isDirectRun) {
  try {
    main();
  } catch (err) {
    console.error(
      `\n❌ Release failed: ${err instanceof Error ? err.message : String(err)}`,
    );
    process.exit(1);
  }
}
