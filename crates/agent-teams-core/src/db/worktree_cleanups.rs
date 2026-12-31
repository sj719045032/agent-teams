//! Persistent background worktree cleanup job queue (`pending_worktree_cleanups`, schema v23).

use super::Database;
use crate::models::{PendingWorktreeCleanupJob, WorktreeCleanupJobStatus};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};

fn map_cleanup_job_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PendingWorktreeCleanupJob> {
    let owner_raw: String = row.get(6)?;
    let member_raw: String = row.get(7)?;
    let labels_raw: String = row.get(8)?;
    let status_raw: String = row.get(9)?;
    Ok(PendingWorktreeCleanupJob {
        id: row.get(0)?,
        project_id: row.get(1)?,
        team_id: row.get(2)?,
        workdir: row.get(3)?,
        branch_name: row.get(4)?,
        base_branch: row.get(5)?,
        owner_task_ids: serde_json::from_str(&owner_raw).unwrap_or_default(),
        member_task_ids: serde_json::from_str(&member_raw).unwrap_or_default(),
        member_labels: serde_json::from_str(&labels_raw).unwrap_or_default(),
        status: WorktreeCleanupJobStatus::parse(&status_raw),
        reason: row.get(10)?,
        attempts: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

/// Inserts a batch of [`PendingWorktreeCleanupJob`] rows inside an existing SQLite connection /
/// transaction, skipping any job whose `(workdir, branch_name)` already has an active (`pending`
/// or `running`) entry so repeated triggers never duplicate disk cleanup operations while still
/// allowing distinct feature branches sharing `project.path` (`ISOLATION_MAIN_BRANCH`) to queue
/// independently.
pub(super) fn enqueue_worktree_cleanup_jobs_in_tx(
    conn: &Connection,
    jobs: &[PendingWorktreeCleanupJob],
) -> Result<usize> {
    let mut inserted = 0usize;
    let pending = WorktreeCleanupJobStatus::Pending.as_str();
    let running = WorktreeCleanupJobStatus::Running.as_str();

    for job in jobs {
        let existing: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pending_worktree_cleanups
             WHERE workdir = ?1
               AND COALESCE(branch_name, '') = COALESCE(?2, '')
               AND status IN (?3, ?4)",
            params![job.workdir, job.branch_name, pending, running],
            |r| r.get(0),
        )?;
        if existing > 0 {
            continue;
        }
        let owner_json =
            serde_json::to_string(&job.owner_task_ids).unwrap_or_else(|_| "[]".to_string());
        let member_json =
            serde_json::to_string(&job.member_task_ids).unwrap_or_else(|_| "[]".to_string());
        let labels_json =
            serde_json::to_string(&job.member_labels).unwrap_or_else(|_| "[]".to_string());
        conn.execute(
            "INSERT INTO pending_worktree_cleanups (
                id, project_id, team_id, workdir, branch_name, base_branch,
                owner_task_ids_json, member_task_ids_json, member_labels_json,
                status, reason, attempts, created_at, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14
             )",
            params![
                job.id,
                job.project_id,
                job.team_id,
                job.workdir,
                job.branch_name,
                job.base_branch,
                owner_json,
                member_json,
                labels_json,
                job.status.as_str(),
                job.reason,
                job.attempts,
                job.created_at,
                job.updated_at,
            ],
        )?;
        inserted += 1;
    }

    Ok(inserted)
}

impl Database {
    /// Atomically enqueues one or more worktree cleanup jobs inside a savepoint.
    pub fn enqueue_worktree_cleanup_jobs(
        &self,
        jobs: &[PendingWorktreeCleanupJob],
    ) -> Result<usize> {
        if jobs.is_empty() {
            return Ok(0);
        }
        let conn = self.lock_conn();
        conn.execute_batch("SAVEPOINT enqueue_wt_cleanups;")?;
        let res = enqueue_worktree_cleanup_jobs_in_tx(&conn, jobs);
        match res {
            Ok(n) => {
                conn.execute_batch("RELEASE SAVEPOINT enqueue_wt_cleanups;")?;
                Ok(n)
            }
            Err(err) => {
                let _ = conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT enqueue_wt_cleanups; RELEASE SAVEPOINT enqueue_wt_cleanups;",
                );
                Err(err)
            }
        }
    }

    /// Atomically claims the oldest `pending` cleanup job, transitioning it to `running`
    /// and incrementing `attempts`.
    pub fn claim_next_pending_worktree_cleanup(
        &self,
    ) -> Result<Option<PendingWorktreeCleanupJob>> {
        let conn = self.lock_conn();
        let pending = WorktreeCleanupJobStatus::Pending.as_str();
        let running = WorktreeCleanupJobStatus::Running.as_str();
        let next_opt: Option<PendingWorktreeCleanupJob> = conn
            .query_row(
                "SELECT id, project_id, team_id, workdir, branch_name, base_branch,
                        owner_task_ids_json, member_task_ids_json, member_labels_json,
                        status, reason, attempts, created_at, updated_at
                 FROM pending_worktree_cleanups
                 WHERE status = ?1
                 ORDER BY created_at ASC, id ASC
                 LIMIT 1",
                params![pending],
                map_cleanup_job_row,
            )
            .optional()?;
        let Some(mut job) = next_opt else {
            return Ok(None);
        };
        let now = Utc::now().timestamp_millis();
        let updated = conn.execute(
            "UPDATE pending_worktree_cleanups
             SET status = ?1, attempts = attempts + 1, updated_at = ?2
             WHERE id = ?3 AND status = ?4",
            params![running, now, job.id, pending],
        )?;
        if updated == 0 {
            return Ok(None);
        }
        job.status = WorktreeCleanupJobStatus::Running;
        job.attempts += 1;
        job.updated_at = now;
        Ok(Some(job))
    }

    /// Resets any jobs left in `running` state after an abnormal exit / crash back to `pending`
    /// so startup recovery automatically resumes worktree cleanup.
    pub fn reset_running_worktree_cleanups_on_startup(&self) -> Result<usize> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let affected = conn.execute(
            "UPDATE pending_worktree_cleanups
             SET status = ?1, updated_at = ?2
             WHERE status = ?3",
            params![
                WorktreeCleanupJobStatus::Pending.as_str(),
                now,
                WorktreeCleanupJobStatus::Running.as_str(),
            ],
        )?;
        Ok(affected)
    }

    /// Cancels all `pending` cleanup jobs associated with `team_id` (used by `restore_team`
    /// to eliminate race windows with background cleanup).
    pub fn cancel_pending_worktree_cleanups_for_team(&self, team_id: &str) -> Result<usize> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        let affected = conn.execute(
            "UPDATE pending_worktree_cleanups
             SET status = ?1, reason = ?2, updated_at = ?3
             WHERE team_id = ?4 AND status = ?5",
            params![
                WorktreeCleanupJobStatus::Cancelled.as_str(),
                "team_restored",
                now,
                team_id,
                WorktreeCleanupJobStatus::Pending.as_str(),
            ],
        )?;
        Ok(affected)
    }

    /// Marks a claimed cleanup job with its terminal [`WorktreeCleanupJobStatus`] and optional reason.
    pub fn finish_worktree_cleanup_job(
        &self,
        id: &str,
        status: WorktreeCleanupJobStatus,
        reason: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE pending_worktree_cleanups
             SET status = ?1, reason = ?2, updated_at = ?3
             WHERE id = ?4",
            params![status.as_str(), reason, now, id],
        )?;
        Ok(())
    }

    /// Lists all cleanup jobs associated with `team_id` (ordered oldest first).
    pub fn list_worktree_cleanup_jobs_for_team(
        &self,
        team_id: &str,
    ) -> Result<Vec<PendingWorktreeCleanupJob>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, project_id, team_id, workdir, branch_name, base_branch,
                    owner_task_ids_json, member_task_ids_json, member_labels_json,
                    status, reason, attempts, created_at, updated_at
             FROM pending_worktree_cleanups
             WHERE team_id = ?1
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![team_id], map_cleanup_job_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Counts jobs currently in `pending` state.
    pub fn count_pending_worktree_cleanups(&self) -> Result<i64> {
        let conn = self.lock_conn();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pending_worktree_cleanups WHERE status = ?1",
            params![WorktreeCleanupJobStatus::Pending.as_str()],
            |r| r.get(0),
        )?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn make_job(
        id: &str,
        team_id: Option<&str>,
        workdir: &str,
        branch_name: Option<&str>,
        status: WorktreeCleanupJobStatus,
        created_at: i64,
    ) -> PendingWorktreeCleanupJob {
        PendingWorktreeCleanupJob {
            id: id.to_string(),
            project_id: "proj-1".to_string(),
            team_id: team_id.map(str::to_string),
            workdir: workdir.to_string(),
            branch_name: branch_name.map(str::to_string),
            base_branch: Some("main".to_string()),
            owner_task_ids: vec!["task-1".to_string()],
            member_task_ids: vec!["task-1".to_string()],
            member_labels: vec!["@coder".to_string()],
            status,
            reason: Some("team_disband".to_string()),
            attempts: 0,
            created_at,
            updated_at: created_at,
        }
    }

    #[test]
    fn test_worktree_cleanup_queue_dedup_fifo_cancel_and_crash_reset() {
        let tmp_dir = std::env::temp_dir().join(format!("baton-wt-queue-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let db = Database::open(tmp_dir.join("data.db")).unwrap();

        // 1. Identical (workdir, branch_name) is deduplicated, while distinct branch_name
        //    sharing the same project.path (`ISOLATION_MAIN_BRANCH`) is allowed.
        let inserted = db
            .enqueue_worktree_cleanup_jobs(&[
                make_job(
                    "j-1",
                    Some("team-a"),
                    "/tmp/repo",
                    Some("feat/a"),
                    WorktreeCleanupJobStatus::Pending,
                    100,
                ),
                make_job(
                    "j-1-dup",
                    Some("team-a"),
                    "/tmp/repo",
                    Some("feat/a"),
                    WorktreeCleanupJobStatus::Pending,
                    101,
                ),
                make_job(
                    "j-2",
                    Some("team-b"),
                    "/tmp/repo",
                    Some("feat/b"),
                    WorktreeCleanupJobStatus::Pending,
                    102,
                ),
            ])
            .unwrap();
        assert_eq!(inserted, 2);
        assert_eq!(db.count_pending_worktree_cleanups().unwrap(), 2);

        // 2. Claiming returns oldest pending job first and increments attempts.
        let claimed = db.claim_next_pending_worktree_cleanup().unwrap().unwrap();
        assert_eq!(claimed.id, "j-1");
        assert_eq!(claimed.status, WorktreeCleanupJobStatus::Running);
        assert_eq!(claimed.attempts, 1);

        // 3. Team restore cancels only pending jobs for that team.
        let cancelled = db
            .cancel_pending_worktree_cleanups_for_team("team-b")
            .unwrap();
        assert_eq!(cancelled, 1);
        assert_eq!(db.count_pending_worktree_cleanups().unwrap(), 0);
        let team_b_jobs = db.list_worktree_cleanup_jobs_for_team("team-b").unwrap();
        assert_eq!(team_b_jobs[0].status, WorktreeCleanupJobStatus::Cancelled);

        // 4. Crash recovery resets running jobs back to pending so they can be re-claimed.
        let reset = db.reset_running_worktree_cleanups_on_startup().unwrap();
        assert_eq!(reset, 1);
        let reclaimed = db.claim_next_pending_worktree_cleanup().unwrap().unwrap();
        assert_eq!(reclaimed.id, "j-1");
        assert_eq!(reclaimed.attempts, 2);

        db.finish_worktree_cleanup_job("j-1", WorktreeCleanupJobStatus::Done, None)
            .unwrap();
        assert!(db.claim_next_pending_worktree_cleanup().unwrap().is_none());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
