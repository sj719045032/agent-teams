#!/usr/bin/env node

import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const DEFAULT_REPO_ROOT = path.resolve(__dirname, "..");

export const DEFAULT_SIGNING_KEY_PATH = path.join(
  os.homedir(),
  ".tauri",
  "agent-teams.key",
);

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

export function parseGitHubRepoFromRemote(remoteUrl) {
  const trimmed = String(remoteUrl || "").trim();
  const httpsMatch = trimmed.match(
    /^https?:\/\/(?:[^@]+@)?github\.com\/([^/]+)\/([^/]+?)(?:\.git)?\/?$/i,
  );
  if (httpsMatch) {
    return {
      owner: httpsMatch[1],
      repo: httpsMatch[2],
      slug: `${httpsMatch[1]}/${httpsMatch[2]}`,
    };
  }
  const sshMatch = trimmed.match(
    /^git@github\.com:([^/]+)\/([^/]+?)(?:\.git)?$/i,
  );
  if (sshMatch) {
    return {
      owner: sshMatch[1],
      repo: sshMatch[2],
      slug: `${sshMatch[1]}/${sshMatch[2]}`,
    };
  }
  const sshUrlMatch = trimmed.match(
    /^ssh:\/\/git@github\.com\/([^/]+)\/([^/]+?)(?:\.git)?\/?$/i,
  );
  if (sshUrlMatch) {
    return {
      owner: sshUrlMatch[1],
      repo: sshUrlMatch[2],
      slug: `${sshUrlMatch[1]}/${sshUrlMatch[2]}`,
    };
  }
  throw new Error(
    `Cannot parse GitHub owner/repo from git remote URL: "${trimmed}"`,
  );
}

export function extractCargoPackageVersion(cargoTomlContent) {
  const lines = String(cargoTomlContent || "").split(/\r?\n/);
  let inPackage = false;
  for (const line of lines) {
    const trimmed = line.trim();
    if (/^\[.+\]$/.test(trimmed)) {
      inPackage = trimmed === "[package]";
      continue;
    }
    if (inPackage) {
      const m = trimmed.match(/^version\s*=\s*"([^"]+)"/);
      if (m) return m[1];
    }
  }
  return null;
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
    title: "",
    notes: "",
    notesFile: "",
    signingKey: "",
    draft: false,
    dryRun: false,
    skipChecks: false,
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
      case "--skip-checks":
        opts.skipChecks = true;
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
  console.log(`Baton Local macOS Release Script

Usage:
  node scripts/release-local.mjs [options]
  pnpm run release:local -- [options]

Options:
  --targets <spec>        Build targets: host (default), all, aarch64-apple-darwin,
                          x86_64-apple-darwin, or comma-separated list
  --install-targets       Auto-run \`rustup target add\` for missing Rust targets
  --tag <vX.Y.Z>          Release tag (default: v<version> from tauri.conf.json)
  --create-tag            Create annotated git tag & push to origin if missing
  --repo <owner/repo>     Override GitHub repository (default: parsed from origin)
  --gh-user <username>    GitHub CLI account for token lookup without changing active gh user
                          (default: auto-matched to repo owner)
  --title <title>         Release title (default: "Baton <tag>")
  --notes <markdown>      Release notes body
  --notes-file <path>     Read release notes from file
  --signing-key <path>    Tauri updater private key path (default: ~/.tauri/agent-teams.key)
  --no-updater            Build without updater artifacts or latest.json
  --draft                 Upload assets and keep GitHub Release in draft state
  --dry-run               Build & stage artifacts + latest.json locally without touching GitHub
  --skip-checks           Skip pre-flight typecheck/test/i18n/cargo test gate
  --skip-build            Reuse existing bundles in target/<triple>/release/bundle/
  --allow-dirty           Allow running with uncommitted git changes
  --allow-tag-mismatch    Allow --tag different from v<version>
  -h, --help              Show this help message
`);
}

