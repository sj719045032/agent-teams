//! Worktree shared dependency hydration (`node_modules`), per-project isolated build cache
//! environment resolution (`CARGO_TARGET_DIR`, etc.), safe symlink pre-cleanup, and orphan
//! build-cache garbage collection.
//!
//! # Security & Isolation Invariants
//! 1. **Never mutate the main repository**:
//!    - Shared Rust build caches live under `<caches_root>/<project_key>/cargo-target`
//!      (strictly outside `project_path`), preventing lock contention with user IDE builds
//!      and upholding the main-repository write lock (`AGENTS.md §1.5`).
//!    - `node_modules` hydration prefers filesystem Copy-on-Write clones (`cp -cRP` on macOS APFS,
//!      `cp --reflink=always -a` on Linux) staged atomically so concurrent worktrees writing to
//!      `node_modules/.vite` or running `pnpm add` remain 100% isolated from the main repository;
//!      falls back to directory symlinks only when CoW is unsupported.
//! 2. **Zero Git status / VerificationReceipt pollution**:
//!    - Every candidate `node_modules` path MUST pass `git check-ignore -q` inside the worktree
//!      before linking/cloning, ensuring `is_dirty()`, `get_diff()`, `compute_worktree_tree_hash()`,
//!      and `merge_worktree()` stay completely clean.
//! 3. **Lockfile & manifest consistency**:
//!    - Skips `node_modules` sharing whenever lockfiles (`pnpm-lock.yaml`, `package-lock.json`,
//!      `yarn.lock`, `bun.lock`, `bun.lockb`, `npm-shrinkwrap.json`) or `package.json` dependency
//!      sections diverge between main repo and worktree.
//! 4. **Safe cleanup**:
//!    - Before `git worktree remove`, unlinks only symlinked `node_modules` entries targeting
//!      the main repository without ever deleting symlink targets.
//!    - `direct`-mode tasks (`workdir == project_path`) are strict no-ops.

use super::naming::slugify;
use super::worktree::normalize_workdir_key;
use super::{git_cmd, is_git_repo};
use crate::guardrails::normalize_lexical;
use crate::logging;
use crate::models::{data_dir, legacy_data_dir};
use crate::worker::permission::resolve_path_best_effort;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Maximum directory depth when scanning for nested `node_modules` packages (root=0, e.g. `packages/ui`=2).
const MAX_NODE_PACKAGE_SCAN_DEPTH: usize = 2;
/// Upper bound on candidate `node_modules` entries hydrated per worktree.
const MAX_NODE_PACKAGE_CANDIDATES: usize = 32;
/// Wall-clock timeout for a single CoW clone operation before cleanly falling back to symlink.
const COW_CLONE_TIMEOUT: Duration = Duration::from_secs(20);
/// Staging subdirectory name inside `caches_root` for atomic CoW clones.
const STAGING_DIR_NAME: &str = ".staging";
/// Minimum age (seconds) before stale `.staging` remnants are removed during GC.
const STAGING_MIN_AGE_SECS: u64 = 3600;

/// Known JavaScript/TypeScript lockfile filenames checked for byte-for-byte consistency.
const JS_LOCKFILES: &[&str] = &[
    "pnpm-lock.yaml",
    "package-lock.json",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "npm-shrinkwrap.json",
];

/// Directory names skipped during shallow package / Cargo manifest discovery.
const SKIPPED_SCAN_DIRS: &[&str] = &[
    ".git",
    ".baton",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".turbo",
    ".cache",
    ".venv",
    "venv",
    "vendor",
    "Pods",
    "DerivedData",
    "__pycache__",
];

/// Strategy used to hydrate a shared dependency directory into a worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DepLinkStrategy {
    /// Filesystem Copy-on-Write clone (APFS `cp -cRP` / Linux `cp --reflink=always -a`).
    CowClone,
    /// Directory symlink pointing to the main repository's dependency directory.
    Symlink,
}

/// Record of a hydrated dependency directory in a worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedDepLink {
    pub relative_path: String,
    pub strategy: DepLinkStrategy,
    pub source_path: PathBuf,
    pub target_path: PathBuf,
}

/// Record of a candidate dependency directory skipped during hydration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedDepLink {
    pub relative_path: String,
    pub reason: String,
}

/// Summary produced when preparing shared dependencies and build caches for a worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeCacheReport {
    pub linked_deps: Vec<SharedDepLink>,
    pub skipped_deps: Vec<SkippedDepLink>,
    pub cargo_target_dir: Option<PathBuf>,
    pub injected_env: BTreeMap<String, String>,
}

/// Reason an entry inside `caches_root` was preserved during orphan build-cache GC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BuildCacheSkipReason {
    ActiveProject,
    TooRecent { age_secs: u64 },
    NotADirectory,
    SymlinkRefused,
    OutsideRoot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedBuildCache {
    pub path: PathBuf,
    pub reason: BuildCacheSkipReason,
}

/// Report returned by [`scan_and_gc_orphan_build_caches`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildCacheGcReport {
    pub caches_root: PathBuf,
    pub dry_run: bool,
    pub min_age_secs: u64,
    pub scanned_count: usize,
    pub eligible_orphans: Vec<PathBuf>,
    pub removed_paths: Vec<PathBuf>,
    pub skipped: Vec<SkippedBuildCache>,
    pub estimated_reclaimable_bytes: u64,
    pub reclaimed_bytes: u64,
    pub errors: Vec<String>,
}

/// Returns the default global build-cache root (`~/.baton/caches`).
pub fn default_caches_root() -> PathBuf {
    data_dir().join("caches")
}

/// Derives the sibling `caches` root corresponding to a `worktrees_root`:
/// - `<dir>/worktrees` -> `<dir>/caches`
/// - `<dir>/data.worktrees` (isolated test DB) -> `<dir>/data.caches`
pub fn caches_root_for_worktrees_root(worktrees_root: &Path) -> PathBuf {
    if worktrees_root.file_name().and_then(|n| n.to_str()) == Some("worktrees") {
        return worktrees_root
            .parent()
            .unwrap_or(worktrees_root)
            .join("caches");
    }
    if worktrees_root.extension().and_then(|e| e.to_str()) == Some("worktrees") {
        return worktrees_root.with_extension("caches");
    }
    worktrees_root
        .parent()
        .unwrap_or(worktrees_root)
        .join("caches")
}

/// Returns `true` only when `workdir` is a distinct isolated directory from `project_path`.
/// `direct`-mode tasks (`workdir == project_path`) always return `false`.
pub fn is_isolated_worktree_dir(project_path: &Path, workdir: &Path) -> bool {
    let proj_key = normalize_workdir_key(&project_path.to_string_lossy());
    let wt_key = normalize_workdir_key(&workdir.to_string_lossy());
    !proj_key.is_empty() && !wt_key.is_empty() && proj_key != wt_key
}

/// Computes a deterministic, collision-resistant ASCII cache key for `project_path`
/// (`<slug>-<12-hex-fnv1a64>`).
pub fn project_cache_key(project_path: &Path) -> String {
    let norm = normalize_workdir_key(&project_path.to_string_lossy());
    let base_name = Path::new(&norm)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("project");
    let slug = slugify(base_name, 24);
    let hash = fnv1a_64(norm.as_bytes());
    format!("{}-{:012x}", slug, hash & 0xFFFF_FFFF_FFFF)
}

/// Returns the isolated per-project cache root directory (`<caches_root>/<project_key>`).
pub fn project_cache_dir(caches_root: &Path, project_path: &Path) -> PathBuf {
    caches_root.join(project_cache_key(project_path))
}

