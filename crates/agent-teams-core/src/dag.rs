use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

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
        }
        removed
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
            let all_deps_done = self.dependencies.get(task_id).map_or(true, |deps| {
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

fn normalize_status(status: &str) -> String {
    status.trim().to_ascii_lowercase()
}

fn is_queued_status(status: &str) -> bool {
    normalize_status(status) == "queued"
}

fn is_done_status(status: &str) -> bool {
    normalize_status(status) == "done"
}

fn is_blocking_failure_status(status: &str) -> bool {
    matches!(
        normalize_status(status).as_str(),
        "error" | "failed" | "stopped" | "cancelled" | "canceled" | "aborted"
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