function runCommand(cmd, args, { cwd = DEFAULT_REPO_ROOT, env = process.env, capture = false } = {}) {
  if (capture) {
    return execFileSync(cmd, args, {
      cwd,
      env,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  }
  const res = spawnSync(cmd, args, {
    cwd,
    env,
    stdio: "inherit",
  });
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(`Command failed (${res.status}): ${cmd} ${args.join(" ")}`);
  }
  return "";
}

function tryCapture(cmd, args, { cwd = DEFAULT_REPO_ROOT, env = process.env } = {}) {
  const res = spawnSync(cmd, args, {
    cwd,
    env,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
  if (res.error || res.status !== 0) {
    return null;
  }
  return res.stdout;
}

function resolveGitHubEnv(repoInfo, explicitGhUser) {
  if (process.env.GH_TOKEN) {
    console.log("🔑 Using GH_TOKEN from environment (global gh account untouched).");
    return { ...process.env };
  }
  if (process.env.GITHUB_TOKEN) {
    console.log("🔑 Using GITHUB_TOKEN from environment (global gh account untouched).");
    return { ...process.env, GH_TOKEN: process.env.GITHUB_TOKEN };
  }

  const preferredUser =
    explicitGhUser || process.env.RELEASE_GH_USER || repoInfo.owner;

  if (preferredUser) {
    const token = tryCapture("gh", ["auth", "token", "--user", preferredUser]);
    if (token && token.trim()) {
      console.log(
        `🔑 Resolved GitHub token for account "${preferredUser}" (without switching active gh account).`,
      );
      return { ...process.env, GH_TOKEN: token.trim() };
    }
    if (explicitGhUser) {
      throw new Error(
        `Failed to obtain gh token for specified user "${explicitGhUser}". Check \`gh auth status\`.`,
      );
    }
    console.warn(
      `⚠️  No gh keyring token found for repo owner "${preferredUser}"; falling back to active gh account.`,
    );
  }

  const activeToken = tryCapture("gh", ["auth", "token"]);
  if (!activeToken || !activeToken.trim()) {
    throw new Error(
      "Unable to resolve GitHub token. Login via `gh auth login` or pass GH_TOKEN.",
    );
  }
  console.log("🔑 Using active gh account token.");
  return { ...process.env, GH_TOKEN: activeToken.trim() };
}

function runGitWithToken(args, { cwd = DEFAULT_REPO_ROOT, ghEnv, capture = false } = {}) {
  const fullArgs = [
    "-c",
    'credential.helper=!f() { echo username=x-access-token; echo password="$GH_TOKEN"; }; f',
    ...args,
  ];
  return runCommand("git", fullArgs, { cwd, env: ghEnv, capture });
}

function resolveSigningConfig(opts, tauriConf) {
  if (opts.noUpdater) {
    console.log("ℹ️  --no-updater enabled: skipping updater signature & latest.json.");
    return { enabled: false, envOverrides: {} };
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
    };
  }

  const candidatePath =
    opts.signingKey ||
    process.env.TAURI_SIGNING_PRIVATE_KEY_PATH ||
    DEFAULT_SIGNING_KEY_PATH;

  if (!fs.existsSync(candidatePath)) {
    throw new Error(
      `Tauri updater signing key not found at "${candidatePath}".\n` +
        `Provide --signing-key <path>, set TAURI_SIGNING_PRIVATE_KEY, or pass --no-updater to build without auto-update manifests.`,
    );
  }

  const keyContent = fs.readFileSync(candidatePath, "utf8").trim();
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
    console.log(`🔐 Verified signing keypair (${candidatePath}) matches tauri.conf.json pubkey.`);
  } else {
    console.log(`🔐 Using signing key file: ${candidatePath}`);
  }

  return {
    enabled: true,
    envOverrides: {
      TAURI_SIGNING_PRIVATE_KEY: keyContent,
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password,
    },
  };
}

function getCargoTargetDirectory(repoRoot) {
  const raw = runCommand("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: repoRoot,
    capture: true,
  });
  const parsed = JSON.parse(raw);
  return parsed.target_directory;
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

function resolveReleaseNotes({ opts, productName, tag, targetSpecs, existingBody, repoRoot }) {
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
  const targetRef = tryCapture("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], {
    cwd: repoRoot,
  })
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
    throw new Error(`Expected output directory does not exist for ${description}: ${dir}`);
  }
  const matches = fs
    .readdirSync(dir)
    .filter((name) => matcher(name))
    .map((name) => path.join(dir, name));
  if (matches.length === 0) {
    throw new Error(`Could not find ${description} in ${dir}`);
  }
  if (matches.length > 1) {
    throw new Error(`Found multiple candidates for ${description} in ${dir}: ${matches.join(", ")}`);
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
  const packageJson = JSON.parse(
    fs.readFileSync(path.join(repoRoot, "package.json"), "utf8"),
  );
  const tauriConf = JSON.parse(
    fs.readFileSync(path.join(repoRoot, "src-tauri/tauri.conf.json"), "utf8"),
  );
  const tauriCargoVersion = extractCargoPackageVersion(
    fs.readFileSync(path.join(repoRoot, "src-tauri/Cargo.toml"), "utf8"),
  );
  const coreCargoVersion = extractCargoPackageVersion(
    fs.readFileSync(
      path.join(repoRoot, "crates/agent-teams-core/Cargo.toml"),
      "utf8",
    ),
  );

  const { version, tag } = validateVersions({
    packageVersion: packageJson.version,
    tauriVersion: tauriConf.version,
    tauriCargoVersion,
    coreCargoVersion,
    tag: opts.tag,
    allowTagMismatch: opts.allowTagMismatch,
  });

  const productName = tauriConf.productName || "Baton";
  const targetSpecs = resolveTargetSpecs(opts.targets);

  const remoteUrl = opts.repo
    ? `https://github.com/${opts.repo}.git`
    : runCommand("git", ["remote", "get-url", "origin"], {
        cwd: repoRoot,
        capture: true,
      }).trim();
  const repoInfo = parseGitHubRepoFromRemote(remoteUrl);

  console.log(`\n🚀 Baton Local Release`);
  console.log(`   Repo:    ${repoInfo.slug}`);
  console.log(`   Version: ${version} (tag: ${tag})`);
  console.log(
    `   Targets: ${targetSpecs.map((t) => `${t.triple} [${t.label}]`).join(", ")}`,
  );
  console.log(`   Mode:    ${opts.dryRun ? "DRY RUN (no GitHub changes)" : opts.draft ? "DRAFT" : "PUBLISH LATEST"}\n`);

  if (!opts.allowDirty) {
    const dirty = runCommand("git", ["status", "--porcelain"], {
      cwd: repoRoot,
      capture: true,
    }).trim();
    if (dirty) {
      throw new Error(
        `Working tree has uncommitted changes. Commit/stash them first or pass --allow-dirty.\n${dirty}`,
      );
    }
  }

  const signing = resolveSigningConfig(opts, tauriConf);

  if (!opts.skipBuild) {
    ensureRustTargetsInstalled(targetSpecs, opts.installTargets);
  }

  let ghEnv = null;
  let existingRelease = null;
  if (!opts.dryRun) {
    ghEnv = resolveGitHubEnv(repoInfo, opts.ghUser);

    // Ensure git tag exists locally and on origin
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

  if (!opts.skipChecks) {
    console.log("\n✅ Running pre-flight verification gate...");
    runCommand("pnpm", ["exec", "tsc", "--noEmit"], { cwd: repoRoot });
    runCommand("pnpm", ["test"], { cwd: repoRoot });
    runCommand("node", ["src/i18n/verify.ts"], { cwd: repoRoot });
    runCommand("cargo", ["test", "--workspace"], {
      cwd: repoRoot,
      env: { ...process.env, RUSTFLAGS: "-D warnings" },
    });
  }

  if (!opts.skipBuild) {
    for (const spec of targetSpecs) {
      console.log(`\n🔨 Building ${productName} for ${spec.triple} (${spec.label})...`);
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
    fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
    uploadedFiles.push(manifestPath);
  }

  console.log(`\n📁 Staged release artifacts in ${stagingDir}:`);
  for (const filePath of uploadedFiles) {
    const sizeMb = (fs.statSync(filePath).size / (1024 * 1024)).toFixed(2);
    console.log(`   - ${path.basename(filePath)} (${sizeMb} MB)`);
  }

  if (opts.dryRun) {
    console.log("\n📝 Release notes preview:\n" + releaseNotes);
    console.log("\n✅ Dry run complete. No GitHub Release changes were made.");
    return;
  }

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

    console.log(`\n⬆️  Uploading ${uploadedFiles.length} asset(s) to GitHub Release ${tag}...`);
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
    console.log(`\n✅ Release ${tag} ready (${finalRelease.isDraft ? "Draft" : "Published"}): ${finalRelease.url}`);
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
    console.error(`\n❌ Release failed: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  }
}
