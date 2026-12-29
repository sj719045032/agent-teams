//! Warm Master ACP lifecycle controls and top-level `run_master_turn` orchestration.

use super::acp::PersistentMasterAcp;
use super::compaction::{
    assemble_master_turn_prompt, finalize_compacted_summary_after_turn, format_hot_tail_block,
    slice_hot_tail_before_latest_divider,
};
use super::context_usage::reconcile_master_session_mcp_binding;
use super::provider_runner::run_provider_master_turn;
use super::workspace::{build_live_state_prefix, prepare_master_workspace};
use super::{MASTER_COMPACTED_SUMMARY_KEY, MASTER_SESSION_BINDING_KEY};
use crate::attachments;
use crate::i18n;
use crate::logging;
use crate::migrations::{TelemetryRun, TelemetryRunKind};
use crate::models::{normalize_provider_id, Attachment, TaskStatus};
use crate::orchestrator::Orchestrator;
use anyhow::{anyhow, Result};
use chrono::Utc;
use std::sync::atomic::Ordering;
use std::time::Instant;
use uuid::Uuid;

#[allow(clippy::too_many_arguments)]
fn record_master_turn_telemetry(
    orch: &Orchestrator,
    provider: &str,
    model: &str,
    is_system_callback: bool,
    status: TaskStatus,
    used_tokens: i64,
    duration_ms: i64,
    retry_count: i64,
    err_detail: Option<&str>,
) {
    let kind_label = if is_system_callback {
        "system_callback"
    } else {
        "user_turn"
    };
    let dur_str = duration_ms.to_string();
    let tok_str = used_tokens.to_string();
    let retry_str = retry_count.to_string();

    if status == TaskStatus::Error {
        let preview: String = err_detail
            .unwrap_or("")
            .trim()
            .chars()
            .take(240)
            .collect();
        logging::warn_fields(
            "master",
            "turn_failed",
            &[
                ("provider", provider),
                ("model", model),
                ("trigger", kind_label),
                ("duration_ms", &dur_str),
                ("retries", &retry_str),
                ("error", &preview),
            ],
        );
    } else {
        logging::info_fields(
            "master",
            "turn_completed",
            &[
                ("provider", provider),
                ("model", model),
                ("trigger", kind_label),
                ("status", status.as_str()),
                ("tokens", &tok_str),
                ("duration_ms", &dur_str),
                ("retries", &retry_str),
            ],
        );
    }

    let run = TelemetryRun {
        id: Uuid::new_v4().to_string(),
        run_kind: TelemetryRunKind::Master,
        task_id: None,
        project_id: None,
        provider: provider.to_string(),
        model: model.to_string(),
        status: status.as_str().to_string(),
        input_tokens: 0,
        output_tokens: 0,
        total_tokens: used_tokens.max(0),
        duration_ms: duration_ms.max(0),
        stall_count: 0,
        retry_count: retry_count.max(0),
        auto_settled: false,
        created_at: Utc::now().timestamp_millis(),
    };
    if let Err(e) = orch.db.record_telemetry_run(&run) {
        logging::warn("telemetry", &format!("记录总控回合遥测失败: {}", e));
    }
}

pub async fn prewarm_master(orch: &Orchestrator) -> Result<()> {
    let mcp_url = orch.get_mcp_url();
    if mcp_url.is_empty() {
        return Ok(());
    }
    let settings = orch.db.load_settings().unwrap_or_default();
    let master_provider_id = normalize_provider_id(&settings.master_provider);
    let ws = prepare_master_workspace(&mcp_url, &master_provider_id)?;
    let saved_sid = reconcile_master_session_mcp_binding(orch, &ws, &mcp_url);
    if master_provider_id != "agy" {
        return Ok(());
    }
    let mut guard = orch.master_acp.lock().await;
    if guard.is_none() {
        let agy_bin = orch.resolve_agy_binary_path(&settings);
        let client = PersistentMasterAcp::spawn(
            &agy_bin,
            ws.clone(),
            mcp_url.clone(),
            &settings.master_model,
            saved_sid.as_deref(),
        )
        .await?;
        orch.master_acp_pid.store(client.pid(), Ordering::SeqCst);
        let _ = orch
            .db
            .set_setting("master_conversation_id", client.session_id());
        let fp = crate::mcp::compute_mcp_binding_fingerprint(&mcp_url, &ws);
        let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &fp);
        *guard = Some(client);
    }
    Ok(())
}

