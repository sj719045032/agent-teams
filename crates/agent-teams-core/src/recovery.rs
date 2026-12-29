use crate::models::{TaskStatus, TeamStatus};
use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// Default step message written to tasks recovered after an unexpected restart.
pub const INTERRUPTED_STEP_TEXT: &str = "应用重启中断，可一键续跑";

/// Audit event type appended to `task_events` when a task is recovered on startup.
pub const RECOVERY_EVENT_TYPE: &str = "recovery";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryReport {
    pub recovered_task_ids: Vec<String>,
    #[serde(default)]
    pub recovered_standalone_task_ids: Vec<String>,
    #[serde(default)]
    pub recovered_team_ids: Vec<String>,
    #[serde(default)]
    pub recovered_paused_team_ids: Vec<String>,
    pub skipped_active_task_ids: Vec<String>,
    pub recovered_from_running: usize,
    pub recovered_from_queued: usize,
    pub recovered_at: i64,
    pub summary: String,
}

/// Reconciles database tasks left in `running`, `queued`, or `waiting_input` state
/// that are not present in `active_task_ids` (for example after an app crash or restart).
///
/// All orphan tasks are atomically converged to `stopped` inside a SQLite
/// savepoint, updated with a clear user-facing `latest_step_text`, and recorded
/// with a `task_events` audit entry. Re-running this function after recovery is
/// completely idempotent.
pub fn reconcile_interrupted_tasks(
    conn: &Connection,
    active_task_ids: &HashSet<String>,
) -> Result<RecoveryReport> {
    let now = Utc::now().timestamp_millis();

    let has_team_id_col: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'team_id')",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|v| v != 0)
        .unwrap_or(false);

    let candidates: Vec<(String, String, Option<String>)> = if has_team_id_col {
        let mut stmt = conn
            .prepare(
                "SELECT id, status, team_id
                 FROM tasks
                 WHERE status IN ('running', 'queued', 'waiting_input')
                 ORDER BY created_at ASC, id ASC",
            )
            .context("Failed to query interrupted task candidates")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT id, status
                 FROM tasks
                 WHERE status IN ('running', 'queued', 'waiting_input')
                 ORDER BY created_at ASC, id ASC",
            )
            .context("Failed to query interrupted task candidates")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, None)))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };

    let mut to_recover: Vec<(String, String, Option<String>)> = Vec::new();
    let mut skipped_active_task_ids: Vec<String> = Vec::new();

    for (task_id, prev_status, team_id) in candidates {
        if active_task_ids.contains(&task_id) {
            skipped_active_task_ids.push(task_id);
        } else {
            to_recover.push((task_id, prev_status, team_id));
        }
    }

    let mut recovered_task_ids = Vec::with_capacity(to_recover.len());
    let mut recovered_standalone_task_ids = Vec::new();
    let mut recovered_from_running = 0usize;
    let mut recovered_from_queued = 0usize;

    let has_latest_step_kind_col = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('tasks') WHERE name = 'latest_step_kind'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|v| v != 0)
        .unwrap_or(false);

    if !to_recover.is_empty() {
        conn.execute_batch("SAVEPOINT recovery_reconcile;")
            .context("Failed to open recovery savepoint")?;

        let tx_result: Result<()> = (|| {
            let update_sql = if has_latest_step_kind_col {
                "UPDATE tasks
                 SET status = 'stopped',
                     latest_step_text = ?1,
                     latest_step_kind = 'step',
                     waiting_reason = NULL,
                     last_activity_at = ?2,
                     updated_at = ?2
                 WHERE id = ?3 AND status IN ('running', 'queued', 'waiting_input')"
            } else {
                "UPDATE tasks
                 SET status = 'stopped',
                     latest_step_text = ?1,
                     waiting_reason = NULL,
                     last_activity_at = ?2,
                     updated_at = ?2
                 WHERE id = ?3 AND status IN ('running', 'queued', 'waiting_input')"
            };
            let mut update_stmt = conn.prepare(update_sql)?;

            let mut event_stmt = conn.prepare(
                "INSERT INTO task_events (
                    task_id, event_type, step_index, step_type, content, attachments_json, created_at
                 ) VALUES (?1, ?2, NULL, ?3, ?4, '[]', ?5)",
            )?;

            for (task_id, prev_status, team_id) in &to_recover {
                let updated = update_stmt.execute(params![INTERRUPTED_STEP_TEXT, now, task_id])?;
                if updated == 0 {
                    continue;
                }

                match TaskStatus::from_str_opt(prev_status) {
                    Some(TaskStatus::Running | TaskStatus::WaitingInput) => {
                        recovered_from_running += 1
                    }
                    Some(TaskStatus::Queued) => recovered_from_queued += 1,
                    _ => {}
                }

                let audit_msg = format!(
                    "{}（原状态: {}，启动巡检已安全收敛为 stopped）",
                    INTERRUPTED_STEP_TEXT, prev_status
                );
                event_stmt.execute(params![
                    task_id,
                    RECOVERY_EVENT_TYPE,
                    "crash_recovery",
                    audit_msg,
                    now
                ])?;
                recovered_task_ids.push(task_id.clone());
                if team_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
                {
                    recovered_standalone_task_ids.push(task_id.clone());
                }
            }
            Ok(())
        })();

        match tx_result {
            Ok(()) => {
                conn.execute_batch("RELEASE SAVEPOINT recovery_reconcile;")
                    .context("Failed to commit recovery savepoint")?;
            }
            Err(err) => {
                let _ = conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT recovery_reconcile; RELEASE SAVEPOINT recovery_reconcile;",
                );
                return Err(err);
            }
        }
    }

    // Reconcile any `active` team whose members have zero live runs (`running | queued | waiting_input`)
    // after crash recovery (or left stale from an earlier restart):
    // - All members `done | archived` -> `completed`
    // - Otherwise (e.g. `stopped` / `error` / un-woken `standby`) -> `paused`
    let mut recovered_team_ids: Vec<String> = Vec::new();
    let mut recovered_paused_team_ids: Vec<String> = Vec::new();
    let has_teams_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'teams')",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|v| v != 0)
        .unwrap_or(false);

    let active_team_ids: Vec<String> = if has_teams_table {
        let mut stmt = conn
            .prepare("SELECT id FROM teams WHERE status = 'active' ORDER BY created_at ASC, id ASC")
            .context("Failed to query active teams for recovery")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };

    if !active_team_ids.is_empty() {
        conn.execute_batch("SAVEPOINT recovery_reconcile_teams;")
            .context("Failed to open team recovery savepoint")?;

        let team_tx: Result<()> = (|| {
            let mut member_stmt =
                conn.prepare("SELECT status FROM tasks WHERE team_id = ?1")?;
            let mut update_team_stmt = conn.prepare(
                "UPDATE teams
                 SET status = ?1, updated_at = ?2
                 WHERE id = ?3 AND status = 'active'",
            )?;

            for team_id in &active_team_ids {
                let statuses: Vec<String> = member_stmt
                    .query_map(params![team_id], |row| row.get(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                if statuses.is_empty() {
                    continue;
                }
                let has_live_member = statuses
                    .iter()
                    .filter_map(|s| TaskStatus::from_str_opt(s))
                    .any(TaskStatus::is_live);
                if has_live_member {
                    continue;
                }
                let all_done = statuses.iter().all(|s| {
                    TaskStatus::from_str_opt(s)
                        .is_some_and(TaskStatus::is_completed_or_archived)
                });
                let next_status = if all_done {
                    TeamStatus::Completed
                } else {
                    TeamStatus::Paused
                };
                let changed = update_team_stmt.execute(params![next_status.as_str(), now, team_id])?;
                if changed > 0 {
                    recovered_team_ids.push(team_id.clone());
                    if next_status == TeamStatus::Paused {
                        recovered_paused_team_ids.push(team_id.clone());
                    }
                }
            }
            Ok(())
        })();

        match team_tx {
            Ok(()) => {
                conn.execute_batch("RELEASE SAVEPOINT recovery_reconcile_teams;")
                    .context("Failed to commit team recovery savepoint")?;
            }
            Err(err) => {
                let _ = conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT recovery_reconcile_teams; RELEASE SAVEPOINT recovery_reconcile_teams;",
                );
                return Err(err);
            }
        }
    }

    let summary = if recovered_task_ids.is_empty() && recovered_team_ids.is_empty() {
        if skipped_active_task_ids.is_empty() {
            "未发现需要恢复的中断任务".to_string()
        } else {
            format!(
                "未发现中断任务，跳过 {} 个活跃任务",
                skipped_active_task_ids.len()
            )
        }
    } else {
        format!(
            "已恢复 {} 个中断任务（运行中 {}，排队中 {}）、收敛 {} 个小队状态，跳过 {} 个活跃任务",
            recovered_task_ids.len(),
            recovered_from_running,
            recovered_from_queued,
            recovered_team_ids.len(),
            skipped_active_task_ids.len()
        )
    };

    Ok(RecoveryReport {
        recovered_task_ids,
        recovered_standalone_task_ids,
        recovered_team_ids,
        recovered_paused_team_ids,
        skipped_active_task_ids,
        recovered_from_running,
        recovered_from_queued,
        recovered_at: now,
        summary,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorktreeSkipReason {
    ActiveWorkdir,
    TooRecent { age_secs: u64 },
    NotADirectory,
    SymlinkRefused,
    OutsideRoot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedWorktree {
    pub path: PathBuf,
    pub reason: WorktreeSkipReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeGcReport {
    pub worktrees_root: PathBuf,
    pub dry_run: bool,
    pub min_age_secs: u64,
    pub scanned_count: usize,
    /// Orphan worktrees eligible for removal (populated in both dry-run and real mode).
    pub eligible_orphans: Vec<PathBuf>,
    /// Orphan worktrees actually deleted from disk (always empty when `dry_run == true`).
    pub removed_paths: Vec<PathBuf>,
    pub skipped: Vec<SkippedWorktree>,
    pub estimated_reclaimable_bytes: u64,
    pub reclaimed_bytes: u64,
    pub errors: Vec<String>,
}

/// Scans `worktrees_root` (typically `~/.baton/worktrees/`) and removes
/// orphan worktree directories that are not referenced in `known_active_workdirs`
/// and are at least `min_age_secs` old.
///
/// Supports both flat (`<root>/<worktree>`) and nested project bucket
/// (`<root>/<project-slug>/<worktree>`) directory layouts.
///
/// Security guarantees:
/// - Refuses to operate on filesystem root `/`, single-level system roots,
///   `temp_dir()`, the user's home directory (or ancestors), data_dir itself,
///   or any directory directly containing `.git`.
/// - Never follows symlinks when scanning, sizing, or deleting.
/// - Protects the current process working directory (and its ancestor worktree)
///   even if omitted from `known_active_workdirs`.
/// - Checks nested file/directory modification times when `min_age_secs > 0` so
///   actively edited worktrees are never misclassified as stale.
/// - Every candidate is canonicalized and verified to be strictly contained inside
///   canonicalized `worktrees_root` before deletion.
pub fn scan_and_gc_orphan_worktrees(
    worktrees_root: &Path,
    known_active_workdirs: &HashSet<PathBuf>,
    dry_run: bool,
    min_age_secs: u64,
) -> Result<WorktreeGcReport> {
    let cwd = std::env::current_dir().ok();
    scan_and_gc_orphan_worktrees_with_cwd(
        worktrees_root,
        known_active_workdirs,
        dry_run,
        min_age_secs,
        cwd.as_deref(),
    )
}

/// Same as [`scan_and_gc_orphan_worktrees`], accepting an explicit `current_dir`
/// for deterministic testing of current-working-directory protection.
pub fn scan_and_gc_orphan_worktrees_with_cwd(
    worktrees_root: &Path,
    known_active_workdirs: &HashSet<PathBuf>,
    dry_run: bool,
    min_age_secs: u64,
    current_dir: Option<&Path>,
) -> Result<WorktreeGcReport> {
    let mut report = WorktreeGcReport {
        worktrees_root: worktrees_root.to_path_buf(),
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

    if !worktrees_root.exists() {
        return Ok(report);
    }

    let root_meta = fs::symlink_metadata(worktrees_root)
        .with_context(|| format!("Failed to stat worktrees root: {}", worktrees_root.display()))?;
    if root_meta.file_type().is_symlink() {
        return Err(anyhow!(
            "Refusing to GC worktrees root because it is a symlink: {}",
            worktrees_root.display()
        ));
    }
    if !root_meta.is_dir() {
        return Err(anyhow!(
            "Worktrees root is not a directory: {}",
            worktrees_root.display()
        ));
    }

    let root_canon = fs::canonicalize(worktrees_root)
        .with_context(|| format!("Failed to canonicalize worktrees root: {}", worktrees_root.display()))?;

    validate_safe_gc_root(&root_canon)?;
    report.worktrees_root = root_canon.clone();

    let active_canon: HashSet<PathBuf> = known_active_workdirs
        .iter()
        .filter_map(|p| canonicalize_best_effort(p))
        .collect();
    let cwd_canon = current_dir.and_then(canonicalize_best_effort);

    let now = SystemTime::now();
    let mut top_entries = read_sorted_dir_entries(&root_canon)?;
    top_entries.sort_by_key(|a| a.file_name());

    for entry in top_entries {
        let entry_path = entry.path();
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
            report.scanned_count += 1;
            report.skipped.push(SkippedWorktree {
                path: entry_path,
                reason: WorktreeSkipReason::SymlinkRefused,
            });
            continue;
        }

        if !meta.is_dir() {
            report.scanned_count += 1;
            report.skipped.push(SkippedWorktree {
                path: entry_path,
                reason: WorktreeSkipReason::NotADirectory,
            });
            continue;
        }

        let entry_canon = match verify_strictly_inside_root(&entry_path, &root_canon) {
            Ok(p) => p,
            Err(reason) => {
                report.scanned_count += 1;
                report.skipped.push(SkippedWorktree {
                    path: entry_path,
                    reason,
                });
                continue;
            }
        };

        // If this top-level dir is itself active (exact match, covered by an active parent,
        // or exact CWD), protect it directly.
        let entry_directly_protected = active_canon
            .iter()
            .any(|active| active == &entry_canon || entry_canon.starts_with(active))
            || cwd_canon.as_deref() == Some(entry_canon.as_path());
        if entry_directly_protected {
            report.scanned_count += 1;
            report.skipped.push(SkippedWorktree {
                path: entry_canon,
                reason: WorktreeSkipReason::ActiveWorkdir,
            });
            continue;
        }

        // Decide whether `entry_canon` is a project container (`<root>/<proj-slug>/<wt>`)
        // rather than a direct worktree directory.
        let is_active_ancestor =
            is_strict_active_ancestor(&entry_canon, &active_canon, cwd_canon.as_deref());
        let is_project_container = is_active_ancestor || looks_like_project_container(&entry_canon);

        if is_project_container {
            let mut sub_entries = match read_sorted_dir_entries(&entry_canon) {
                Ok(v) => v,
                Err(e) => {
                    report
                        .errors
                        .push(format!("无法遍历 {}: {}", entry_canon.display(), e));
                    continue;
                }
            };
            sub_entries.sort_by_key(|a| a.file_name());

            let mut removed_any_child = false;
            for sub in sub_entries {
                let removed = evaluate_and_gc_candidate(
                    &sub.path(),
                    &root_canon,
                    &active_canon,
                    cwd_canon.as_deref(),
                    dry_run,
                    min_age_secs,
                    now,
                    &mut report,
                );
                if removed {
                    removed_any_child = true;
                }
            }

            // If we actually deleted orphan children and the project container is now
            // completely empty (and not active), clean up the empty bucket dir.
            if !dry_run && removed_any_child && !is_active_ancestor {
                if let Ok(mut rd) = fs::read_dir(&entry_canon) {
                    if rd.next().is_none()
                        && entry_canon.starts_with(&root_canon)
                        && entry_canon != root_canon
                    {
                        let _ = fs::remove_dir(&entry_canon);
                    }
                }
            }
        } else {
            evaluate_and_gc_candidate(
                &entry_canon,
                &root_canon,
                &active_canon,
                cwd_canon.as_deref(),
                dry_run,
                min_age_secs,
                now,
                &mut report,
            );
        }
    }

    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_and_gc_candidate(
    candidate_path: &Path,
    root_canon: &Path,
    active_canon: &HashSet<PathBuf>,
    cwd_canon: Option<&Path>,
    dry_run: bool,
    min_age_secs: u64,
    now: SystemTime,
    report: &mut WorktreeGcReport,
) -> bool {
    report.scanned_count += 1;

    let meta = match fs::symlink_metadata(candidate_path) {
        Ok(m) => m,
        Err(e) => {
            report
                .errors
                .push(format!("无法读取 {}: {}", candidate_path.display(), e));
            return false;
        }
    };

    if meta.file_type().is_symlink() {
        report.skipped.push(SkippedWorktree {
            path: candidate_path.to_path_buf(),
            reason: WorktreeSkipReason::SymlinkRefused,
        });
        return false;
    }

    if !meta.is_dir() {
        report.skipped.push(SkippedWorktree {
            path: candidate_path.to_path_buf(),
            reason: WorktreeSkipReason::NotADirectory,
        });
        return false;
    }

    let canon = match verify_strictly_inside_root(candidate_path, root_canon) {
        Ok(p) => p,
        Err(reason) => {
            report.skipped.push(SkippedWorktree {
                path: candidate_path.to_path_buf(),
                reason,
            });
            return false;
        }
    };

    // Protect exact match, ancestor, or descendant of any known active workdir,
    // plus any directory equal to or containing the current process working directory.
    if is_candidate_protected(&canon, active_canon, cwd_canon) {
        report.skipped.push(SkippedWorktree {
            path: canon,
            reason: WorktreeSkipReason::ActiveWorkdir,
        });
        return false;
    }

    let size_bytes = match inspect_candidate_age_and_size(&canon, &meta, min_age_secs, now) {
        CandidateInspection::TooRecent { age_secs } => {
            report.skipped.push(SkippedWorktree {
                path: canon,
                reason: WorktreeSkipReason::TooRecent { age_secs },
            });
            return false;
        }
        CandidateInspection::Eligible { size_bytes } => size_bytes,
    };

    report.estimated_reclaimable_bytes = report
        .estimated_reclaimable_bytes
        .saturating_add(size_bytes);
    report.eligible_orphans.push(canon.clone());

    if dry_run {
        return false;
    }

    // Final safety assertion right before removal.
    if !canon.starts_with(root_canon) || canon == root_canon {
        report.skipped.push(SkippedWorktree {
            path: canon,
            reason: WorktreeSkipReason::OutsideRoot,
        });
        return false;
    }

    match fs::remove_dir_all(&canon) {
        Ok(()) => {
            report.removed_paths.push(canon);
            report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(size_bytes);
            true
        }
        Err(e) => {
            report
                .errors
                .push(format!("删除孤儿目录 {} 失败: {}", canon.display(), e));
            false
        }
    }
}

fn is_candidate_protected(
    canon: &Path,
    active_canon: &HashSet<PathBuf>,
    cwd_canon: Option<&Path>,
) -> bool {
    if active_canon
        .iter()
        .any(|active| active == canon || active.starts_with(canon) || canon.starts_with(active))
    {
        return true;
    }
    if let Some(cwd) = cwd_canon {
        if cwd == canon || cwd.starts_with(canon) {
            return true;
        }
    }
    false
}

fn is_strict_active_ancestor(
    dir_canon: &Path,
    active_canon: &HashSet<PathBuf>,
    cwd_canon: Option<&Path>,
) -> bool {
    if active_canon
        .iter()
        .any(|active| active.starts_with(dir_canon) && active != dir_canon)
    {
        return true;
    }
    if let Some(cwd) = cwd_canon {
        if cwd.starts_with(dir_canon) && cwd != dir_canon {
            return true;
        }
    }
    false
}

fn validate_safe_gc_root(root_canon: &Path) -> Result<()> {
    if root_canon.parent().is_none() {
        return Err(anyhow!(
            "Refusing to run worktree GC on filesystem root: {}",
            root_canon.display()
        ));
    }

    // Refuse top-level system directories like `/tmp`, `/var`, `/Users`, `/home`, `/etc`.
    if root_canon.parent().and_then(|p| p.parent()).is_none() {
        return Err(anyhow!(
            "Refusing to run worktree GC on top-level directory: {}",
            root_canon.display()
        ));
    }

    let tmp_dir = std::env::temp_dir();
    let tmp_canon = fs::canonicalize(&tmp_dir).unwrap_or(tmp_dir);
    if root_canon == tmp_canon {
        return Err(anyhow!(
            "Refusing to run worktree GC directly on temp directory: {}",
            root_canon.display()
        ));
    }

    if let Some(home) = dirs::home_dir() {
        let home_canon = fs::canonicalize(&home).unwrap_or(home);
        if root_canon == home_canon || home_canon.starts_with(root_canon) {
            return Err(anyhow!(
                "Refusing to run worktree GC on home directory or its ancestor: {}",
                root_canon.display()
            ));
        }
    }

    for protected_root in [crate::models::data_dir(), crate::models::legacy_data_dir()] {
        let protected_canon = fs::canonicalize(&protected_root)
            .unwrap_or_else(|_| normalize_lexical(&protected_root));
        if root_canon == protected_canon {
            return Err(anyhow!(
                "Refusing to run worktree GC directly on application data directory: {}",
                root_canon.display()
            ));
        }
    }

    if root_canon.join(".git").exists() {
        return Err(anyhow!(
            "Refusing to run worktree GC on a Git repository/worktree directory: {}",
            root_canon.display()
        ));
    }

    Ok(())
}

enum CandidateInspection {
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

/// Evaluates effective recency across the entire non-symlink subtree while computing
/// reclaimable size in a single pass. If `min_age_secs > 0` and any file or subdirectory
/// inside `dir` was modified more recently than `min_age_secs`, short-circuits with `TooRecent`.
fn inspect_candidate_age_and_size(
    dir: &Path,
    dir_meta: &fs::Metadata,
    min_age_secs: u64,
    now: SystemTime,
) -> CandidateInspection {
    if min_age_secs > 0 {
        let top_age = mtime_age_secs(dir_meta, now);
        if top_age < min_age_secs {
            return CandidateInspection::TooRecent { age_secs: top_age };
        }
    }

    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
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
                let entry_age = mtime_age_secs(&meta, now);
                if entry_age < min_age_secs {
                    return CandidateInspection::TooRecent {
                        age_secs: entry_age,
                    };
                }
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }

    CandidateInspection::Eligible { size_bytes: total }
}

fn verify_strictly_inside_root(
    candidate: &Path,
    root_canon: &Path,
) -> std::result::Result<PathBuf, WorktreeSkipReason> {
    let canon = fs::canonicalize(candidate).map_err(|_| WorktreeSkipReason::OutsideRoot)?;
    if canon.starts_with(root_canon) && canon != root_canon {
        Ok(canon)
    } else {
        Err(WorktreeSkipReason::OutsideRoot)
    }
}

fn looks_like_project_container(dir: &Path) -> bool {
    // A git worktree directly contains a `.git` file/dir; a project bucket does not.
    if dir.join(".git").exists() {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&p) {
            if !meta.file_type().is_symlink() && meta.is_dir() && p.join(".git").exists() {
                return true;
            }
        }
    }
    false
}

fn read_sorted_dir_entries(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("Failed to read dir {}", dir.display()))?
    {
        out.push(entry?);
    }
    Ok(out)
}

/// Resolves symlinks on the deepest existing ancestor even when leaf components do not
/// exist yet (e.g. macOS `/var/folders/.../pending-wt`), and filters out empty or root paths.
fn canonicalize_best_effort(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let resolved = if let Ok(canon) = fs::canonicalize(path) {
        canon
    } else {
        let normalized = normalize_lexical(path);
        let mut cursor = normalized.as_path();
        let mut suffix: Vec<std::ffi::OsString> = Vec::new();
        let mut base = None;
        loop {
            if let Ok(canon) = fs::canonicalize(cursor) {
                base = Some(canon);
                break;
            }
            match (cursor.file_name(), cursor.parent()) {
                (Some(name), Some(parent)) if !parent.as_os_str().is_empty() => {
                    suffix.push(name.to_os_string());
                    cursor = parent;
                }
                _ => break,
            }
        }
        if let Some(mut resolved_base) = base {
            for part in suffix.into_iter().rev() {
                resolved_base.push(part);
            }
            resolved_base
        } else {
            normalized
        }
    };
    if resolved.as_os_str().is_empty() || resolved.parent().is_none() {
        return None;
    }
    Some(resolved)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}
