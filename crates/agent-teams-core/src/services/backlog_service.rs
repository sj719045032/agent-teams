//! Project-scoped committed backlog ledger service (`BacklogService`).
//!
//! Enforces strict anti-noise & first-class state-machine invariants (`AGENTS.md §1.2, §1.8`):
//! - Only explicitly user-committed items may enter the ledger (MCP creations MUST carry a
//!   non-empty `user_commitment` rationale; duplicate open titles in the same project are rejected).
//! - Lifecycle transitions strictly follow `BacklogStatus::can_transition_to`.
//! - Independently composed with `Arc<Database>` and `Arc<dyn HostBridge>` (never adds new
//!   business logic onto `impl Orchestrator`).

use crate::db::Database;
use crate::host::{emit_serialized, HostBridge};
use crate::models::{BacklogItem, BacklogPriority, BacklogStatus};
use anyhow::{anyhow, bail, Result};
use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;

const MIN_COMMITMENT_CHARS: usize = 4;
const MAX_TITLE_CHARS: usize = 140;
const MAX_DESCRIPTION_CHARS: usize = 2000;
const MAX_COMMITMENT_CHARS: usize = 400;

/// Origin of a backlog item creation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BacklogCreateSource {
    /// Initiated by Master MCP (`create_backlog_item`): MUST carry explicit `user_commitment`.
    MasterMcp,
    /// Initiated directly by the user in the UI: commitment defaults to `"用户手动录入"`.
    UserUi,
}

#[derive(Debug, Clone)]
pub struct CreateBacklogRequest {
    pub project: String,
    pub title: String,
    pub description: String,
    pub priority: BacklogPriority,
    pub user_commitment: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateBacklogRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<BacklogStatus>,
    pub priority: Option<BacklogPriority>,
    pub user_commitment: Option<String>,
    pub linked_task_id: Option<Option<String>>,
    pub linked_team_id: Option<Option<String>>,
    pub linked_workflow_run_id: Option<Option<String>>,
    pub sort_order: Option<i64>,
}

pub struct BacklogService {
    db: Arc<Database>,
    host: Arc<dyn HostBridge>,
}

impl BacklogService {
    pub fn new(db: Arc<Database>, host: Arc<dyn HostBridge>) -> Self {
        Self { db, host }
    }

    pub fn emit_backlog_changed(&self) {
        if let Ok(items) = self.db.list_backlog_items(None, None, true) {
            emit_serialized(self.host.as_ref(), "backlog-updated", &items);
        }
    }

    /// Resolves a project identifier (ID or case-insensitive name) to a persisted `Project`.
    fn resolve_project(&self, project_key: &str) -> Result<crate::models::Project> {
        let trimmed = project_key.trim();
        if trimmed.is_empty() {
            bail!("项目标识不能为空：请指定待办项所属的已接入项目。");
        }
        self.db
            .find_project_by_name_or_id(trimmed)?
            .ok_or_else(|| anyhow!("找不到项目「{}」", trimmed))
    }