pub async fn reset_warm_master(orch: &Orchestrator) -> Result<()> {
    let settings = orch.db.load_settings().unwrap_or_default();
    let mut guard = orch.master_acp.lock().await;
    if normalize_provider_id(&settings.master_provider) != "agy" {
        if let Some(ref mut client) = *guard {
            client.kill();
        }
        orch.master_acp_pid.store(0, Ordering::SeqCst);
        *guard = None;
        return Ok(());
    }
    if let Some(ref mut client) = *guard {
        if client.new_session(&settings.master_model).await.is_ok() {
            let _ = orch
                .db
                .set_setting("master_conversation_id", client.session_id());
            let mcp_url = orch.get_mcp_url();
            if !mcp_url.is_empty() {
                let fp = crate::mcp::compute_mcp_binding_fingerprint(&mcp_url, &client.ws);
                let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &fp);
            }
        } else {
            client.kill();
            orch.master_acp_pid.store(0, Ordering::SeqCst);
            *guard = None;
        }
    }
    Ok(())
}

/// Drops the warm ACP master client without creating a new session or touching
/// `master_conversation_id`, so the next turn accurately resumes or creates the
/// session configured in `app_settings`.
pub async fn drop_warm_master(orch: &Orchestrator) {
    let mut guard = orch.master_acp.lock().await;
    if let Some(ref mut client) = *guard {
        client.kill();
    }
    orch.master_acp_pid.store(0, Ordering::SeqCst);
    *guard = None;
}

pub async fn sync_master_model(orch: &Orchestrator, model: &str) {
    let settings = orch.db.load_settings().unwrap_or_default();
    if normalize_provider_id(&settings.master_provider) != "agy" {
        return;
    }
    let mut guard = orch.master_acp.lock().await;
    if let Some(ref mut client) = *guard {
        if client.ensure_model(model).await.is_err() {
            client.kill();
            orch.master_acp_pid.store(0, Ordering::SeqCst);
            *guard = None;
        }
    }
}

