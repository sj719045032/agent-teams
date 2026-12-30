import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);

export const DEFAULT_REPO_ROOT = path.resolve(__dirname, "../..");

export const DEFAULT_GH_OWNER = "sj719045032";

export function formatCommand(cmd, args = [], envOverrides = {}) {
  const envPrefix = Object.entries(envOverrides)
    .filter(([, value]) => value !== undefined && value !== null)
    .map(([key, value]) => `${key}=${shellQuote(String(value))}`)
    .join(" ");
  const cmdPart = [cmd, ...args.map((arg) => shellQuote(String(arg)))].join(" ");
  return envPrefix ? `${envPrefix} ${cmdPart}` : cmdPart;
}

function shellQuote(value) {
  if (/^[A-Za-z0-9_./:@%+=,-]+$/.test(value)) {
    return value;
  }
  return `'${value.replace(/'/g, "'\\''")}'`;
}

export function runCommand(
  cmd,
  args = [],
  { cwd = DEFAULT_REPO_ROOT, env = process.env, capture = false } = {},
) {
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

export function tryCapture(
  cmd,
  args = [],
  { cwd = DEFAULT_REPO_ROOT, env = process.env } = {},
) {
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

export function extractCargoPackageField(cargoTomlContent, fieldName) {
  const lines = String(cargoTomlContent || "").split(/\r?\n/);
  let inPackage = false;
  const pattern = new RegExp(`^${fieldName}\\s*=\\s*"([^"]+)"`);
  for (const line of lines) {
    const trimmed = line.trim();
    if (/^\[.+\]$/.test(trimmed)) {
      inPackage = trimmed === "[package]";
      continue;
    }
    if (inPackage) {
      const m = trimmed.match(pattern);
      if (m) return m[1];
    }
  }
  return null;
}

export function extractCargoPackageVersion(cargoTomlContent) {
  return extractCargoPackageField(cargoTomlContent, "version");
}

export function readWorkspaceMetadata(repoRoot = DEFAULT_REPO_ROOT) {
  const packageJson = JSON.parse(
    fs.readFileSync(path.join(repoRoot, "package.json"), "utf8"),
  );
  const tauriConf = JSON.parse(
    fs.readFileSync(path.join(repoRoot, "src-tauri/tauri.conf.json"), "utf8"),
  );
  const tauriCargoToml = fs.readFileSync(
    path.join(repoRoot, "src-tauri/Cargo.toml"),
    "utf8",
  );
  const coreCargoToml = fs.readFileSync(
    path.join(repoRoot, "crates/agent-teams-core/Cargo.toml"),
    "utf8",
  );

  return {
    packageJson,
    tauriConf,
    productName: tauriConf.productName || "Baton",
    identifier: tauriConf.identifier || "com.tinystone.baton",
    binaryName: extractCargoPackageField(tauriCargoToml, "name") || "agent-teams",
    packageVersion: packageJson.version,
    tauriVersion: tauriConf.version,
    tauriCargoVersion: extractCargoPackageVersion(tauriCargoToml),
    coreCargoVersion: extractCargoPackageVersion(coreCargoToml),
  };
}

export function getCargoTargetDirectory(repoRoot = DEFAULT_REPO_ROOT) {
  if (process.env.CARGO_TARGET_DIR) {
    return path.resolve(repoRoot, process.env.CARGO_TARGET_DIR);
  }
  const raw = runCommand("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: repoRoot,
    capture: true,
  });
  const parsed = JSON.parse(raw);
  return parsed.target_directory;
}

export function buildVerificationGateSteps({
  includeBuild = true,
  includeClippy = true,
} = {}) {
  const steps = [
    {
      name: "TypeScript typecheck",
      cmd: "pnpm",
      args: ["exec", "tsc", "--noEmit"],
      envOverrides: {},
    },
    {
      name: "Frontend & script unit tests",
      cmd: "pnpm",
      args: ["test"],
      envOverrides: {},
    },
    {
      name: "i18n symmetry check",
      cmd: "node",
      args: ["src/i18n/verify.ts"],
      envOverrides: {},
    },
  ];

  if (includeBuild) {
    steps.push({
      name: "Frontend production build",
      cmd: "pnpm",
      args: ["build"],
      envOverrides: {},
    });
  }

  steps.push({
    name: "Rust workspace tests (-D warnings)",
    cmd: "cargo",
    args: ["test", "--workspace"],
    envOverrides: { RUSTFLAGS: "-D warnings" },
  });

  if (includeClippy) {
    steps.push({
      name: "Rust workspace clippy",
      cmd: "cargo",
      args: ["clippy", "--workspace"],
      envOverrides: {},
    });
  }

  return steps;
}

export function runVerificationGate({
  cwd = DEFAULT_REPO_ROOT,
  includeBuild = true,
  includeClippy = true,
  runner = runCommand,
  logger = console,
} = {}) {
  const steps = buildVerificationGateSteps({ includeBuild, includeClippy });
  logger.log(`\n✅ Running pre-flight verification gate (${steps.length} steps)...`);
  for (const [index, step] of steps.entries()) {
    logger.log(
      `   [${index + 1}/${steps.length}] ${step.name}: ${formatCommand(step.cmd, step.args, step.envOverrides)}`,
    );
    runner(step.cmd, step.args, {
      cwd,
      env: { ...process.env, ...step.envOverrides },
    });
  }
  return steps;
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

export function resolvePreferredGhUser(repoInfo, explicitGhUser = "", env = process.env) {
  return (
    String(explicitGhUser || "").trim() ||
    String(env.RELEASE_GH_USER || "").trim() ||
    repoInfo?.owner ||
    DEFAULT_GH_OWNER
  );
}

export function resolveGitHubEnv(
  repoInfo,
  explicitGhUser = "",
  { captureFn = tryCapture, env = process.env, logger = console } = {},
) {
  if (env.GH_TOKEN) {
    logger.log("🔑 Using GH_TOKEN from environment (global gh account untouched).");
    return { ...env, GIT_TERMINAL_PROMPT: "0" };
  }
  if (env.GITHUB_TOKEN) {
    logger.log("🔑 Using GITHUB_TOKEN from environment (global gh account untouched).");
    return { ...env, GH_TOKEN: env.GITHUB_TOKEN, GIT_TERMINAL_PROMPT: "0" };
  }

  const preferredUser = resolvePreferredGhUser(repoInfo, explicitGhUser, env);

  if (preferredUser) {
    const token = captureFn("gh", ["auth", "token", "--user", preferredUser]);
    if (token && token.trim()) {
      logger.log(
        `🔑 Resolved GitHub token for account "${preferredUser}" (without switching active gh account).`,
      );
      return {
        ...env,
        GH_TOKEN: token.trim(),
        GIT_TERMINAL_PROMPT: "0",
      };
    }
    if (explicitGhUser) {
      throw new Error(
        `Failed to obtain gh token for specified user "${explicitGhUser}". Check \`gh auth status\`.`,
      );
    }
    logger.warn(
      `⚠️  No gh keyring token found for account "${preferredUser}"; falling back to active gh account.`,
    );
  }

  const activeToken = captureFn("gh", ["auth", "token"]);
  if (!activeToken || !activeToken.trim()) {
    throw new Error(
      "Unable to resolve GitHub token. Login via `gh auth login` or pass GH_TOKEN.",
    );
  }
  logger.log("🔑 Using active gh account token.");
  return {
    ...env,
    GH_TOKEN: activeToken.trim(),
    GIT_TERMINAL_PROMPT: "0",
  };
}

/**
 * Builds git arguments that force GitHub HTTPS auth using the ephemeral `$GH_TOKEN`
 * from child env:
 * - `-c credential.helper=` clears inherited helpers (e.g. osxkeychain / global gh)
 * - ephemeral helper emits x-access-token + $GH_TOKEN
 * - `url.https://github.com/.insteadOf` rewrites SSH remotes in-memory so `origin`
 *   still authenticates via `$GH_TOKEN` without mutating ~/.gitconfig or active gh account.
 */
export function buildGitWithTokenArgs(args = []) {
  return [
    "-c",
    "credential.helper=",
    "-c",
    'credential.helper=!f() { echo username=x-access-token; echo password="$GH_TOKEN"; }; f',
    "-c",
    "url.https://github.com/.insteadOf=git@github.com:",
    "-c",
    "url.https://github.com/.insteadOf=ssh://git@github.com/",
    ...args,
  ];
}

export function runGitWithToken(
  args,
  { cwd = DEFAULT_REPO_ROOT, ghEnv, capture = false, runner = runCommand } = {},
) {
  const fullArgs = buildGitWithTokenArgs(args);
  return runner("git", fullArgs, {
    cwd,
    env: { ...ghEnv, GIT_TERMINAL_PROMPT: "0" },
    capture,
  });
}
