#!/usr/bin/env node

import path from "node:path";
import { pathToFileURL } from "node:url";
import {
  DEFAULT_REPO_ROOT,
  buildVerificationGateSteps,
  formatCommand,
  runVerificationGate,
} from "./lib/workflow-utils.mjs";

export function parseArgs(argv) {
  const opts = {
    skipBuild: false,
    skipClippy: false,
    dryRun: false,
    help: false,
  };
  for (const arg of argv) {
    switch (arg) {
      case "-h":
      case "--help":
        opts.help = true;
        break;
      case "--skip-build":
        opts.skipBuild = true;
        break;
      case "--skip-clippy":
        opts.skipClippy = true;
        break;
      case "--dry-run":
        opts.dryRun = true;
        break;
      default:
        throw new Error(`Unknown option: ${arg}. Run with --help for usage.`);
    }
  }
  return opts;
}

function printHelp() {
  console.log(`Baton Verification Gate

Usage:
  node scripts/verify-gate.mjs [options]
  pnpm run verify [-- options]

Options:
  --skip-build    Skip \`pnpm build\`
  --skip-clippy   Skip \`cargo clippy --workspace\`
  --dry-run       Print verification commands without executing
  -h, --help      Show this help message
`);
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }

  const gateOptions = {
    cwd: DEFAULT_REPO_ROOT,
    includeBuild: !opts.skipBuild,
    includeClippy: !opts.skipClippy,
  };

  if (opts.dryRun) {
    const steps = buildVerificationGateSteps(gateOptions);
    console.log(`\n🔍 Verification Gate Plan (${steps.length} steps):`);
    for (const [i, step] of steps.entries()) {
      console.log(
        `   ${i + 1}. ${step.name}: ${formatCommand(step.cmd, step.args, step.envOverrides)}`,
      );
    }
    console.log("\n✅ Dry run complete.");
    return;
  }

  runVerificationGate(gateOptions);
  console.log("\n✅ All verification gate checks passed.");
}

const isDirectRun =
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;

if (isDirectRun) {
  try {
    main();
  } catch (err) {
    console.error(
      `\n❌ Verification gate failed: ${err instanceof Error ? err.message : String(err)}`,
    );
    process.exit(1);
  }
}