/// Returns the per-project shared Cargo target directory (`<caches_root>/<project_key>/cargo-target`).
pub fn project_cargo_target_dir(caches_root: &Path, project_path: &Path) -> PathBuf {
    project_cache_dir(caches_root, project_path).join("cargo-target")
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Detects whether the repository at `workdir` (or `project_path`) contains a Rust/Cargo workspace
/// or crate at root or shallow top-level subdirectories (e.g. `src-tauri/Cargo.toml`).
pub fn detect_rust_cargo_project(project_path: &Path, workdir: &Path) -> bool {
    for root in [workdir, project_path] {
        if !root.is_dir() {
            continue;
        }
        if root.join("Cargo.toml").is_file() {
            return true;
        }
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with('.') || SKIPPED_SCAN_DIRS.contains(&name_str.as_ref()) {
                    continue;
                }
                let path = entry.path();
                if let Ok(meta) = fs::symlink_metadata(&path) {
                    if !meta.file_type().is_symlink()
                        && meta.is_dir()
                        && path.join("Cargo.toml").is_file()
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn has_non_empty_env_var(key: &str, existing_env: Option<&BTreeMap<String, String>>) -> bool {
    if std::env::var(key)
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        return true;
    }
    existing_env
        .and_then(|map| map.get(key))
        .is_some_and(|v| !v.trim().is_empty())
}

/// Builds deterministic build-cache environment variables for an isolated worktree:
/// - Returns an empty map for `direct` tasks (`workdir == project_path`).
/// - Always exposes `REPO_ROOT` and `BATON_WORKTREE_CACHE_DIR` (when not already set).
/// - For Rust/Cargo projects, injects `CARGO_TARGET_DIR` pointing to the per-project shared
///   target directory strictly outside `project_path`, honoring any user-configured
///   `CARGO_TARGET_DIR` override.
pub fn build_worktree_build_env(
    project_path: &Path,
    workdir: &Path,
    caches_root: &Path,
    existing_env: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    build_worktree_build_env_inner(project_path, workdir, caches_root, existing_env, false)
}

fn build_worktree_build_env_inner(
    project_path: &Path,
    workdir: &Path,
    caches_root: &Path,
    existing_env: Option<&BTreeMap<String, String>>,
    ignore_process_cargo_env: bool,
) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    if !is_isolated_worktree_dir(project_path, workdir) {
        return env;
    }

    let proj_canon = resolve_path_best_effort(project_path);
    let cache_dir = project_cache_dir(caches_root, project_path);

    if !has_non_empty_env_var("REPO_ROOT", existing_env) {
        env.insert(
            "REPO_ROOT".to_string(),
            project_path.to_string_lossy().to_string(),
        );
    }
    env.insert(
        "BATON_WORKTREE_CACHE_DIR".to_string(),
        cache_dir.to_string_lossy().to_string(),
    );

    if detect_rust_cargo_project(project_path, workdir) {
        let cargo_already_set = if ignore_process_cargo_env {
            existing_env
                .and_then(|map| map.get("CARGO_TARGET_DIR"))
                .is_some_and(|v| !v.trim().is_empty())
        } else {
            has_non_empty_env_var("CARGO_TARGET_DIR", existing_env)
        };
        if !cargo_already_set {
            let cargo_target = project_cargo_target_dir(caches_root, project_path);
            let target_resolved = resolve_path_best_effort(&cargo_target);
            // Security invariant: never point CARGO_TARGET_DIR inside the main repository
            // (resolving symlinks and `/var` -> `/private/var` aliases consistently on both sides).
            let inside_main_repo =
                target_resolved == proj_canon || target_resolved.starts_with(&proj_canon);
            if !inside_main_repo {
                if let Err(e) = fs::create_dir_all(&cargo_target) {
                    logging::warn(
                        "worktree-cache",
                        &format!(
                            "创建共享 Cargo 编译缓存目录 {} 失败: {}",
                            cargo_target.display(),
                            e
                        ),
                    );
                } else {
                    env.insert(
                        "CARGO_TARGET_DIR".to_string(),
                        cargo_target.to_string_lossy().to_string(),
                    );
                }
            }
        }
    }

    env
}

/// Hydrates shared dependencies (`node_modules`) and prepares per-project build cache directories
/// for a newly materialized or repaired isolated Git worktree.
///
/// Best-effort & Fail-Closed:
/// - Never fails worktree creation if a dependency cannot be shared; records skipped entries clearly.
/// - Never mutates `project_path` and never links non-gitignored paths.
/// - Respects cooperative `cancel_flag` during CoW cloning.
pub fn prepare_worktree_shared_caches(
    project_path: &str,
    workdir: &str,
    caches_root: &Path,
    cancel_flag: Option<&AtomicBool>,
) -> WorktreeCacheReport {
    let proj = Path::new(project_path);
    let wt = Path::new(workdir);
    let mut report = WorktreeCacheReport::default();

    if !is_isolated_worktree_dir(proj, wt) || !proj.is_dir() || !wt.is_dir() {
        return report;
    }

    if is_cancelled(cancel_flag) {
        return report;
    }

    // 1. Hydrate gitignored `node_modules` directories whose lockfiles match main repo.
    hydrate_node_modules_for_worktree(proj, wt, caches_root, cancel_flag, &mut report);

    if is_cancelled(cancel_flag) {
        return report;
    }

    // 2. Prepare shared Rust/Cargo target directory and build cache environment.
    let resolved_shell = crate::shell_env::resolved_shell_env();
    let injected_env =
        build_worktree_build_env(proj, wt, caches_root, Some(&resolved_shell.extra_env));
    if let Some(target_dir) = injected_env.get("CARGO_TARGET_DIR") {
        report.cargo_target_dir = Some(PathBuf::from(target_dir));
    }
    report.injected_env = injected_env;

    if !report.linked_deps.is_empty() || report.cargo_target_dir.is_some() {
        let linked_count = report.linked_deps.len().to_string();
        let skipped_count = report.skipped_deps.len().to_string();
        let cargo_target_str = report
            .cargo_target_dir
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        logging::info_fields(
            "worktree-cache",
            "worktree_cache_prepared",
            &[
                ("workdir", workdir),
                ("linked_deps", &linked_count),
                ("skipped_deps", &skipped_count),
                ("cargo_target_dir", &cargo_target_str),
            ],
        );
    }

    report
}

fn is_cancelled(cancel_flag: Option<&AtomicBool>) -> bool {
    cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst))
}

fn hydrate_node_modules_for_worktree(
    project_path: &Path,
    workdir: &Path,
    caches_root: &Path,
    cancel_flag: Option<&AtomicBool>,
    report: &mut WorktreeCacheReport,
) {
    let Ok(project_canon) = fs::canonicalize(project_path) else {
        return;
    };
    let Ok(workdir_canon) = fs::canonicalize(workdir) else {
        return;
    };
    if project_canon == workdir_canon {
        return;
    }

    let candidates = discover_node_modules_candidates(project_path, workdir);
    if candidates.is_empty() {
        return;
    }

    let workdir_str = workdir.to_string_lossy().to_string();
    let workdir_is_git = is_git_repo(&workdir_str);

    for pkg_rel in candidates {
        if is_cancelled(cancel_flag) {
            break;
        }
        let rel_nm = if pkg_rel.as_os_str().is_empty() {
            PathBuf::from("node_modules")
        } else {
            pkg_rel.join("node_modules")
        };
        let rel_nm_str = rel_nm.to_string_lossy().replace('\\', "/");
        let src_nm = project_path.join(&rel_nm);
        let dst_nm = workdir.join(&rel_nm);

        // Gate 1: Verify source resolves strictly inside canonical `project_path`.
        let Ok(src_canon) = fs::canonicalize(&src_nm) else {
            report.skipped_deps.push(SkippedDepLink {
                relative_path: rel_nm_str,
                reason: "主仓库 node_modules 路径无法解析".to_string(),
            });
            continue;
        };
        if !src_canon.is_dir() || !src_canon.starts_with(&project_canon) {
            report.skipped_deps.push(SkippedDepLink {
                relative_path: rel_nm_str,
                reason: "主仓库 node_modules 指向主仓库外部目录，按安全底线已跳过".to_string(),
            });
            continue;
        }

        // Gate 2: Never clobber an existing `node_modules` in the worktree (idempotent if already linked).
        if let Ok(dst_meta) = fs::symlink_metadata(&dst_nm) {
            if dst_meta.file_type().is_symlink() {
                if let Ok(existing_canon) = fs::canonicalize(&dst_nm) {
                    if existing_canon == src_canon {
                        report.linked_deps.push(SharedDepLink {
                            relative_path: rel_nm_str,
                            strategy: DepLinkStrategy::Symlink,
                            source_path: src_canon,
                            target_path: dst_nm,
                        });
                        continue;
                    }
                }
            }
            report.skipped_deps.push(SkippedDepLink {
                relative_path: rel_nm_str,
                reason: "目标工作区已存在 node_modules".to_string(),
            });
            continue;
        }

        // Gate 3: Fail-Closed gitignore check so worktree status & tree-hash stay 100% clean.
        // Note: Git treats `node_modules/` (trailing slash) as directory-only, which ignores a
        // CoW-cloned directory cleanly (`check-ignore node_modules/` == 0) but does NOT ignore a
        // symlink (`check-ignore node_modules` == 1, showing `?? node_modules` in git status!).
        let rel_nm_dir = format!("{}/", rel_nm_str.trim_end_matches('/'));
        let dir_ignored = workdir_is_git && is_path_git_ignored(&workdir_str, &rel_nm_dir);
        let symlink_ignored = workdir_is_git && is_path_git_ignored(&workdir_str, &rel_nm_str);
        if !dir_ignored && !symlink_ignored {
            report.skipped_deps.push(SkippedDepLink {
                relative_path: rel_nm_str,
                reason: "未在 .gitignore 中忽略，为避免污染 Git 状态已跳过".to_string(),
            });
            continue;
        }

        // Gate 4: Lockfile & package.json dependency consistency check.
        if let Err(reason) = verify_js_dependencies_match(project_path, workdir, &pkg_rel) {
            report.skipped_deps.push(SkippedDepLink {
                relative_path: rel_nm_str,
                reason,
            });
            continue;
        }

        // Gate 5: Materialize via CoW clone (primary, requires `dir_ignored`) or Symlink
        // (fallback when CoW unavailable, strictly requires `symlink_ignored` AND non-monorepo
        // workspace so relative `workspace:*` links never resolve into the main repository).
        let is_workspace_monorepo = is_js_workspace_monorepo(project_path, workdir, &pkg_rel);
        match materialize_shared_dir(
            &src_canon,
            &dst_nm,
            caches_root,
            dir_ignored,
            symlink_ignored,
            is_workspace_monorepo,
            cancel_flag,
        ) {
            Ok(Some(strategy)) => {
                report.linked_deps.push(SharedDepLink {
                    relative_path: rel_nm_str,
                    strategy,
                    source_path: src_canon,
                    target_path: dst_nm,
                });
            }
            Ok(None) => {
                // Cancelled mid-operation.
                break;
            }
            Err(reason) => {
                report.skipped_deps.push(SkippedDepLink {
                    relative_path: rel_nm_str,
                    reason,
                });
            }
        }
    }
}

