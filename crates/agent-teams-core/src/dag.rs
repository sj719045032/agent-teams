use crate::models::{TaskStatus, WorkflowStepKind};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Conditional predicate governing whether a downstream DAG edge activates once its
/// upstream task reaches `done`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DagEdgeCondition {
    /// Always activate once the upstream task completes (`done`).
    #[default]
    Always,
    /// Activate only when the upstream task produced code changes
    /// (`diff_files_count > 0` or non-empty `changed_files`).
    OnlyIfHasChanges,
    /// Activate only when the upstream audit/review summary reports blocking findings
    /// (e.g., P0/P1/blocker/critical/fail) rather than a clean pass.
    OnlyIfBlockersFound,
    /// Activate only when the upstream summary contains `needle` (case-insensitive).
    SummaryContains { needle: String },
}

impl DagEdgeCondition {
    /// Evaluates whether the conditional edge is satisfied by `upstream`.
    pub fn evaluate(&self, upstream: &UpstreamTaskResult) -> bool {
        match self {
            Self::Always => true,
            Self::OnlyIfHasChanges => {
                upstream.diff_files_count > 0 || !upstream.changed_files.is_empty()
            }
            Self::OnlyIfBlockersFound => summary_reports_blockers(
                upstream.final_summary.as_deref().unwrap_or_default(),
            ),
            Self::SummaryContains { needle } => {
                let target = needle.trim().to_ascii_lowercase();
                if target.is_empty() {
                    return true;
                }
                upstream
                    .final_summary
                    .as_deref()
                    .map(|s| s.to_ascii_lowercase().contains(&target))
                    .unwrap_or(false)
            }
        }
    }
}

/// Evaluates whether an upstream audit/review summary indicates actionable blockers.
fn summary_reports_blockers(summary: &str) -> bool {
    let trimmed = summary.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Explicitly recognize clean-pass phrases so "零阻塞 / 0 blockers / no P0/P1" never false-triggers.
    let clean_markers = [
        "零阻塞",
        "无阻塞",
        "没有阻塞",
        "no blockers",
        "zero blockers",
        "0 blockers",
        "0 p0",
        "no p0/p1",
        "no blocking",
        "lgtm",
        "审查通过",
    ];
    if clean_markers.iter().any(|m| lower.contains(m)) {
        // Still allow explicit failure markers like "p0:" or "[blocker]" to override mixed text.
        let hard_override = lower.contains("[blocker]")
            || lower.contains("p0:")
            || lower.contains("p1:")
            || lower.contains("p0：")
            || lower.contains("p1：");
        if !hard_override {
            return false;
        }
    }
    let blocker_markers = [
        "[blocker]",
        "blocker",
        "blocking issue",
        "阻塞",
        "p0",
        "p1",
        "critical",
        "严重缺陷",
        "必须修复",
        "打回返工",
        "failed",
    ];
    blocker_markers.iter().any(|m| lower.contains(m))
}

/// Readiness evaluation outcome for a downstream DAG node when conditional edges are present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DagReadinessDecision {
    /// One or more upstream dependencies have not yet reached a terminal state.
    Waiting,
    /// One or more upstream dependencies failed or were stopped/cancelled.
    Blocked { failed_upstreams: Vec<String> },
    /// All upstreams succeeded, but at least one conditional edge evaluated to `false`.
    Skipped { reason: String },
    /// All upstreams succeeded and every edge condition evaluated to `true`.
    Ready,
}

/// Upstream task outcome injected into a downstream worker's prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamTaskResult {
    pub task_id: String,
    pub title: String,
    pub status: String,
    pub branch_name: Option<String>,
    pub diff_files_count: i64,
    pub diff_additions: i64,
    pub diff_deletions: i64,
    pub final_summary: Option<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
}

/// Directed acyclic dependency graph for multi-agent task orchestration.
///
/// An edge `(task_id, depends_on_id)` means `depends_on_id` must reach `done`
/// before `task_id` becomes ready to execute.
#[derive(Debug, Clone, Default)]
pub struct TaskDag {
    nodes: BTreeSet<String>,
    /// task_id -> upstream tasks it depends on
    dependencies: BTreeMap<String, BTreeSet<String>>,
    /// upstream_id -> downstream tasks that depend on it
    dependents: BTreeMap<String, BTreeSet<String>>,
    /// Optional semantic workflow step kind attached to a DAG node.
    step_kinds: BTreeMap<String, WorkflowStepKind>,
    /// Optional conditional predicate attached to `(task_id, depends_on_id)` edges.
    edge_conditions: BTreeMap<(String, String), DagEdgeCondition>,
}