pub async fn run_master_turn(
    orch: &Orchestrator,
    prompt: &str,
    att_list: &[Attachment],
    is_system_callback: bool,
    skill_playbook: Option<&crate::skills::ResolvedSkillPlaybook>,
) -> Result<String> {
    let turn_started = Instant::now();
    let mcp_url = orch.get_mcp_url();
    if mcp_url.is_empty() {
        return Err(anyhow!("内置 MCP Server 尚未就绪"));
    }

    let settings = orch.db.load_settings().unwrap_or_default();
    let master_provider_id = normalize_provider_id(&settings.master_provider);
    let ws = prepare_master_workspace(&mcp_url, &master_provider_id)?;
    // Ensure any stale CLI session bound to an older MCP port/token/workspace is rotated
    // BEFORE reading `MASTER_COMPACTED_SUMMARY_KEY` so the seeded digest is injected cleanly.
    let _ = reconcile_master_session_mcp_binding(orch, &ws, &mcp_url);

    let att_manifest = if att_list.is_empty() {
        String::new()
    } else {
        let mut sections: Vec<String> = Vec::new();
        let mut image_lines: Vec<String> = Vec::new();
        let mut file_entries: Vec<String> = Vec::new();
        let mut remaining_preview_budget: usize = 10_000;

        for att in att_list {
            if attachments::is_image_mime(&att.mime_type) {
                image_lines.push(format!(
                    "- attachment_id: `{}` | 图片: {} ({})",
                    att.id, att.file_name, att.mime_type
                ));
            } else {
                let staged_hint = match attachments::stage_file_into_workspace(att, &ws) {
                    Ok(staged) => format!(" | 工作区可读路径: `{}`", staged.to_string_lossy()),
                    Err(_) => format!(" | 路径: `{}`", att.storage_path),
                };
                let mut entry = format!(
                    "- attachment_id: `{}` | 文件: {} ({}, {} bytes){}",
                    att.id, att.file_name, att.mime_type, att.byte_size, staged_hint
                );
                if remaining_preview_budget >= 400 {
                    let cap = remaining_preview_budget.min(4_000);
                    if let Some(preview) = attachments::extract_text_preview(att, cap) {
                        remaining_preview_budget =
                            remaining_preview_budget.saturating_sub(preview.chars().count());
                        entry.push_str(&format!(
                            "\n<FILE_PREVIEW name=\"{}\">\n{}\n</FILE_PREVIEW>",
                            att.file_name, preview
                        ));
                    }
                }
                file_entries.push(entry);
            }
        }

        if !image_lines.is_empty() {
            sections.push(format!(
                "[用户本次消息附带了以下图片，你已可直接看到图像内容；若需转交给子 Agent，请在 dispatch_task / send_to_task 的 attachment_ids 中传入对应 ID]\n{}",
                image_lines.join("\n")
            ));
        }
        if !file_entries.is_empty() {
            sections.push(format!(
                "[用户本次消息附带了以下文件，文本类已附预览，PDF/大文件可直接读取工作区路径；若需转交给子 Agent，请在 dispatch_task / send_to_task 的 attachment_ids 中传入对应 ID]\n{}",
                file_entries.join("\n")
            ));
        }
        if sections.is_empty() {
            String::new()
        } else {
            format!("\n{}\n", sections.join("\n\n"))
        }
    };

    let playbook_prefix = skill_playbook
        .map(crate::skills::format_playbook_block)
        .unwrap_or_default();

    let compacted_summary = orch
        .db
        .get_setting(MASTER_COMPACTED_SUMMARY_KEY)
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let had_compacted = compacted_summary.is_some();

    // Events != Prompts: dynamically attach verbatim recent 2-3 turns ONLY on the first
    // post-compaction turn so the fresh session never forgets what was just discussed.
    let hot_tail_block = if had_compacted {
        orch.db
            .list_master_messages(80)
            .ok()
            .map(|msgs| format_hot_tail_block(&slice_hot_tail_before_latest_divider(&msgs)))
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let full_prompt = assemble_master_turn_prompt(
        &build_live_state_prefix(orch),
        &playbook_prefix,
        &att_manifest,
        compacted_summary.as_deref(),
        hot_tail_block.as_deref(),
        prompt,
    );
    let stream_role = if is_system_callback {
        "system_event"
    } else {
        "assistant"
    };

    if master_provider_id != "agy" {
        let res = run_provider_master_turn(
            orch,
            &settings,
            &master_provider_id,
            &mcp_url,
            &ws,
            &full_prompt,
            att_list,
            stream_role,
            had_compacted,
        )
        .await;
        let cancelled = orch.master_cancel_requested.load(Ordering::SeqCst);
        let succeeded = res.is_ok() && !cancelled;
        finalize_compacted_summary_after_turn(&orch.db, had_compacted, succeeded);
        let duration_ms = turn_started.elapsed().as_millis() as i64;
        if !orch.shutting_down.load(Ordering::SeqCst) {
            match &res {
                Ok(outcome) => {
                    let status = if cancelled {
                        TaskStatus::Stopped
                    } else {
                        TaskStatus::Done
                    };
                    record_master_turn_telemetry(
                        orch,
                        &master_provider_id,
                        &settings.master_model,
                        is_system_callback,
                        status,
                        outcome.used_tokens.unwrap_or(0),
                        duration_ms,
                        0,
                        None,
                    );
                }
                Err(e) => {
                    let status = if cancelled {
                        TaskStatus::Stopped
                    } else {
                        TaskStatus::Error
                    };
                    record_master_turn_telemetry(
                        orch,
                        &master_provider_id,
                        &settings.master_model,
                        is_system_callback,
                        status,
                        0,
                        duration_ms,
                        0,
                        Some(&e.to_string()),
                    );
                }
            }
        }
        return res.map(|outcome| {
            if succeeded {
                orch.record_master_turn_usage(outcome.used_tokens, outcome.context_window);
            }
            outcome.text
        });
    }

    // Attempt 1 on warm persistent ACP process (`agy`); only auto-retry once if NO tool_call occurred (idempotency!)
    for attempt in 0..2 {
        let retry_count = attempt as i64;
        if orch.master_cancel_requested.load(Ordering::SeqCst) {
            record_master_turn_telemetry(
                orch,
                &master_provider_id,
                &settings.master_model,
                is_system_callback,
                TaskStatus::Stopped,
                0,
                turn_started.elapsed().as_millis() as i64,
                retry_count,
                None,
            );
            let loc = i18n::normalize_locale(&settings.language);
            return Ok(match loc {
                i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
            });
        }
        let mut guard = orch.master_acp.lock().await;
        if guard.is_none() {
            orch.emit_master_busy(true, "正在连接常驻总控引擎...");
            let fresh_settings = orch.db.load_settings().unwrap_or_default();
            let saved_sid = reconcile_master_session_mcp_binding(orch, &ws, &mcp_url);
            let agy_bin = orch.resolve_agy_binary_path(&fresh_settings);
            let client = match PersistentMasterAcp::spawn(
                &agy_bin,
                ws.clone(),
                mcp_url.clone(),
                &fresh_settings.master_model,
                saved_sid.as_deref(),
            )
            .await
            {
                Ok(c) => c,
                Err(e) => {
                    if !orch.shutting_down.load(Ordering::SeqCst) {
                        record_master_turn_telemetry(
                            orch,
                            &master_provider_id,
                            &fresh_settings.master_model,
                            is_system_callback,
                            TaskStatus::Error,
                            0,
                            turn_started.elapsed().as_millis() as i64,
                            retry_count,
                            Some(&e.to_string()),
                        );
                    }
                    return Err(e);
                }
            };
            orch.master_acp_pid.store(client.pid(), Ordering::SeqCst);
            let _ = orch
                .db
                .set_setting("master_conversation_id", client.session_id());
            let fp = crate::mcp::compute_mcp_binding_fingerprint(&mcp_url, &ws);
            let _ = orch.db.set_setting(MASTER_SESSION_BINDING_KEY, &fp);
            *guard = Some(client);
        }

        if let Some(ref mut client) = *guard {
            let _ = client.ensure_model(&settings.master_model).await;
            match client.prompt(orch, &full_prompt, att_list, stream_role).await {
                Ok(outcome) => {
                    finalize_compacted_summary_after_turn(&orch.db, had_compacted, true);
                    orch.record_master_turn_usage(outcome.used_tokens, outcome.context_window);
                    record_master_turn_telemetry(
                        orch,
                        &master_provider_id,
                        &settings.master_model,
                        is_system_callback,
                        TaskStatus::Done,
                        outcome.used_tokens.unwrap_or(0),
                        turn_started.elapsed().as_millis() as i64,
                        retry_count,
                        None,
                    );
                    return Ok(outcome.text);
                }
                Err(pe) => {
                    client.kill();
                    orch.master_acp_pid.store(0, Ordering::SeqCst);
                    *guard = None;
                    if orch.shutting_down.load(Ordering::SeqCst) {
                        return Err(anyhow!("应用正在关闭，已中止本轮总控请求"));
                    }
                    if pe.cancelled || orch.master_cancel_requested.load(Ordering::SeqCst) {
                        record_master_turn_telemetry(
                            orch,
                            &master_provider_id,
                            &settings.master_model,
                            is_system_callback,
                            TaskStatus::Stopped,
                            0,
                            turn_started.elapsed().as_millis() as i64,
                            retry_count,
                            None,
                        );
                        let loc = i18n::normalize_locale(&settings.language);
                        let msg = if pe.saw_tool_call {
                            match loc {
                                i18n::Locale::EnUs => "Cancelled this Master turn (some tool calls may have started before cancellation — check the task board).".to_string(),
                                i18n::Locale::ZhCn => "已手动取消本轮请求（取消前可能已触发部分工具调用，请留意任务看板）。".to_string(),
                            }
                        } else {
                            match loc {
                                i18n::Locale::EnUs => "Cancelled this Master turn.".to_string(),
                                i18n::Locale::ZhCn => "已手动取消本轮请求。".to_string(),
                            }
                        };
                        return Ok(msg);
                    }
                    if pe.saw_tool_call {
                        let err_msg = pe.err.to_string();
                        record_master_turn_telemetry(
                            orch,
                            &master_provider_id,
                            &settings.master_model,
                            is_system_callback,
                            TaskStatus::Error,
                            0,
                            turn_started.elapsed().as_millis() as i64,
                            retry_count,
                            Some(&err_msg),
                        );
                        return Err(anyhow!(
                            "{}（注意：中断前已触发工具调用，为避免重复派发未自动重试，请查看右侧任务看板确认状态）",
                            pe.err
                        ));
                    }
                    if attempt == 1 {
                        let err_msg = pe.err.to_string();
                        record_master_turn_telemetry(
                            orch,
                            &master_provider_id,
                            &settings.master_model,
                            is_system_callback,
                            TaskStatus::Error,
                            0,
                            turn_started.elapsed().as_millis() as i64,
                            retry_count,
                            Some(&err_msg),
                        );
                        return Err(pe.err);
                    }
                }
            }
        }
    }

    record_master_turn_telemetry(
        orch,
        &master_provider_id,
        &settings.master_model,
        is_system_callback,
        TaskStatus::Error,
        0,
        turn_started.elapsed().as_millis() as i64,
        1,
        Some("总控未能完成响应"),
    );
    Err(anyhow!("总控未能完成响应"))
}