/// Discovers package relative directories (depth 0..=2) where BOTH `<workdir>/<rel>/package.json`
/// and `<project_path>/<rel>/node_modules` exist.
fn discover_node_modules_candidates(project_path: &Path, workdir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(PathBuf::new(), 0)];

    while let Some((rel, depth)) = stack.pop() {
        if found.len() >= MAX_NODE_PACKAGE_CANDIDATES {
            break;
        }
        let wt_dir = if rel.as_os_str().is_empty() {
            workdir.to_path_buf()
        } else {
            workdir.join(&rel)
        };
        let proj_dir = if rel.as_os_str().is_empty() {
            project_path.to_path_buf()
        } else {
            project_path.join(&rel)
        };

        if wt_dir.join("package.json").is_file()
            && fs::metadata(proj_dir.join("node_modules"))
                .map(|m| m.is_dir())
                .unwrap_or(false)
        {
            found.push(rel.clone());
        }

        if depth >= MAX_NODE_PACKAGE_SCAN_DEPTH {
            continue;
        }

        let Ok(entries) = fs::read_dir(&wt_dir) else {
            continue;
        };
        let mut child_dirs: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with('.') || SKIPPED_SCAN_DIRS.contains(&name_str.as_ref()) {
                continue;
            }
            let path = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&path) {
                if !meta.file_type().is_symlink() && meta.is_dir() {
                    let child_rel = if rel.as_os_str().is_empty() {
                        PathBuf::from(&name)
                    } else {
                        rel.join(&name)
                    };
                    if project_path.join(&child_rel).is_dir() {
                        child_dirs.push(child_rel);
                    }
                }
            }
        }
        child_dirs.sort();
        for child_rel in child_dirs.into_iter().rev() {
            stack.push((child_rel, depth + 1));
        }
    }

    found
}

fn is_path_git_ignored(workdir_str: &str, rel_path: &str) -> bool {
    git_cmd(workdir_str, &["check-ignore", "-q", "--", rel_path])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Verifies that lockfiles and `package.json` dependency sections match between `project_path`
/// and `workdir` for `pkg_rel` (falling back to root lockfiles for workspace subpackages).
fn verify_js_dependencies_match(
    project_path: &Path,
    workdir: &Path,
    pkg_rel: &Path,
) -> std::result::Result<(), String> {
    let proj_pkg = if pkg_rel.as_os_str().is_empty() {
        project_path.to_path_buf()
    } else {
        project_path.join(pkg_rel)
    };
    let wt_pkg = if pkg_rel.as_os_str().is_empty() {
        workdir.to_path_buf()
    } else {
        workdir.join(pkg_rel)
    };

    // 1. Check local lockfiles inside `pkg_rel`.
    let mut compared_lockfile = false;
    for lock in JS_LOCKFILES {
        let p_lock = proj_pkg.join(lock);
        let w_lock = wt_pkg.join(lock);
        let p_exists = p_lock.is_file();
        let w_exists = w_lock.is_file();
        if p_exists || w_exists {
            if p_exists != w_exists || !files_equal_bytes(&p_lock, &w_lock) {
                return Err(format!("依赖锁文件 {} 与主仓库不一致，已跳过共享复用", lock));
            }
            compared_lockfile = true;
        }
    }

    // 2. For workspace subpackages without their own lockfile, also verify root lockfiles.
    if !compared_lockfile && !pkg_rel.as_os_str().is_empty() {
        for lock in JS_LOCKFILES {
            let p_lock = project_path.join(lock);
            let w_lock = workdir.join(lock);
            let p_exists = p_lock.is_file();
            let w_exists = w_lock.is_file();
            if (p_exists || w_exists)
                && (p_exists != w_exists || !files_equal_bytes(&p_lock, &w_lock))
            {
                return Err(format!(
                    "根仓库依赖锁文件 {} 与主仓库不一致，已跳过共享复用",
                    lock
                ));
            }
        }
    }

    // 3. Compare `package.json` dependency sections (so edits to scripts/metadata never break
    //    cache sharing, while dependency/override edits always trigger safe skip).
    let p_manifest = proj_pkg.join("package.json");
    let w_manifest = wt_pkg.join("package.json");
    if !package_json_deps_equal(&p_manifest, &w_manifest) {
        return Err("package.json 依赖声明与主仓库不一致，已跳过共享复用".to_string());
    }

    Ok(())
}

fn files_equal_bytes(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) else {
        return false;
    };
    if ma.len() != mb.len() {
        return false;
    }
    let (Ok(ba), Ok(bb)) = (fs::read(a), fs::read(b)) else {
        return false;
    };
    ba == bb
}

fn package_json_deps_equal(a: &Path, b: &Path) -> bool {
    let (Ok(sa), Ok(sb)) = (fs::read_to_string(a), fs::read_to_string(b)) else {
        return false;
    };
    if sa == sb {
        return true;
    }
    let (Ok(va), Ok(vb)) = (
        serde_json::from_str::<Value>(&sa),
        serde_json::from_str::<Value>(&sb),
    ) else {
        return false;
    };
    const DEP_KEYS: &[&str] = &[
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
        "overrides",
        "resolutions",
        "pnpm",
        "workspaces",
    ];
    DEP_KEYS.iter().all(|k| va.get(*k) == vb.get(*k))
}