    /// Resolves a backlog item ID (exact UUID or >=6 char unique prefix).
    pub fn resolve_item_id(&self, raw: &str) -> Result<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            bail!("待办项 ID 不能为空");
        }
        if let Some(exact) = self.db.get_backlog_item(trimmed)? {
            return Ok(exact.id);
        }
        if trimmed.len() >= 6 {
            let all = self.db.list_backlog_items(None, None, true)?;
            let matches: Vec<String> = all
                .into_iter()
                .filter(|item| item.id.starts_with(trimmed))
                .map(|item| item.id)
                .collect();
            if matches.len() == 1 {
                return Ok(matches[0].clone());
            }
            if matches.len() > 1 {
                bail!("待办项前缀「{}」匹配到多个条目，请提供更长前缀", trimmed);
            }
        }
        Err(anyhow!("找不到待办项「{}」", trimmed))
    }

    /// Creates a committed project backlog item with strict anti-noise validation.
    pub fn create_item(
        &self,
        req: CreateBacklogRequest,
        source: BacklogCreateSource,
    ) -> Result<BacklogItem> {
        let project = self.resolve_project(&req.project)?;

        let title: String = req.title.trim().chars().take(MAX_TITLE_CHARS).collect();
        if title.chars().count() < 2 {
            bail!("待办标题至少需要 2 个字符");
        }

        let commitment_raw = req.user_commitment.trim();
        let user_commitment: String = match source {
            BacklogCreateSource::MasterMcp => {
                if commitment_raw.chars().count() < MIN_COMMITMENT_CHARS {
                    bail!(
                        "防噪音守卫：项目待办账本仅允许写入用户明确拍板的事项，必须填写不少于 {} 字的 user_commitment 拍板依据。",
                        MIN_COMMITMENT_CHARS
                    );
                }
                commitment_raw.chars().take(MAX_COMMITMENT_CHARS).collect()
            }
            BacklogCreateSource::UserUi => {
                if commitment_raw.is_empty() {
                    "用户手动录入".to_string()
                } else {
                    commitment_raw.chars().take(MAX_COMMITMENT_CHARS).collect()
                }
            }
        };

        // Anti-noise deduplication: reject duplicate open item with the same title in the same project
        if let Some(existing) = self.db.find_open_backlog_item_by_title(&project.id, &title)? {
            bail!(
                "项目「{}」已存在同名未完成待办《{}》(ID: {})，请直接更新现有条目以免重复。",
                project.name,
                existing.title,
                existing.id
            );
        }

        let now = Utc::now().timestamp_millis();
        let item = BacklogItem {
            id: Uuid::new_v4().to_string(),
            project_id: project.id,
            project_name: project.name,
            title,
            description: req
                .description
                .trim()
                .chars()
                .take(MAX_DESCRIPTION_CHARS)
                .collect(),
            status: BacklogStatus::Pending,
            priority: req.priority,
            user_commitment,
            linked_task_id: None,
            linked_team_id: None,
            linked_workflow_run_id: None,
            sort_order: req.sort_order,
            created_at: now,
            updated_at: now,
            completed_at: None,
        };

        self.db.insert_backlog_item(&item)?;
        self.emit_backlog_changed();
        Ok(item)
    }

    pub fn get_item(&self, item_id: &str) -> Result<Option<BacklogItem>> {
        let trimmed = item_id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if let Some(exact) = self.db.get_backlog_item(trimmed)? {
            return Ok(Some(exact));
        }
        match self.resolve_item_id(trimmed) {
            Ok(resolved) => self.db.get_backlog_item(&resolved),
            Err(_) => Ok(None),
        }
    }

    pub fn list_items(
        &self,
        project_filter: Option<&str>,
        status: Option<BacklogStatus>,
        include_closed: bool,
    ) -> Result<Vec<BacklogItem>> {
        let resolved_project_id = match project_filter.map(str::trim).filter(|s| !s.is_empty()) {
            Some(key) => {
                let id = self
                    .db
                    .find_project_by_name_or_id(key)?
                    .map(|p| p.id)
                    .unwrap_or_else(|| key.to_string());
                Some(id)
            }
            None => None,
        };
        self.db
            .list_backlog_items(resolved_project_id.as_deref(), status, include_closed)
    }

    pub fn update_item(&self, item_id: &str, req: UpdateBacklogRequest) -> Result<BacklogItem> {
        let resolved_id = self.resolve_item_id(item_id)?;
        let mut item = self
            .db
            .get_backlog_item(&resolved_id)?
            .ok_or_else(|| anyhow!("找不到待办项「{}」", resolved_id))?;

        let was_open = item.status.is_open();
        let mut title_changed = false;

        if let Some(next_status) = req.status {
            if !item.status.can_transition_to(next_status) {
                bail!(
                    "非法的待办状态流转：不能直接从「{}」切换到「{}」",
                    item.status.as_str(),
                    next_status.as_str()
                );
            }
            item.status = next_status;
            if next_status == BacklogStatus::Done {
                if item.completed_at.is_none() {
                    item.completed_at = Some(Utc::now().timestamp_millis());
                }
            } else if next_status.is_open() {
                item.completed_at = None;
            }
        }

        if let Some(raw_title) = req.title {
            let trimmed: String = raw_title.trim().chars().take(MAX_TITLE_CHARS).collect();
            if trimmed.chars().count() < 2 {
                bail!("待办标题至少需要 2 个字符");
            }
            if !trimmed.eq_ignore_ascii_case(&item.title) {
                title_changed = true;
            }
            item.title = trimmed;
        }

        // Anti-noise deduplication guard: covers BOTH renaming an open item AND reopening a
        // previously closed (`done`/`cancelled`) item when another open item already shares its title.
        if item.status.is_open() && (!was_open || title_changed) {
            if let Some(dup) = self
                .db
                .find_open_backlog_item_by_title(&item.project_id, &item.title)?
            {
                if dup.id != item.id {
                    bail!(
                        "项目「{}」已存在同名未完成待办《{}》",
                        item.project_name,
                        dup.title
                    );
                }
            }
        }

        if let Some(desc) = req.description {
            item.description = desc.trim().chars().take(MAX_DESCRIPTION_CHARS).collect();
        }
        if let Some(priority) = req.priority {
            item.priority = priority;
        }
        if let Some(commitment) = req.user_commitment {
            let trimmed = commitment.trim();
            if !trimmed.is_empty() {
                item.user_commitment = trimmed.chars().take(MAX_COMMITMENT_CHARS).collect();
            }
        }
        if let Some(linked_task) = req.linked_task_id {
            item.linked_task_id = linked_task
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
        if let Some(linked_team) = req.linked_team_id {
            item.linked_team_id = linked_team
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
        if let Some(linked_wf) = req.linked_workflow_run_id {
            item.linked_workflow_run_id = linked_wf
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
        if let Some(sort_order) = req.sort_order {
            item.sort_order = sort_order;
        }

        item.updated_at = Utc::now().timestamp_millis();
        self.db.update_backlog_item(&item)?;
        self.emit_backlog_changed();
        Ok(item)
    }

    pub fn delete_item(&self, item_id: &str) -> Result<bool> {
        let resolved_id = self.resolve_item_id(item_id)?;
        let deleted = self.db.delete_backlog_item(&resolved_id)?;
        if deleted {
            self.emit_backlog_changed();
        }
        Ok(deleted)
    }

    /// Links a dispatched task/team/workflow to an existing backlog item and automatically
    /// advances `Pending` -> `InProgress`.
    pub fn link_execution_and_start(
        &self,
        item_id: &str,
        task_id: Option<&str>,
        team_id: Option<&str>,
        workflow_run_id: Option<&str>,
    ) -> Result<BacklogItem> {
        let resolved_id = self.resolve_item_id(item_id)?;
        let existing = self
            .db
            .get_backlog_item(&resolved_id)?
            .ok_or_else(|| anyhow!("找不到待办项「{}」", resolved_id))?;

        let next_status = if existing.status == BacklogStatus::Pending
            || existing.status == BacklogStatus::Blocked
        {
            Some(BacklogStatus::InProgress)
        } else {
            None
        };

        self.update_item(
            &resolved_id,
            UpdateBacklogRequest {
                status: next_status,
                linked_task_id: task_id.map(|s| Some(s.to_string())),
                linked_team_id: team_id.map(|s| Some(s.to_string())),
                linked_workflow_run_id: workflow_run_id.map(|s| Some(s.to_string())),
                ..Default::default()
            },
        )
    }

    /// Marks any `InProgress` backlog item(s) linked to a successfully delivered task or team
    /// as `Done` (called after verified merge or PR creation).
    pub fn complete_items_for_delivered_entity(
        &self,
        task_id: Option<&str>,
        team_id: Option<&str>,
    ) -> Vec<BacklogItem> {
        let Ok(linked) = self.db.list_backlog_items_by_linked_entity(task_id, team_id) else {
            return Vec::new();
        };
        let mut completed = Vec::new();
        for item in linked {
            if item.status == BacklogStatus::InProgress {
                if let Ok(updated) = self.update_item(
                    &item.id,
                    UpdateBacklogRequest {
                        status: Some(BacklogStatus::Done),
                        ..Default::default()
                    },
                ) {
                    completed.push(updated);
                }
            }
        }
        completed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::NoopHostBridge;
    use crate::models::{DeliveryPolicy, Project};

    fn setup_service() -> (std::path::PathBuf, Arc<Database>, BacklogService) {
        let dir = std::env::temp_dir().join(format!("baton-backlog-svc-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(dir.join("data.db")).unwrap());
        let now = Utc::now().timestamp_millis();
        db.upsert_project(&Project {
            id: "proj-bl".into(),
            name: "agent-teams".into(),
            path: dir.to_string_lossy().to_string(),
            description: String::new(),
            default_mode: "auto".into(),
            init_script: None,
            default_instructions: String::new(),
            kind: "user".into(),
            verify_command: None,
            delivery_policy: DeliveryPolicy::KeepWorktreeForReview,
            autonomy_override: None,
            created_at: now,
        })
        .unwrap();
        let svc = BacklogService::new(Arc::clone(&db), Arc::new(NoopHostBridge));
        (dir, db, svc)
    }

    #[test]
    fn test_anti_noise_rejects_empty_commitment_from_mcp_and_duplicate_open_titles() {
        let (dir, _db, svc) = setup_service();

        // 1. MCP creation without explicit user commitment MUST be rejected
        let err = svc
            .create_item(
                CreateBacklogRequest {
                    project: "agent-teams".into(),
                    title: "实现项目级待办账本".into(),
                    description: String::new(),
                    priority: BacklogPriority::P0,
                    user_commitment: "  ".into(),
                    sort_order: 0,
                },
                BacklogCreateSource::MasterMcp,
            )
            .unwrap_err();
        assert!(err.to_string().contains("user_commitment"));

        // 2. Valid user commitment succeeds
        let item = svc
            .create_item(
                CreateBacklogRequest {
                    project: "agent-teams".into(),
                    title: "实现项目级待办账本".into(),
                    description: "支持持久化与状态流转".into(),
                    priority: BacklogPriority::P0,
                    user_commitment: "用户拍板：本周落地项目待办防断档".into(),
                    sort_order: 0,
                },
                BacklogCreateSource::MasterMcp,
            )
            .unwrap();
        assert_eq!(item.status, BacklogStatus::Pending);
        assert_eq!(item.priority, BacklogPriority::P0);
        assert_eq!(item.project_name, "agent-teams");

        // 3. Duplicate open title in the same project is rejected
        let dup_err = svc
            .create_item(
                CreateBacklogRequest {
                    project: "proj-bl".into(),
                    title: "  实现项目级待办账本 ".into(),
                    description: String::new(),
                    priority: BacklogPriority::P1,
                    user_commitment: "用户再次提及".into(),
                    sort_order: 0,
                },
                BacklogCreateSource::MasterMcp,
            )
            .unwrap_err();
        assert!(dup_err.to_string().contains("已存在同名未完成待办"));

        // 4. UI creation fills default commitment cleanly
        let ui_item = svc
            .create_item(
                CreateBacklogRequest {
                    project: "proj-bl".into(),
                    title: "动态补挂续推目标".into(),
                    description: String::new(),
                    priority: BacklogPriority::P1,
                    user_commitment: String::new(),
                    sort_order: 1,
                },
                BacklogCreateSource::UserUi,
            )
            .unwrap();
        assert_eq!(ui_item.user_commitment, "用户手动录入");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_backlog_state_machine_priority_ordering_and_delivery_auto_complete() {
        let (dir, _db, svc) = setup_service();

        let p2 = svc
            .create_item(
                CreateBacklogRequest {
                    project: "agent-teams".into(),
                    title: "低优先级文档清理".into(),
                    description: String::new(),
                    priority: BacklogPriority::P2,
                    user_commitment: "用户确认：有空再做".into(),
                    sort_order: 0,
                },
                BacklogCreateSource::MasterMcp,
            )
            .unwrap();
        let p0 = svc
            .create_item(
                CreateBacklogRequest {
                    project: "agent-teams".into(),
                    title: "核心动态续推".into(),
                    description: String::new(),
                    priority: BacklogPriority::P0,
                    user_commitment: "用户拍板：高优落地".into(),
                    sort_order: 0,
                },
                BacklogCreateSource::MasterMcp,
            )
            .unwrap();

        // Priority ordering: P0 before P2
        let open = svc.list_items(Some("agent-teams"), None, false).unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(open[0].id, p0.id);
        assert_eq!(open[1].id, p2.id);

        // Link execution starts item (Pending -> InProgress)
        let started = svc
            .link_execution_and_start(&p0.id[..8], Some("task-123"), None, None)
            .unwrap();
        assert_eq!(started.status, BacklogStatus::InProgress);
        assert_eq!(started.linked_task_id.as_deref(), Some("task-123"));

        // Auto-complete on delivery transitions InProgress -> Done with completed_at
        let completed = svc.complete_items_for_delivered_entity(Some("task-123"), None);
        assert_eq!(completed.len(), 1);
        assert_eq!(completed[0].status, BacklogStatus::Done);
        assert!(completed[0].completed_at.is_some());

        // Done -> Cancelled directly is rejected by state machine
        let bad_transition = svc.update_item(
            &p0.id,
            UpdateBacklogRequest {
                status: Some(BacklogStatus::Cancelled),
                ..Default::default()
            },
        );
        assert!(bad_transition.is_err());

        // Done -> Pending (reopen) clears completed_at
        let reopened = svc
            .update_item(
                &p0.id,
                UpdateBacklogRequest {
                    status: Some(BacklogStatus::Pending),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(reopened.status, BacklogStatus::Pending);
        assert!(reopened.completed_at.is_none());

        // Cancelled -> Done directly is rejected
        svc.update_item(
            &p2.id,
            UpdateBacklogRequest {
                status: Some(BacklogStatus::Cancelled),
                ..Default::default()
            },
        )
        .unwrap();
        let bad_cancel_to_done = svc.update_item(
            &p2.id,
            UpdateBacklogRequest {
                status: Some(BacklogStatus::Done),
                ..Default::default()
            },
        );
        assert!(bad_cancel_to_done.is_err());

        // Open listing hides cancelled items; include_closed shows them
        assert_eq!(svc.list_items(None, None, false).unwrap().len(), 1);
        assert_eq!(svc.list_items(None, None, true).unwrap().len(), 2);

        // Regression test (P2-5): reopening a closed item whose title duplicates an existing
        // open item in the same project MUST be rejected by anti-noise deduplication.
        let p2_replacement = svc
            .create_item(
                CreateBacklogRequest {
                    project: "agent-teams".into(),
                    title: "低优先级文档清理".into(),
                    description: String::new(),
                    priority: BacklogPriority::P1,
                    user_commitment: "用户重新拍板：再次纳入待办".into(),
                    sort_order: 0,
                },
                BacklogCreateSource::MasterMcp,
            )
            .unwrap();
        assert_eq!(p2_replacement.status, BacklogStatus::Pending);
        let reopen_dup_err = svc
            .update_item(
                &p2.id,
                UpdateBacklogRequest {
                    status: Some(BacklogStatus::Pending),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(reopen_dup_err.to_string().contains("已存在同名未完成待办"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