impl TaskDag {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a task node (idempotent).
    pub fn add_task(&mut self, task_id: impl Into<String>) {
        let id = task_id.into();
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            self.nodes.insert(trimmed.to_string());
        }
    }

    /// Adds a directed dependency: `task_id` depends on `depends_on_id`.
    ///
    /// Performs strict DFS cycle detection before mutating the graph and rejects
    /// empty IDs, self-loops, and multi-hop cycles.
    pub fn add_dependency(
        &mut self,
        task_id: impl Into<String>,
        depends_on_id: impl Into<String>,
    ) -> Result<()> {
        let task_id = task_id.into().trim().to_string();
        let depends_on_id = depends_on_id.into().trim().to_string();

        if task_id.is_empty() || depends_on_id.is_empty() {
            bail!("task_id and depends_on_id must not be empty");
        }

        if task_id == depends_on_id {
            bail!("cyclic dependency detected: task '{task_id}' cannot depend on itself");
        }

        // Idempotent when edge already exists.
        if self
            .dependencies
            .get(&task_id)
            .is_some_and(|deps| deps.contains(&depends_on_id))
        {
            return Ok(());
        }

        // Adding `task_id -> depends_on_id` introduces a cycle if and only if
        // `task_id` is already reachable from `depends_on_id` following dependency edges.
        let mut visited = BTreeSet::new();
        let mut path = Vec::new();
        if self.dfs_find_dependency_path(&depends_on_id, &task_id, &mut visited, &mut path) {
            let mut cycle = Vec::with_capacity(path.len() + 1);
            cycle.push(task_id.as_str());
            for node in &path {
                cycle.push(node.as_str());
            }
            bail!("cyclic dependency detected: {}", cycle.join(" -> "));
        }

        self.nodes.insert(task_id.clone());
        self.nodes.insert(depends_on_id.clone());
        self.dependencies
            .entry(task_id.clone())
            .or_default()
            .insert(depends_on_id.clone());
        self.dependents
            .entry(depends_on_id)
            .or_default()
            .insert(task_id);

        Ok(())
    }

    fn dfs_find_dependency_path(
        &self,
        current: &str,
        target: &str,
        visited: &mut BTreeSet<String>,
        path: &mut Vec<String>,
    ) -> bool {
        if !visited.insert(current.to_string()) {
            return false;
        }
        path.push(current.to_string());

        if current == target {
            return true;
        }

        if let Some(upstream_set) = self.dependencies.get(current) {
            for upstream in upstream_set {
                if self.dfs_find_dependency_path(upstream, target, visited, path) {
                    return true;
                }
            }
        }

        path.pop();
        false
    }

    /// Removes a dependency edge if present.
    pub fn remove_dependency(&mut self, task_id: &str, depends_on_id: &str) -> bool {
        let removed = self
            .dependencies
            .get_mut(task_id)
            .is_some_and(|deps| deps.remove(depends_on_id));
        if removed {
            if let Some(downs) = self.dependents.get_mut(depends_on_id) {
                downs.remove(task_id);
            }
            self.edge_conditions
                .remove(&(task_id.to_string(), depends_on_id.to_string()));
        }
        removed
    }

    /// Attaches a semantic `WorkflowStepKind` to a DAG task node.
    pub fn set_step_kind(&mut self, task_id: impl Into<String>, kind: WorkflowStepKind) {
        let id = task_id.into().trim().to_string();
        if !id.is_empty() {
            self.nodes.insert(id.clone());
            self.step_kinds.insert(id, kind);
        }
    }

    /// Returns the semantic `WorkflowStepKind` associated with `task_id`, if any.
    pub fn step_kind(&self, task_id: &str) -> Option<WorkflowStepKind> {
        self.step_kinds.get(task_id).copied()
    }

    /// Adds a directed dependency with an explicit conditional activation predicate.
    pub fn add_conditional_dependency(
        &mut self,
        task_id: impl Into<String>,
        depends_on_id: impl Into<String>,
        condition: DagEdgeCondition,
    ) -> Result<()> {
        let tid = task_id.into().trim().to_string();
        let dep = depends_on_id.into().trim().to_string();
        self.add_dependency(tid.clone(), dep.clone())?;
        if condition == DagEdgeCondition::Always {
            self.edge_conditions.remove(&(tid, dep));
        } else {
            self.edge_conditions.insert((tid, dep), condition);
        }
        Ok(())
    }

    /// Returns the edge predicate for `(task_id, depends_on_id)` (defaults to `Always`).
    pub fn edge_condition(&self, task_id: &str, depends_on_id: &str) -> DagEdgeCondition {
        self.edge_conditions
            .get(&(task_id.to_string(), depends_on_id.to_string()))
            .cloned()
            .unwrap_or(DagEdgeCondition::Always)
    }

    /// Evaluates whether `task_id` is `Ready`, `Waiting`, `Blocked`, or `Skipped` given
    /// the current statuses and rich outcomes of its upstream dependencies.
    pub fn evaluate_downstream_readiness(
        &self,
        task_id: &str,
        task_statuses: &HashMap<String, String>,
        upstream_results: &HashMap<String, UpstreamTaskResult>,
    ) -> DagReadinessDecision {
        let blockers = self.failed_blockers(task_id, task_statuses);
        if !blockers.is_empty() {
            return DagReadinessDecision::Blocked {
                failed_upstreams: blockers,
            };
        }

        let Some(deps) = self.dependencies.get(task_id) else {
            return DagReadinessDecision::Ready;
        };

        for dep_id in deps {
            let is_done = task_statuses
                .get(dep_id)
                .is_some_and(|st| is_done_status(st));
            if !is_done {
                return DagReadinessDecision::Waiting;
            }
        }

        for dep_id in deps {
            let cond = self.edge_condition(task_id, dep_id);
            if cond == DagEdgeCondition::Always {
                continue;
            }
            let Some(result) = upstream_results.get(dep_id) else {
                return DagReadinessDecision::Skipped {
                    reason: format!("缺少前置任务 {} 的结果，条件未满足", dep_id),
                };
            };
            if !cond.evaluate(result) {
                return DagReadinessDecision::Skipped {
                    reason: format!("前置任务 {} 未触发条件边 ({:?})", dep_id, cond),
                };
            }
        }

        DagReadinessDecision::Ready
    }

    /// Direct upstream dependencies of `task_id` in deterministic order.
    pub fn dependencies_of(&self, task_id: &str) -> Vec<String> {
        self.dependencies
            .get(task_id)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Direct downstream dependents of `task_id` in deterministic order.
    pub fn dependents_of(&self, task_id: &str) -> Vec<String> {
        self.dependents
            .get(task_id)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Returns a deterministic topological execution order (upstream tasks first).
    pub fn topological_order(&self) -> Result<Vec<String>> {
        let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
        for node in &self.nodes {
            let deg = self.dependencies.get(node).map_or(0, BTreeSet::len);
            in_degree.insert(node.clone(), deg);
        }

        let mut ready: BTreeSet<String> = in_degree
            .iter()
            .filter_map(|(k, &deg)| if deg == 0 { Some(k.clone()) } else { None })
            .collect();

        let mut order = Vec::with_capacity(self.nodes.len());
        while let Some(next) = ready.pop_first() {
            order.push(next.clone());
            if let Some(downs) = self.dependents.get(&next) {
                for dep_task in downs {
                    if let Some(deg) = in_degree.get_mut(dep_task) {
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            ready.insert(dep_task.clone());
                        }
                    }
                }
            }
        }

        if order.len() != self.nodes.len() {
            bail!("graph contains a cycle and cannot be topologically sorted");
        }

        Ok(order)
    }

    /// Finds all tasks currently in `queued` status whose upstream dependencies are all `done`.
    ///
    /// Includes both tasks present in the DAG and standalone queued tasks in `task_statuses`.
    pub fn ready_tasks(&self, task_statuses: &HashMap<String, String>) -> Vec<String> {
        let mut ready = BTreeSet::new();

        for (task_id, status) in task_statuses {
            if !is_queued_status(status) {
                continue;
            }
            let all_deps_done = self.dependencies.get(task_id).is_none_or(|deps| {
                deps.iter().all(|dep_id| {
                    task_statuses
                        .get(dep_id)
                        .is_some_and(|dep_status| is_done_status(dep_status))
                })
            });

            if all_deps_done {
                ready.insert(task_id.clone());
            }
        }

        ready.into_iter().collect()
    }

    /// Identifies all direct and transitive upstream dependencies of `task_id`
    /// that have failed or been aborted/stopped, blocking `task_id` from running.
    pub fn failed_blockers(
        &self,
        task_id: &str,
        task_statuses: &HashMap<String, String>,
    ) -> Vec<String> {
        let mut blockers = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();

        if let Some(direct) = self.dependencies.get(task_id) {
            for dep in direct {
                if visited.insert(dep.clone()) {
                    queue.push_back(dep.clone());
                }
            }
        }

        while let Some(upstream_id) = queue.pop_front() {
            if let Some(status) = task_statuses.get(&upstream_id) {
                if is_blocking_failure_status(status) {
                    blockers.insert(upstream_id.clone());
                }
            }
            if let Some(parents) = self.dependencies.get(&upstream_id) {
                for parent in parents {
                    if visited.insert(parent.clone()) {
                        queue.push_back(parent.clone());
                    }
                }
            }
        }

        blockers.into_iter().collect()
    }

    /// Scans all queued tasks and returns those blocked by one or more failed/aborted upstreams.
    pub fn blocked_downstream_tasks(
        &self,
        task_statuses: &HashMap<String, String>,
    ) -> BTreeMap<String, Vec<String>> {
        let mut result = BTreeMap::new();
        for (task_id, status) in task_statuses {
            if !is_queued_status(status) {
                continue;
            }
            let blockers = self.failed_blockers(task_id, task_statuses);
            if !blockers.is_empty() {
                result.insert(task_id.clone(), blockers);
            }
        }
        result
    }
}