/// Detects whether this package belongs to a JS/TS workspace monorepo (nested subpackage,
/// `package.json` with non-empty `workspaces`, `pnpm-workspace.yaml` with `packages:`, or
/// `lerna.json` / `rush.json`). In workspace monorepos, a directory symlink to `<main_repo>/node_modules`
/// causes relative `workspace:*` symlinks to resolve against `<main_repo>` instead of `<worktree>`,
/// so symlink fallback MUST fail-closed (CoW clone remains fully safe because `-P` preserves
/// relative symlinks inside `<worktree>`).
fn is_js_workspace_monorepo(project_path: &Path, workdir: &Path, pkg_rel: &Path) -> bool {
    if !pkg_rel.as_os_str().is_empty() {
        return true;
    }
    for root in [workdir, project_path] {
        if root.join("lerna.json").is_file() || root.join("rush.json").is_file() {
            return true;
        }
        let pnpm_ws = root.join("pnpm-workspace.yaml");
        if pnpm_ws.is_file() {
            if let Ok(content) = fs::read_to_string(&pnpm_ws) {
                if content.lines().any(|line| {
                    let trimmed = line.trim_start();
                    !trimmed.starts_with('#') && trimmed.starts_with("packages:")
                }) {
                    return true;
                }
            }
        }
        let pkg_json = root.join("package.json");
        if pkg_json.is_file() {
            if let Ok(content) = fs::read_to_string(&pkg_json) {
                if let Ok(val) = serde_json::from_str::<Value>(&content) {
                    if let Some(ws) = val.get("workspaces") {
                        let non_empty = match ws {
                            Value::Array(arr) => !arr.is_empty(),
                            Value::Object(obj) => !obj.is_empty(),
                            Value::String(s) => !s.trim().is_empty(),
                            _ => false,
                        };
                        if non_empty {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Attempts atomic CoW directory clone first (when `allow_cow_clone` is true), falling back
/// to a directory symlink ONLY when `allow_symlink` is true AND `!is_workspace_monorepo`
/// (so trailing-slash `.gitignore` rules like `node_modules/` and monorepo `workspace:*` links
/// are never compromised). Returns `Ok(None)` if aborted via `cancel_flag`.
fn materialize_shared_dir(
    src_canon: &Path,
    dst: &Path,
    caches_root: &Path,
    allow_cow_clone: bool,
    allow_symlink: bool,
    is_workspace_monorepo: bool,
    cancel_flag: Option<&AtomicBool>,
) -> std::result::Result<Option<DepLinkStrategy>, String> {
    if is_cancelled(cancel_flag) {
        return Ok(None);
    }

    let mut cow_failure_reason: Option<String> = None;
    if allow_cow_clone {
        match try_cow_clone_dir(src_canon, dst, caches_root, cancel_flag) {
            CowCloneOutcome::Cloned => return Ok(Some(DepLinkStrategy::CowClone)),
            CowCloneOutcome::Cancelled => return Ok(None),
            CowCloneOutcome::UnsupportedOrFailed(reason) => {
                cow_failure_reason = Some(reason);
            }
        }
    }

    if is_cancelled(cancel_flag) {
        return Ok(None);
    }

    if is_workspace_monorepo {
        let detail = cow_failure_reason.unwrap_or_else(|| "CoW 克隆未启用".to_string());
        return Err(format!(
            "CoW 克隆不可用（{}），Monorepo/Workspace 场景禁止降级为符号链接以避免工作区包解析指向主仓库",
            detail
        ));
    }

    if !allow_symlink {
        let detail = cow_failure_reason.unwrap_or_else(|| "CoW 克隆未启用".to_string());
        return Err(format!(
            "CoW 克隆不可用（{}），且 .gitignore 仅忽略目录形式（trailing slash），为避免符号链接污染 Git 状态已跳过",
            detail
        ));
    }

    if let Some(reason) = cow_failure_reason {
        logging::info(
            "worktree-cache",
            &format!(
                "CoW 克隆 {} 不可用或失败（{}），降级为符号链接",
                dst.display(),
                reason
            ),
        );
    }

    create_dir_symlink(src_canon, dst)
        .map(|()| Some(DepLinkStrategy::Symlink))
        .map_err(|e| format!("创建依赖符号链接失败: {}", e))
}

enum CowCloneOutcome {
    Cloned,
    Cancelled,
    UnsupportedOrFailed(String),
}

#[cfg(unix)]
fn verify_same_unix_device(paths: &[&Path]) -> std::result::Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let mut expected_dev: Option<u64> = None;
    for path in paths {
        let dev = fs::metadata(path)
            .map_err(|e| format!("读取 {} 设备信息失败: {}", path.display(), e))?
            .dev();
        match expected_dev {
            None => expected_dev = Some(dev),
            Some(d) if d != dev => {
                return Err(
                    "源目录、暂存目录与目标 Worktree 不在同一文件系统设备，跳过 CoW 克隆"
                        .to_string(),
                );
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Verifies on macOS that `path` resides on an APFS volume before invoking `/bin/cp -cRP`,
/// preventing macOS `cp -c` from silently falling back to full physical `copyfile(2)` on
/// HFS+/ExFAT/NFS/SMB volumes.
#[cfg(target_os = "macos")]
fn verify_macos_apfs_volume(path: &Path) -> std::result::Result<(), String> {
    let df_bin = if Path::new("/bin/df").is_file() {
        "/bin/df"
    } else {
        "df"
    };
    let mut cmd = Command::new(df_bin);
    cmd.args(["-T", "apfs"]).arg(path);
    let out = super::run_cmd_with_timeout(cmd, Duration::from_secs(3), "df -T apfs")
        .map_err(|e| format!("检测 APFS 文件系统失败: {}", e))?;
    if !out.status.success() {
        return Err("文件系统非 APFS，跳过 CoW 克隆以避免静默物理拷贝".to_string());
    }
    let line_count = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    if line_count < 2 {
        return Err("未检测到 APFS 卷挂载信息，跳过 CoW 克隆".to_string());
    }
    Ok(())
}

fn try_cow_clone_dir(
    src_canon: &Path,
    dst: &Path,
    caches_root: &Path,
    cancel_flag: Option<&AtomicBool>,
) -> CowCloneOutcome {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (src_canon, dst, caches_root, cancel_flag);
        return CowCloneOutcome::UnsupportedOrFailed("当前操作系统不支持目录 CoW 克隆".to_string());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let Some(dst_parent) = dst.parent() else {
            return CowCloneOutcome::UnsupportedOrFailed("目标路径缺少父目录".to_string());
        };
        let staging_parent = caches_root.join(STAGING_DIR_NAME);
        if let Err(e) = fs::create_dir_all(&staging_parent) {
            return CowCloneOutcome::UnsupportedOrFailed(format!("创建暂存目录失败: {}", e));
        }
        // Fail fast before spawning `cp` if source, staging, and destination span different
        // filesystem devices (prevents macOS `cp -c` silent physical copy and late EXDEV rename).
        if let Err(reason) = verify_same_unix_device(&[src_canon, &staging_parent, dst_parent]) {
            return CowCloneOutcome::UnsupportedOrFailed(reason);
        }
        #[cfg(target_os = "macos")]
        if let Err(reason) = verify_macos_apfs_volume(src_canon) {
            return CowCloneOutcome::UnsupportedOrFailed(reason);
        }
        let staging_dir = staging_parent.join(format!("nm-{}", uuid::Uuid::new_v4()));

        let mut cmd = build_cow_clone_command(src_canon, &staging_dir);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return CowCloneOutcome::UnsupportedOrFailed(format!("启动 CoW 克隆失败: {}", e));
            }
        };

        let pid = child.id();
        let stderr_pipe = child.stderr.take();
        let stderr_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = stderr_pipe {
                use std::io::Read;
                let _ = r.by_ref().take(4096).read_to_end(&mut buf);
                let _ = std::io::copy(&mut r, &mut std::io::sink());
            }
            buf
        });

        let started = Instant::now();
        let clone_ok = loop {
            if is_cancelled(cancel_flag) {
                crate::worker::kill_process_group(pid);
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_handle.join();
                let _ = fs::remove_dir_all(&staging_dir);
                return CowCloneOutcome::Cancelled;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    let stderr_bytes = stderr_handle.join().unwrap_or_default();
                    if status.success() {
                        break Ok(());
                    }
                    let err_text = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
                    break Err(if err_text.is_empty() {
                        format!("exit {:?}", status.code())
                    } else {
                        err_text
                    });
                }
                Ok(None) => {
                    if started.elapsed() >= COW_CLONE_TIMEOUT {
                        crate::worker::kill_process_group(pid);
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = stderr_handle.join();
                        let _ = fs::remove_dir_all(&staging_dir);
                        return CowCloneOutcome::UnsupportedOrFailed(format!(
                            "CoW 克隆超过 {}s 超时",
                            COW_CLONE_TIMEOUT.as_secs()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(e) => {
                    crate::worker::kill_process_group(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stderr_handle.join();
                    let _ = fs::remove_dir_all(&staging_dir);
                    return CowCloneOutcome::UnsupportedOrFailed(format!(
                        "等待 CoW 克隆失败: {}",
                        e
                    ));
                }
            }
        };

        if let Err(reason) = clone_ok {
            let _ = fs::remove_dir_all(&staging_dir);
            return CowCloneOutcome::UnsupportedOrFailed(reason);
        }

        if is_cancelled(cancel_flag) {
            let _ = fs::remove_dir_all(&staging_dir);
            return CowCloneOutcome::Cancelled;
        }

        // Atomic move into the target worktree (fails cleanly on EXDEV cross-device).
        if let Err(e) = fs::rename(&staging_dir, dst) {
            let _ = fs::remove_dir_all(&staging_dir);
            return CowCloneOutcome::UnsupportedOrFailed(format!("原子移动克隆目录失败: {}", e));
        }

        CowCloneOutcome::Cloned
    }
}

#[cfg(target_os = "macos")]
fn build_cow_clone_command(src: &Path, dst: &Path) -> Command {
    let cp_bin = if Path::new("/bin/cp").is_file() {
        "/bin/cp"
    } else {
        "cp"
    };
    let mut cmd = Command::new(cp_bin);
    cmd.arg("-cRP").arg(src).arg(dst);
    cmd
}

#[cfg(target_os = "linux")]
fn build_cow_clone_command(src: &Path, dst: &Path) -> Command {
    let mut cmd = Command::new("cp");
    cmd.arg("--reflink=always").arg("-a").arg(src).arg(dst);
    cmd
}

fn create_dir_symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(src, dst)
    }
}

/// Safely removes ONLY Baton-managed shared dependency symlinks inside `workdir` prior to
/// `git worktree remove`, guaranteeing symlink targets in `project_path` are NEVER touched.
///
/// Never follows symlinks into subdirectories, and refuses to run when `workdir == project_path`.
pub fn cleanup_worktree_shared_links(project_path: &Path, workdir: &Path) -> usize {
    if !is_isolated_worktree_dir(project_path, workdir) || !workdir.is_dir() {
        return 0;
    }
    let project_canon =
        fs::canonicalize(project_path).unwrap_or_else(|_| normalize_lexical(project_path));

    let mut unlinked = 0usize;
    let mut stack: Vec<(PathBuf, usize)> = vec![(workdir.to_path_buf(), 0)];

    while let Some((dir, depth)) = stack.pop() {
        let nm = dir.join("node_modules");
        if let Ok(meta) = fs::symlink_metadata(&nm) {
            if meta.file_type().is_symlink() {
                // Unlink if it resolves inside `project_canon` OR is a dangling symlink pointing
                // under `project_path` / `project_canon`.
                let points_to_project = symlink_targets_project(&nm, project_path, &project_canon);
                if points_to_project && unlink_symlink_entry(&nm).is_ok() {
                    unlinked += 1;
                }
            }
        }

        if depth >= MAX_NODE_PACKAGE_SCAN_DEPTH {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with('.') || SKIPPED_SCAN_DIRS.contains(&name_str.as_ref()) {
                continue;
            }
            let path = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&path) {
                if !meta.file_type().is_symlink() && meta.is_dir() {
                    stack.push((path, depth + 1));
                }
            }
        }
    }

    unlinked
}

fn symlink_targets_project(link_path: &Path, project_path: &Path, project_canon: &Path) -> bool {
    if let Ok(resolved) = fs::canonicalize(link_path) {
        if resolved.starts_with(project_canon) {
            return true;
        }
    }
    if let Ok(raw_target) = fs::read_link(link_path) {
        let norm_target = if raw_target.is_absolute() {
            normalize_lexical(&raw_target)
        } else {
            let parent = link_path.parent().unwrap_or_else(|| Path::new("."));
            normalize_lexical(&parent.join(&raw_target))
        };
        let proj_norm = normalize_lexical(project_path);
        if norm_target.starts_with(project_canon) || norm_target.starts_with(&proj_norm) {
            return true;
        }
    }
    false
}

fn unlink_symlink_entry(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        fs::remove_file(path)
    }
    #[cfg(windows)]
    {
        fs::remove_dir(path).or_else(|_| fs::remove_file(path))
    }
}

/// Removes the per-project build cache directory (`<caches_root>/<project_key>`) safely when a
/// project is deleted from Baton (only if verified strictly inside `caches_root`).
pub fn cleanup_project_build_cache(caches_root: &Path, project_path: &Path) -> Result<bool> {
    if !caches_root.exists() {
        return Ok(false);
    }
    let root_meta = fs::symlink_metadata(caches_root)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Ok(false);
    }
    let root_canon = fs::canonicalize(caches_root)?;
    validate_safe_cache_gc_root(&root_canon)?;

    let target = project_cache_dir(&root_canon, project_path);
    if !target.exists() {
        return Ok(false);
    }
    let target_meta = fs::symlink_metadata(&target)?;
    if target_meta.file_type().is_symlink() || !target_meta.is_dir() {
        return Ok(false);
    }
    let target_canon = fs::canonicalize(&target)?;
    if !target_canon.starts_with(&root_canon) || target_canon == root_canon {
        return Err(anyhow!(
            "拒绝清理位于受管缓存根目录之外的路径: {}",
            target_canon.display()
        ));
    }
    fs::remove_dir_all(&target_canon)?;
    Ok(true)
}

/// Scans `caches_root` (typically `~/.baton/caches/`) and removes orphan per-project build cache
/// directories not matching any path in `active_project_paths` (plus stale `.staging` leftovers).
///
/// Mirrors the strict safety boundaries of `recovery::scan_and_gc_orphan_worktrees`.
pub fn scan_and_gc_orphan_build_caches(
    caches_root: &Path,
    active_project_paths: &HashSet<PathBuf>,
    dry_run: bool,
    min_age_secs: u64,
) -> Result<BuildCacheGcReport> {
    let mut report = BuildCacheGcReport {
        caches_root: caches_root.to_path_buf(),
        dry_run,
        min_age_secs,
        scanned_count: 0,
        eligible_orphans: Vec::new(),
        removed_paths: Vec::new(),
        skipped: Vec::new(),
        estimated_reclaimable_bytes: 0,
        reclaimed_bytes: 0,
        errors: Vec::new(),
    };

    if !caches_root.exists() {
        return Ok(report);
    }

    let root_meta = fs::symlink_metadata(caches_root)
        .with_context(|| format!("Failed to stat caches root: {}", caches_root.display()))?;
    if root_meta.file_type().is_symlink() {
        return Err(anyhow!(
            "Refusing to GC caches root because it is a symlink: {}",
            caches_root.display()
        ));
    }
    if !root_meta.is_dir() {
        return Err(anyhow!(
            "Caches root is not a directory: {}",
            caches_root.display()
        ));
    }

    let root_canon = fs::canonicalize(caches_root)
        .with_context(|| format!("Failed to canonicalize caches root: {}", caches_root.display()))?;
    validate_safe_cache_gc_root(&root_canon)?;
    report.caches_root = root_canon.clone();

    let active_keys: HashSet<String> = active_project_paths
        .iter()
        .map(|p| project_cache_key(p))
        .collect();
    let now = SystemTime::now();

    let mut entries: Vec<fs::DirEntry> = fs::read_dir(&root_canon)?
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let entry_path = entry.path();
        let entry_name = entry.file_name().to_string_lossy().to_string();

        if entry_name == STAGING_DIR_NAME {
            gc_stale_staging_dir(&entry_path, &root_canon, dry_run, min_age_secs, now, &mut report);
            continue;
        }

        report.scanned_count += 1;
        let meta = match fs::symlink_metadata(&entry_path) {
            Ok(m) => m,
            Err(e) => {
                report
                    .errors
                    .push(format!("无法读取 {}: {}", entry_path.display(), e));
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            report.skipped.push(SkippedBuildCache {
                path: entry_path,
                reason: BuildCacheSkipReason::SymlinkRefused,
            });
            continue;
        }
        if !meta.is_dir() {
            report.skipped.push(SkippedBuildCache {
                path: entry_path,
                reason: BuildCacheSkipReason::NotADirectory,
            });
            continue;
        }

        let canon = match fs::canonicalize(&entry_path) {
            Ok(c) if c.starts_with(&root_canon) && c != root_canon => c,
            _ => {
                report.skipped.push(SkippedBuildCache {
                    path: entry_path,
                    reason: BuildCacheSkipReason::OutsideRoot,
                });
                continue;
            }
        };

        if active_keys.contains(&entry_name) {
            report.skipped.push(SkippedBuildCache {
                path: canon,
                reason: BuildCacheSkipReason::ActiveProject,
            });
            continue;
        }

        match inspect_cache_dir_age_and_size(&canon, &meta, min_age_secs, now) {
            CacheAgeInspection::TooRecent { age_secs } => {
                report.skipped.push(SkippedBuildCache {
                    path: canon,
                    reason: BuildCacheSkipReason::TooRecent { age_secs },
                });
                continue;
            }
            CacheAgeInspection::Eligible { size_bytes } => {
                report.estimated_reclaimable_bytes = report
                    .estimated_reclaimable_bytes
                    .saturating_add(size_bytes);
                report.eligible_orphans.push(canon.clone());
                if !dry_run {
                    match fs::remove_dir_all(&canon) {
                        Ok(()) => {
                            report.removed_paths.push(canon);
                            report.reclaimed_bytes =
                                report.reclaimed_bytes.saturating_add(size_bytes);
                        }
                        Err(e) => {
                            report
                                .errors
                                .push(format!("删除孤儿编译缓存 {} 失败: {}", canon.display(), e));
                        }
                    }
                }
            }
        }
    }

    Ok(report)
}

fn gc_stale_staging_dir(
    staging_root: &Path,
    caches_root_canon: &Path,
    dry_run: bool,
    min_age_secs: u64,
    now: SystemTime,
    report: &mut BuildCacheGcReport,
) {
    let Ok(meta) = fs::symlink_metadata(staging_root) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(staging_root) else {
        return;
    };
    let staging_threshold = min_age_secs.min(STAGING_MIN_AGE_SECS);
    for entry in entries.flatten() {
        report.scanned_count += 1;
        let p = entry.path();
        let Ok(emeta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if emeta.file_type().is_symlink() {
            report.skipped.push(SkippedBuildCache {
                path: p,
                reason: BuildCacheSkipReason::SymlinkRefused,
            });
            continue;
        }
        let Ok(canon) = fs::canonicalize(&p) else {
            report.skipped.push(SkippedBuildCache {
                path: p,
                reason: BuildCacheSkipReason::OutsideRoot,
            });
            continue;
        };
        if !canon.starts_with(caches_root_canon) || canon == caches_root_canon {
            report.skipped.push(SkippedBuildCache {
                path: p,
                reason: BuildCacheSkipReason::OutsideRoot,
            });
            continue;
        }
        let age = mtime_age_secs(&emeta, now);
        if staging_threshold > 0 && age < staging_threshold {
            report.skipped.push(SkippedBuildCache {
                path: canon,
                reason: BuildCacheSkipReason::TooRecent { age_secs: age },
            });
            continue;
        }
        let size = dir_size_bytes(&canon);
        report.estimated_reclaimable_bytes =
            report.estimated_reclaimable_bytes.saturating_add(size);
        report.eligible_orphans.push(canon.clone());
        if !dry_run {
            let res = if emeta.is_dir() {
                fs::remove_dir_all(&canon)
            } else {
                fs::remove_file(&canon)
            };
            match res {
                Ok(()) => {
                    report.removed_paths.push(canon);
                    report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(size);
                }
                Err(e) => {
                    report
                        .errors
                        .push(format!("清理缓存暂存目录 {} 失败: {}", canon.display(), e));
                }
            }
        }
    }
}

enum CacheAgeInspection {
    TooRecent { age_secs: u64 },
    Eligible { size_bytes: u64 },
}

fn mtime_age_secs(meta: &fs::Metadata, now: SystemTime) -> u64 {
    meta.modified()
        .ok()
        .and_then(|mtime| now.duration_since(mtime).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn inspect_cache_dir_age_and_size(
    dir: &Path,
    dir_meta: &fs::Metadata,
    min_age_secs: u64,
    now: SystemTime,
) -> CacheAgeInspection {
    if min_age_secs > 0 {
        let top_age = mtime_age_secs(dir_meta, now);
        if top_age < min_age_secs {
            return CacheAgeInspection::TooRecent { age_secs: top_age };
        }
    }
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if min_age_secs > 0 {
                let age = mtime_age_secs(&meta, now);
                if age < min_age_secs {
                    return CacheAgeInspection::TooRecent { age_secs: age };
                }
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    CacheAgeInspection::Eligible { size_bytes: total }
}

fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let Ok(m) = fs::symlink_metadata(&p) else {
                continue;
            };
            if m.file_type().is_symlink() {
                continue;
            }
            if m.is_dir() {
                stack.push(p);
            } else if m.is_file() {
                total = total.saturating_add(m.len());
            }
        }
    }
    total
}

fn validate_safe_cache_gc_root(root_canon: &Path) -> Result<()> {
    if root_canon.parent().is_none() || root_canon.parent().and_then(|p| p.parent()).is_none() {
        return Err(anyhow!(
            "Refusing to run build cache GC on root/top-level directory: {}",
            root_canon.display()
        ));
    }

    let tmp_dir = std::env::temp_dir();
    let tmp_canon = fs::canonicalize(&tmp_dir).unwrap_or(tmp_dir);
    if root_canon == tmp_canon {
        return Err(anyhow!(
            "Refusing to run build cache GC directly on temp directory: {}",
            root_canon.display()
        ));
    }

    if let Some(home) = dirs::home_dir() {
        let home_canon = fs::canonicalize(&home).unwrap_or(home);
        if root_canon == home_canon || home_canon.starts_with(root_canon) {
            return Err(anyhow!(
                "Refusing to run build cache GC on home directory or its ancestor: {}",
                root_canon.display()
            ));
        }
    }

    for protected_root in [data_dir(), legacy_data_dir()] {
        let protected_canon = fs::canonicalize(&protected_root)
            .unwrap_or_else(|_| normalize_lexical(&protected_root));
        if root_canon == protected_canon {
            return Err(anyhow!(
                "Refusing to run build cache GC directly on application data directory: {}",
                root_canon.display()
            ));
        }
    }

    if root_canon.join(".git").exists() {
        return Err(anyhow!(
            "Refusing to run build cache GC on a Git repository directory: {}",
            root_canon.display()
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{
        compute_worktree_tree_hash, create_worktree_dir, get_diff, git_cmd, init_temp_repo,
        is_dirty, plan_workdir_with_prompt_in_root,
    };
    use super::*;

    fn create_temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{}-{}", prefix, uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_caches_root_derivation_and_project_cache_key_stability() {
        assert_eq!(
            caches_root_for_worktrees_root(Path::new("/Users/me/.baton/worktrees")),
            PathBuf::from("/Users/me/.baton/caches")
        );
        assert_eq!(
            caches_root_for_worktrees_root(Path::new("/tmp/test/data.worktrees")),
            PathBuf::from("/tmp/test/data.caches")
        );

        let key1 = project_cache_key(Path::new("/tmp/workspace-a/app"));
        let key2 = project_cache_key(Path::new("/tmp/workspace-a/app"));
        let key3 = project_cache_key(Path::new("/tmp/workspace-b/app"));
        assert_eq!(key1, key2);
        assert_ne!(key1, key3, "same repo basename in different dirs must not collide");
        assert!(key1.starts_with("app-"));
    }

    #[test]
    fn test_build_worktree_build_env_injects_isolated_cargo_target_and_skips_direct_mode() {
        let root = create_temp_dir("baton-cache-env");
        let repo = root.join("my-rust-repo");
        let wt = root.join("wt-1");
        let caches_root = root.join("caches");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&wt).unwrap();
        fs::write(repo.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(wt.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();

        // 1. Direct mode (`workdir == project_path`) MUST return empty env
        let direct_env = build_worktree_build_env_inner(&repo, &repo, &caches_root, None, true);
        assert!(direct_env.is_empty());

        // 2. Isolated worktree gets CARGO_TARGET_DIR strictly outside `repo`
        let wt_env = build_worktree_build_env_inner(&repo, &wt, &caches_root, None, true);
        let cargo_target = wt_env
            .get("CARGO_TARGET_DIR")
            .expect("Rust worktree must receive CARGO_TARGET_DIR");
        let target_path = PathBuf::from(cargo_target);
        assert!(target_path.is_dir(), "CARGO_TARGET_DIR should be created");
        assert!(target_path.starts_with(&caches_root));
        assert!(!target_path.starts_with(&repo));
        assert_eq!(
            wt_env.get("BATON_WORKTREE_CACHE_DIR").map(PathBuf::from),
            Some(project_cache_dir(&caches_root, &repo))
        );

        // 3. Explicit user CARGO_TARGET_DIR in existing_env MUST NOT be overridden
        let mut user_env = BTreeMap::new();
        user_env.insert("CARGO_TARGET_DIR".to_string(), "/custom/target".to_string());
        let preserved =
            build_worktree_build_env_inner(&repo, &wt, &caches_root, Some(&user_env), true);
        assert!(
            !preserved.contains_key("CARGO_TARGET_DIR"),
            "must preserve explicit user CARGO_TARGET_DIR"
        );

        // 4. Non-Rust repo MUST NOT inject CARGO_TARGET_DIR
        let js_repo = root.join("js-only");
        let js_wt = root.join("js-wt");
        fs::create_dir_all(&js_repo).unwrap();
        fs::create_dir_all(&js_wt).unwrap();
        fs::write(js_wt.join("package.json"), "{}").unwrap();
        let js_env = build_worktree_build_env_inner(&js_repo, &js_wt, &caches_root, None, true);
        assert!(!js_env.contains_key("CARGO_TARGET_DIR"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_hydrate_node_modules_respects_gitignore_lockfiles_and_keeps_git_clean() {
        let repo = init_temp_repo("baton-cache-nm");
        let wt_root = repo.with_extension("worktrees");
        let caches_root = caches_root_for_worktrees_root(&wt_root);
        let repo_str = repo.to_string_lossy().to_string();

        // Seed root + nested subpackage with .gitignore ignoring node_modules
        fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
        fs::write(
            repo.join("package.json"),
            r#"{"name":"root","dependencies":{"lodash":"^4.17.21"}}"#,
        )
        .unwrap();
        fs::write(repo.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        fs::create_dir_all(repo.join("website")).unwrap();
        fs::write(
            repo.join("website/package.json"),
            r#"{"name":"web","dependencies":{"react":"^19.0.0"}}"#,
        )
        .unwrap();
        assert!(git_cmd(&repo_str, &["add", "-A"]).unwrap().status.success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "add js manifests"])
            .unwrap()
            .status
            .success());

        // Populate untracked (gitignored) node_modules in main repo
        fs::create_dir_all(repo.join("node_modules/lodash")).unwrap();
        fs::write(
            repo.join("node_modules/lodash/index.js"),
            "module.exports = 42;\n",
        )
        .unwrap();
        fs::create_dir_all(repo.join("website/node_modules/react")).unwrap();
        fs::write(
            repo.join("website/node_modules/react/index.js"),
            "module.exports = 'react';\n",
        )
        .unwrap();

        let plan = plan_workdir_with_prompt_in_root(
            &repo_str,
            "demo",
            "11112222-nm",
            "hydrate nm",
            None,
            "worktree",
            0,
            &wt_root,
        )
        .unwrap();
        let prepared = create_worktree_dir(&repo_str, &plan).unwrap();
        let wt_path = PathBuf::from(&prepared.workdir);
        let hash_before = compute_worktree_tree_hash(&wt_path).unwrap();

        let report =
            prepare_worktree_shared_caches(&repo_str, &prepared.workdir, &caches_root, None);
        assert_eq!(report.linked_deps.len(), 2);
        assert!(wt_path.join("node_modules/lodash/index.js").is_file());
        assert!(wt_path.join("website/node_modules/react/index.js").is_file());

        // Git status, diff, and tree hash MUST remain completely untouched!
        assert!(!is_dirty(&prepared.workdir));
        let diff = get_diff(&prepared.workdir, prepared.base_branch.as_deref(), "worktree").unwrap();
        assert!(diff.files.is_empty());
        assert_eq!(compute_worktree_tree_hash(&wt_path).unwrap(), hash_before);

        // On macOS APFS CoW clone, writing to worktree's node_modules/.vite MUST NOT mutate main repo!
        if report
            .linked_deps
            .iter()
            .any(|l| l.relative_path == "node_modules" && l.strategy == DepLinkStrategy::CowClone)
        {
            fs::create_dir_all(wt_path.join("node_modules/.vite")).unwrap();
            fs::write(wt_path.join("node_modules/.vite/deps.json"), "{}").unwrap();
            assert!(
                !repo.join("node_modules/.vite/deps.json").exists(),
                "CoW-cloned node_modules writes must stay 100% isolated from main repo"
            );
        }

        let _ = super::super::cleanup_worktree(
            &repo_str,
            &prepared.workdir,
            prepared.branch_name.as_deref(),
            true,
        );
        // Main repo node_modules MUST remain intact after worktree cleanup!
        assert!(repo.join("node_modules/lodash/index.js").is_file());
        assert!(repo.join("website/node_modules/react/index.js").is_file());

        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&caches_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn test_hydrate_node_modules_skips_when_not_gitignored_or_lockfile_diverges() {
        let repo = init_temp_repo("baton-cache-guard");
        let wt_root = repo.with_extension("worktrees");
        let caches_root = caches_root_for_worktrees_root(&wt_root);
        let repo_str = repo.to_string_lossy().to_string();

        // Case 1: Missing .gitignore -> MUST skip so git status is never polluted
        fs::write(repo.join("package.json"), r#"{"name":"no-ignore"}"#).unwrap();
        assert!(git_cmd(&repo_str, &["add", "package.json"])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "pkg without gitignore"])
            .unwrap()
            .status
            .success());
        fs::create_dir_all(repo.join("node_modules/pkg")).unwrap();
        fs::write(repo.join("node_modules/pkg/a.js"), "1").unwrap();

        let plan1 = plan_workdir_with_prompt_in_root(
            &repo_str,
            "demo",
            "22223333-noig",
            "no ignore",
            None,
            "worktree",
            0,
            &wt_root,
        )
        .unwrap();
        let wt1 = create_worktree_dir(&repo_str, &plan1).unwrap();
        let rep1 = prepare_worktree_shared_caches(&repo_str, &wt1.workdir, &caches_root, None);
        assert!(rep1.linked_deps.is_empty());
        assert_eq!(rep1.skipped_deps.len(), 1);
        assert!(rep1.skipped_deps[0].reason.contains(".gitignore"));
        assert!(!Path::new(&wt1.workdir).join("node_modules").exists());
        assert!(!is_dirty(&wt1.workdir));

        // Case 2: Add .gitignore + lockfile, then diverge lockfile in main repo -> MUST skip
        fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
        fs::write(repo.join("pnpm-lock.yaml"), "v1\n").unwrap();
        assert!(git_cmd(&repo_str, &["add", ".gitignore", "pnpm-lock.yaml"])
            .unwrap()
            .status
            .success());
        assert!(git_cmd(&repo_str, &["commit", "-m", "add gitignore and lock"])
            .unwrap()
            .status
            .success());

        let plan2 = plan_workdir_with_prompt_in_root(
            &repo_str,
            "demo",
            "33334444-drift",
            "lockfile drift",
            None,
            "worktree",
            0,
            &wt_root,
        )
        .unwrap();
        let wt2 = create_worktree_dir(&repo_str, &plan2).unwrap();
        // Diverge lockfile in main repo after worktree creation
        fs::write(repo.join("pnpm-lock.yaml"), "v2-updated\n").unwrap();
        let rep2 = prepare_worktree_shared_caches(&repo_str, &wt2.workdir, &caches_root, None);
        assert!(rep2.linked_deps.is_empty());
        assert_eq!(rep2.skipped_deps.len(), 1);
        assert!(rep2.skipped_deps[0].reason.contains("pnpm-lock.yaml"));
        assert!(!Path::new(&wt2.workdir).join("node_modules").exists());

        let _ = super::super::cleanup_worktree(&repo_str, &wt1.workdir, wt1.branch_name.as_deref(), true);
        let _ = super::super::cleanup_worktree(&repo_str, &wt2.workdir, wt2.branch_name.as_deref(), true);
        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&caches_root);
        let _ = fs::remove_dir_all(&repo);
    }

    #[cfg(unix)]
    #[test]
    fn test_cleanup_worktree_shared_links_unlinks_only_project_symlinks_and_preserves_target() {
        let root = create_temp_dir("baton-unlink-links");
        let repo = root.join("repo");
        let wt = root.join("wt");
        let external = root.join("external_nm");
        fs::create_dir_all(repo.join("node_modules/pkg")).unwrap();
        fs::write(repo.join("node_modules/pkg/index.js"), "ok").unwrap();
        fs::create_dir_all(&external).unwrap();
        fs::create_dir_all(wt.join("sub")).unwrap();

        std::os::unix::fs::symlink(repo.join("node_modules"), wt.join("node_modules")).unwrap();
        std::os::unix::fs::symlink(&external, wt.join("sub/node_modules")).unwrap();

        let removed = cleanup_worktree_shared_links(&repo, &wt);
        assert_eq!(removed, 1);
        assert!(fs::symlink_metadata(wt.join("node_modules")).is_err());
        // External symlink NOT targeting `repo` must be untouched
        assert!(fs::symlink_metadata(wt.join("sub/node_modules")).is_ok());
        // Main repo `node_modules` contents MUST remain completely intact
        assert!(repo.join("node_modules/pkg/index.js").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_orphan_build_cache_gc_protects_active_projects_and_reclaims_orphans() {
        let root = create_temp_dir("baton-cache-gc");
        let caches_root = root.join("caches");
        let active_proj = root.join("active-proj");
        let orphan_proj = root.join("deleted-proj");
        fs::create_dir_all(&active_proj).unwrap();
        fs::create_dir_all(&orphan_proj).unwrap();

        let active_cache = project_cargo_target_dir(&caches_root, &active_proj);
        let orphan_cache = project_cargo_target_dir(&caches_root, &orphan_proj);
        fs::create_dir_all(&active_cache).unwrap();
        fs::create_dir_all(&orphan_cache).unwrap();
        fs::write(active_cache.join("artifact.rlib"), vec![0u8; 256]).unwrap();
        fs::write(orphan_cache.join("stale.rlib"), vec![0u8; 512]).unwrap();

        // Also seed a staging remnant
        let staging = caches_root.join(STAGING_DIR_NAME).join("nm-crashed");
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("partial.js"), vec![0u8; 128]).unwrap();

        let mut active_set = HashSet::new();
        active_set.insert(active_proj.clone());

        // Dry run inspects without deleting
        let dry = scan_and_gc_orphan_build_caches(&caches_root, &active_set, true, 0).unwrap();
        assert_eq!(dry.removed_paths.len(), 0);
        assert_eq!(dry.eligible_orphans.len(), 2);
        assert!(orphan_cache.exists());
        assert!(staging.exists());

        // Real run removes orphan project cache & staging, preserves active project cache
        let real = scan_and_gc_orphan_build_caches(&caches_root, &active_set, false, 0).unwrap();
        assert_eq!(real.removed_paths.len(), 2);
        assert!(
            real.scanned_count >= real.eligible_orphans.len()
                && real.scanned_count >= real.removed_paths.len(),
            "scanned_count ({}) must account for .staging entries too (eligible={}, removed={})",
            real.scanned_count,
            real.eligible_orphans.len(),
            real.removed_paths.len()
        );
        assert_eq!(real.scanned_count, 3);
        assert!(real.reclaimed_bytes >= 640);
        assert!(active_cache.join("artifact.rlib").is_file());
        assert!(!project_cache_dir(&caches_root, &orphan_proj).exists());
        assert!(!staging.exists());

        // Explicit project cache cleanup works and returns false when already missing
        assert!(cleanup_project_build_cache(&caches_root, &active_proj).unwrap());
        assert!(!project_cache_dir(&caches_root, &active_proj).exists());
        assert!(!cleanup_project_build_cache(&caches_root, &active_proj).unwrap());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_detect_rust_cargo_project_handles_nested_tauri_and_package_json_script_edits() {
        let root = create_temp_dir("baton-cache-detect");
        let repo = root.join("tauri-app");
        let wt = root.join("tauri-wt");
        fs::create_dir_all(repo.join("src-tauri")).unwrap();
        fs::create_dir_all(&wt).unwrap();
        fs::write(
            repo.join("src-tauri/Cargo.toml"),
            "[package]\nname = \"app\"\n",
        )
        .unwrap();
        assert!(
            detect_rust_cargo_project(&repo, &wt),
            "nested src-tauri/Cargo.toml must be detected as a Rust project"
        );

        // Package.json dependency comparison ignores script-only edits but catches dependency edits.
        let p_a = root.join("a.json");
        let p_b = root.join("b.json");
        let p_c = root.join("c.json");
        fs::write(
            &p_a,
            r#"{"name":"app","scripts":{"dev":"vite"},"dependencies":{"react":"^19.0.0"}}"#,
        )
        .unwrap();
        fs::write(
            &p_b,
            r#"{"name":"app","scripts":{"dev":"vite --port 3000"},"dependencies":{"react":"^19.0.0"}}"#,
        )
        .unwrap();
        fs::write(
            &p_c,
            r#"{"name":"app","scripts":{"dev":"vite"},"dependencies":{"react":"^18.0.0"}}"#,
        )
        .unwrap();
        assert!(package_json_deps_equal(&p_a, &p_b));
        assert!(!package_json_deps_equal(&p_a, &p_c));

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn test_materialize_shared_dir_symlink_fallback_and_trailing_slash_fail_closed() {
        let root = create_temp_dir("baton-cache-fallback");
        let src = root.join("main_nm");
        let dst_ok = root.join("wt_nm_ok");
        let dst_blocked = root.join("wt_nm_blocked");
        let dst_monorepo = root.join("wt_nm_monorepo");
        let caches_root = root.join("caches");
        fs::create_dir_all(src.join("pkg")).unwrap();
        fs::write(src.join("pkg/index.js"), "ok").unwrap();
        let src_canon = fs::canonicalize(&src).unwrap();

        // When CoW is unavailable and symlink is NOT ignored by .gitignore -> Fail-Closed Err
        let err =
            materialize_shared_dir(&src_canon, &dst_blocked, &caches_root, false, false, false, None)
                .unwrap_err();
        assert!(err.contains("trailing slash") || err.contains("符号链接"));
        assert!(fs::symlink_metadata(&dst_blocked).is_err());

        // When CoW is unavailable in a workspace monorepo -> Fail-Closed Err even if symlink ignored
        let mono_err = materialize_shared_dir(
            &src_canon,
            &dst_monorepo,
            &caches_root,
            false,
            true,
            true,
            None,
        )
        .unwrap_err();
        assert!(mono_err.contains("Monorepo") || mono_err.contains("Workspace"));
        assert!(fs::symlink_metadata(&dst_monorepo).is_err());

        // When CoW is unavailable and symlink IS ignored (single-package repo) -> falls back to Symlink
        let strategy =
            materialize_shared_dir(&src_canon, &dst_ok, &caches_root, false, true, false, None)
                .unwrap();
        assert_eq!(strategy, Some(DepLinkStrategy::Symlink));
        assert!(fs::symlink_metadata(&dst_ok).unwrap().file_type().is_symlink());
        assert!(dst_ok.join("pkg/index.js").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_is_js_workspace_monorepo_detection() {
        let root = create_temp_dir("baton-cache-monorepo-detect");
        let repo = root.join("repo");
        let wt = root.join("wt");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&wt).unwrap();

        // Plain repo with pnpm-workspace.yaml containing only allowBuilds (like Baton itself)
        fs::write(wt.join("package.json"), r#"{"name":"single"}"#).unwrap();
        fs::write(
            wt.join("pnpm-workspace.yaml"),
            "allowBuilds:\n  esbuild: true\n",
        )
        .unwrap();
        assert!(!is_js_workspace_monorepo(&repo, &wt, Path::new("")));

        // Nested subpackage is always treated as monorepo
        assert!(is_js_workspace_monorepo(&repo, &wt, Path::new("packages/ui")));

        // pnpm-workspace.yaml with `packages:` -> monorepo
        fs::write(
            wt.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\n",
        )
        .unwrap();
        assert!(is_js_workspace_monorepo(&repo, &wt, Path::new("")));

        // package.json with non-empty `workspaces` -> monorepo
        fs::remove_file(wt.join("pnpm-workspace.yaml")).unwrap();
        fs::write(
            wt.join("package.json"),
            r#"{"name":"mono","workspaces":["packages/*"]}"#,
        )
        .unwrap();
        assert!(is_js_workspace_monorepo(&repo, &wt, Path::new("")));

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn test_build_worktree_build_env_blocks_symlinked_caches_root_inside_main_repo() {
        let root = create_temp_dir("baton-cache-symlink-guard");
        let repo = root.join("rust-repo");
        let wt = root.join("wt-1");
        let inner_dir = repo.join(".hidden-cache-target");
        let symlink_caches_root = root.join("evil-caches-link");
        fs::create_dir_all(&inner_dir).unwrap();
        fs::create_dir_all(&wt).unwrap();
        fs::write(repo.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(wt.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::os::unix::fs::symlink(&inner_dir, &symlink_caches_root).unwrap();

        let env =
            build_worktree_build_env_inner(&repo, &wt, &symlink_caches_root, None, true);
        assert!(
            !env.contains_key("CARGO_TARGET_DIR"),
            "symlinked caches_root pointing inside main repo must NOT produce CARGO_TARGET_DIR: {:?}",
            env
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_apfs_and_same_device_preflight() {
        let root = create_temp_dir("baton-apfs-preflight");
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        assert!(verify_same_unix_device(&[&a, &b]).is_ok());
        // Temp dir on macOS CI/dev hosts is APFS; verify check executes cleanly without panicking.
        let _ = verify_macos_apfs_volume(&a);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_validate_safe_cache_gc_root_refuses_dangerous_roots() {
        assert!(validate_safe_cache_gc_root(Path::new("/")).is_err());
        let tmp = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        assert!(validate_safe_cache_gc_root(&tmp).is_err());
        if let Some(home) = dirs::home_dir() {
            let home_canon = fs::canonicalize(&home).unwrap_or(home);
            assert!(validate_safe_cache_gc_root(&home_canon).is_err());
        }
        let repo = init_temp_repo("baton-cache-gc-git-refuse");
        let repo_canon = fs::canonicalize(&repo).unwrap();
        assert!(validate_safe_cache_gc_root(&repo_canon).is_err());
        let _ = fs::remove_dir_all(&repo);
    }
}