fn is_queued_status(status: &str) -> bool {
    TaskStatus::parse(status) == Some(TaskStatus::Queued)
}

fn is_done_status(status: &str) -> bool {
    TaskStatus::parse(status) == Some(TaskStatus::Done)
}

fn is_blocking_failure_status(status: &str) -> bool {
    if let Some(parsed) = TaskStatus::parse(status) {
        return parsed.is_stopped_or_error();
    }
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "failed" | "cancelled" | "canceled" | "aborted"
    )
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let taken: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{taken}...(truncated)")
    } else {
        taken
    }
}

/// Builds a concise structured `<UPSTREAM_HANDOFF>` context block for downstream workers.
pub fn build_handoff_context(upstream_tasks: &[UpstreamTaskResult]) -> String {
    if upstream_tasks.is_empty() {
        return String::new();
    }

    const MAX_SUMMARY_CHARS: usize = 2000;
    const MAX_FILES_LISTED: usize = 20;

    let mut out = String::new();
    out.push_str("<UPSTREAM_HANDOFF>\n");
    out.push_str("以下前置依赖任务已完成，请基于它们的产出继续推进，不要重复已完成的工作：\n\n");

    for (idx, task) in upstream_tasks.iter().enumerate() {
        let branch = task
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("(direct / none)");

        out.push_str(&format!(
            "### Upstream #{}: {} (id: {})\n",
            idx + 1,
            task.title.trim(),
            task.task_id.trim()
        ));
        out.push_str(&format!("- Status: {}\n", task.status.trim()));
        out.push_str(&format!("- Branch: {}\n", branch));
        out.push_str(&format!(
            "- Diff Stats: {} files changed, +{} / -{}\n",
            task.diff_files_count, task.diff_additions, task.diff_deletions
        ));

        if !task.changed_files.is_empty() {
            let shown: Vec<&str> = task
                .changed_files
                .iter()
                .take(MAX_FILES_LISTED)
                .map(String::as_str)
                .collect();
            let extra = task.changed_files.len().saturating_sub(MAX_FILES_LISTED);
            if extra > 0 {
                out.push_str(&format!(
                    "- Changed Files: {} (+{} more)\n",
                    shown.join(", "),
                    extra
                ));
            } else {
                out.push_str(&format!("- Changed Files: {}\n", shown.join(", ")));
            }
        }

        let summary = task
            .final_summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, MAX_SUMMARY_CHARS))
            .unwrap_or_else(|| "(no final summary recorded)".to_string());
        out.push_str(&format!("- Summary:\n{}\n\n", summary));
    }

    out.push_str("</UPSTREAM_HANDOFF>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_upstream(
        id: &str,
        diff_files_count: i64,
        changed_files: Vec<&str>,
        summary: Option<&str>,
    ) -> UpstreamTaskResult {
        UpstreamTaskResult {
            task_id: id.to_string(),
            title: format!("Task {}", id),
            status: "done".to_string(),
            branch_name: Some(format!("feat/{}", id)),
            diff_files_count,
            diff_additions: 10,
            diff_deletions: 2,
            final_summary: summary.map(str::to_string),
            changed_files: changed_files.into_iter().map(str::to_string).collect(),
        }
    }

    #[test]
    fn test_dag_step_kinds_and_conditional_blocker_edge() {
        let mut dag = TaskDag::new();
        dag.set_step_kind("audit", WorkflowStepKind::Research);
        dag.set_step_kind("fix", WorkflowStepKind::Implement);
        dag.set_step_kind("verify", WorkflowStepKind::VerifyGate);

        dag.add_conditional_dependency("fix", "audit", DagEdgeCondition::OnlyIfBlockersFound)
            .unwrap();
        dag.add_conditional_dependency("verify", "fix", DagEdgeCondition::OnlyIfHasChanges)
            .unwrap();

        assert_eq!(dag.step_kind("audit"), Some(WorkflowStepKind::Research));
        assert_eq!(dag.step_kind("fix"), Some(WorkflowStepKind::Implement));
        assert_eq!(
            dag.edge_condition("fix", "audit"),
            DagEdgeCondition::OnlyIfBlockersFound
        );

        let mut statuses = HashMap::new();
        statuses.insert("audit".to_string(), "running".to_string());
        statuses.insert("fix".to_string(), "queued".to_string());
        let mut results = HashMap::new();

        // While audit is running -> Waiting
        assert_eq!(
            dag.evaluate_downstream_readiness("fix", &statuses, &results),
            DagReadinessDecision::Waiting
        );

        // Audit finishes cleanly with zero blockers -> fix is Skipped
        statuses.insert("audit".to_string(), "done".to_string());
        results.insert(
            "audit".to_string(),
            make_upstream("audit", 0, vec![], Some("全面审计完成，零阻塞问题，审查通过。")),
        );
        assert!(matches!(
            dag.evaluate_downstream_readiness("fix", &statuses, &results),
            DagReadinessDecision::Skipped { .. }
        ));

        // Audit finishes with P0 blocker -> fix becomes Ready
        results.insert(
            "audit".to_string(),
            make_upstream(
                "audit",
                0,
                vec![],
                Some("发现 1 个 P0 严重缺陷：auth token 校验缺失，必须修复。"),
            ),
        );
        assert_eq!(
            dag.evaluate_downstream_readiness("fix", &statuses, &results),
            DagReadinessDecision::Ready
        );

        // Fix produces real changed_files -> verify becomes Ready
        statuses.insert("fix".to_string(), "done".to_string());
        results.insert(
            "fix".to_string(),
            make_upstream(
                "fix",
                1,
                vec!["src/auth.rs"],
                Some("Fixed auth check"),
            ),
        );
        assert_eq!(
            dag.evaluate_downstream_readiness("verify", &statuses, &results),
            DagReadinessDecision::Ready
        );

        // If fix had zero changes -> verify is Skipped
        results.insert(
            "fix".to_string(),
            make_upstream("fix", 0, vec![], Some("No code edits needed")),
        );
        assert!(matches!(
            dag.evaluate_downstream_readiness("verify", &statuses, &results),
            DagReadinessDecision::Skipped { .. }
        ));
    }

    #[test]
    fn test_dag_summary_contains_and_blocked_failure_precedence() {
        let mut dag = TaskDag::new();
        dag.add_conditional_dependency(
            "deploy",
            "build",
            DagEdgeCondition::SummaryContains {
                needle: "artifact_ready".to_string(),
            },
        )
        .unwrap();

        let mut statuses = HashMap::new();
        statuses.insert("build".to_string(), "error".to_string());
        let results = HashMap::new();
        assert_eq!(
            dag.evaluate_downstream_readiness("deploy", &statuses, &results),
            DagReadinessDecision::Blocked {
                failed_upstreams: vec!["build".to_string()]
            }
        );

        statuses.insert("build".to_string(), "done".to_string());
        let mut ok_results = HashMap::new();
        ok_results.insert(
            "build".to_string(),
            make_upstream("build", 1, vec!["dist/app.js"], Some("Status: ARTIFACT_READY")),
        );
        assert_eq!(
            dag.evaluate_downstream_readiness("deploy", &statuses, &ok_results),
            DagReadinessDecision::Ready
        );
    }
}
